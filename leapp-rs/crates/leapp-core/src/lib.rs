//! Core logic of Leapp RS.

mod aws_files;
mod config;
mod error;
mod filter;
mod integrations;
mod model;
mod pins;
mod profiles;
mod refresh;
pub mod regions;
mod secrets;
mod segments;
mod sessions;
mod sso;
mod store;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use jiff::Timestamp;

pub use config::{
    Clock, Config, DeviceCode, Endpoints, Opener, Prompter, RecordingOpener, Sleeper, SystemClock,
    SystemOpener, TokioSleeper,
};
pub use error::{Error, Field, Result};
pub use filter::{Nav, Provider, SessionFilter};
pub use model::{
    ColorTheme, Column, IamRoleChainedUpdate, IamUserUpdate, Integration, IntegrationId,
    IntegrationUpdate, ManagedProfile, NamedProfile, NewIamRoleChained, NewIamUser, NewIntegration,
    Segment, Session, SessionId, SessionKind, SessionStatus, Settings, Workspace,
};
pub use refresh::{
    ExpiredLogin, REFRESH_TICK, RefreshFailure, RefreshReport, SESSION_DURATION, StopReason,
};
pub use secrets::{KeychainStore, MemoryStore, SecretStore};
pub use segments::SaveSegment;
pub use sessions::{ASSUME_ROLE_DURATION, DEFAULT_ROLE_SESSION_NAME, TOKEN_REUSE_MARGIN};
pub use sso::{
    SSO_MAX_TPS, SSO_PAGE_SIZE, SSO_RETRY_BACKOFF, SSO_THROTTLE_WINDOW, SSO_TOKEN_MARGIN,
    SyncProgress, SyncReport,
};

pub struct Leapp {
    config: Config,
    workspace_path: PathBuf,
    state: Mutex<State>,
    /// Makes a check of `key_generation` and the keychain write of a parent token (or of
    /// `login_generation` and the write of an SSO access token) one step,
    /// without the `state` lock: a keychain write can wait for a macOS prompt, and the `state`
    /// lock must stay free for the UI. Take it before `state`, never while `state` is held.
    token_lock: Mutex<()>,
    /// The login slot of each integration: one login at a time (F45-D12). The map lock is held
    /// only to find a slot.
    logins: Mutex<HashMap<IntegrationId, Arc<tokio::sync::Mutex<sso::LoginSlot>>>>,
}

/// Everything that changes after `open`, under one lock.
struct State {
    ws: Workspace,
    /// Set by `shutdown`. After it is set, no start calls AWS or writes the credentials file,
    /// the workspace or a backup. It is in the same lock as `ws`, so a start sees it before its
    /// write-ahead save or not at all.
    closing: bool,
    /// Profiles whose stop or cleanup restored the user's section and still deletes the backup
    /// (outside the lock). A start on such a profile returns `Error::ProfilePending`, so that it
    /// cannot write a new backup that this delete then removes.
    releasing: HashSet<String>,
    /// Bumped by each edit that changes the keys or the MFA device of a session (missing = 0).
    /// A start notes it when it sets `Pending`; its account fetch saves only if it is unchanged,
    /// so an account fetched with the old keys never lands after the edit cleared it (F1-R4,
    /// F1-R5). A chained start notes it for the parent before it reads the parent's keys, and
    /// saves a new parent token's expiration only if it is unchanged (F23-R7).
    key_generation: HashMap<SessionId, u64>,
    /// Sessions that an edit changes now. The edit writes the keys outside the lock before it
    /// saves; a start of such a session returns `Error::ProfilePending`, so that it cannot read
    /// keys that the edit may still put back.
    editing: HashSet<SessionId>,
    /// Bumped by each change that makes a login in flight invalid (missing = 0). A login notes
    /// it at its start and keeps its token only if it is unchanged (F45-D4).
    login_generation: HashMap<IntegrationId, u64>,
    /// The token expiration of each integration for which `refresh_tick` already listed an
    /// expired login. In memory only: a restart may list a login again.
    reported_expiry: HashMap<IntegrationId, jiff::Timestamp>,
}

impl Leapp {
    pub fn open(config: Config) -> Result<Leapp> {
        let workspace_path = config.data_dir.join("workspace.json");
        let workspace = store::load(&workspace_path)?;
        Ok(Leapp {
            config,
            workspace_path,
            state: Mutex::new(State {
                ws: workspace,
                closing: false,
                releasing: HashSet::new(),
                key_generation: HashMap::new(),
                editing: HashSet::new(),
                login_generation: HashMap::new(),
                reported_expiry: HashMap::new(),
            }),
            token_lock: Mutex::new(()),
            logins: Mutex::new(HashMap::new()),
        })
    }

    /// A copy of the current workspace.
    pub fn workspace(&self) -> Workspace {
        self.state.lock().unwrap().ws.clone()
    }

    /// The time of the config clock.
    pub fn now(&self) -> Timestamp {
        self.config.clock.now()
    }

    /// Opens `url` with the config opener (the "Open browser again" button of the device-code
    /// dialog).
    pub fn open_url(&self, url: &str) -> Result<()> {
        self.config.opener.open_url(url)
    }

    /// Opens the folder `path` in the file manager. It fails if `path` is not a folder.
    pub fn open_dir(&self, path: &std::path::Path) -> Result<()> {
        self.config.opener.open_dir(path)
    }

    /// Saves the settings. The default region must be one of `regions::REGIONS`.
    pub fn update_settings(&self, settings: Settings) -> Result<()> {
        check_region(&settings.default_region)?;
        if !settings.visible_columns.contains(&Column::Session) {
            return Err(Error::InvalidInput {
                field: Field::VisibleColumns,
                message: "the Session column cannot be hidden".to_string(),
            });
        }
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        next.settings = settings;
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }

    /// Shows or hides one table column. The change and the save happen under one `state` lock,
    /// so two quick calls for different columns both land. The Session column cannot be hidden.
    /// The visible columns keep the order of `Column::ALL`.
    pub fn set_column_visible(&self, column: Column, visible: bool) -> Result<()> {
        if column == Column::Session && !visible {
            return Err(Error::InvalidInput {
                field: Field::VisibleColumns,
                message: "the Session column cannot be hidden".to_string(),
            });
        }
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        let shown = &next.settings.visible_columns;
        next.settings.visible_columns = Column::ALL
            .into_iter()
            .filter(|c| {
                if *c == column {
                    visible
                } else {
                    shown.contains(c)
                }
            })
            .collect();
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }

    /// Sets the color theme. Only this field changes; the change and the save happen under one
    /// `state` lock, so it cannot overwrite another setting.
    pub fn set_color_theme(&self, theme: ColorTheme) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        next.settings.color_theme = theme;
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }

    /// The folder of the app files (`~/.leapp-rs` in the real app).
    pub fn data_dir(&self) -> &std::path::Path {
        &self.config.data_dir
    }

    pub fn create_iam_user(&self, req: NewIamUser) -> Result<SessionId> {
        let valid = validate(
            &req.name,
            [
                (Field::AccessKeyId, Some(&req.access_key_id)),
                (Field::SecretAccessKey, Some(&req.secret_access_key)),
            ],
            &req.profile_name,
            &req.region,
            req.mfa_device.as_deref(),
        )?;
        let Valid {
            name,
            keys,
            profile,
            mfa_device,
        } = valid;
        // Create gives both keys, so `validate` returns both as `Some`.
        let [access_key_id, secret_access_key] = keys.map(Option::unwrap_or_default);

        let id = Uuid::new_v4();
        let secrets = &self.config.secrets;
        let key_id_key = format!("iam-user-{id}-access-key-id");
        let secret_key = format!("iam-user-{id}-secret-access-key");
        let result = (|| -> Result<()> {
            secrets.set(&key_id_key, access_key_id)?;
            secrets.set(&secret_key, secret_access_key)?;

            let mut state = self.state.lock().unwrap();
            let mut next = state.ws.clone();
            let profile_id = profile_id_for(&mut next, profile);
            next.sessions.push(Session {
                id,
                name: name.to_string(),
                region: req.region.clone(),
                profile_id,
                status: SessionStatus::Inactive,
                start_time: None,
                session_token_expiration: None,
                kind: SessionKind::IamUser {
                    mfa_device,
                    account: None,
                },
            });
            store::save(&self.workspace_path, &next)?;
            state.ws = next;
            Ok(())
        })();
        if let Err(e) = result {
            warn_dropped(
                "delete the key id of a failed create",
                secrets.delete(&key_id_key),
            );
            warn_dropped(
                "delete the secret key of a failed create",
                secrets.delete(&secret_key),
            );
            return Err(e);
        }
        Ok(id)
    }
}

/// The checked fields of a create or edit request. A key is `None` only if the request gave
/// none (edit: keep the old key).
struct Valid<'a> {
    name: &'a str,
    keys: [Option<&'a str>; 2],
    profile: &'a str,
    mfa_device: Option<String>,
}

/// The validation of `create_iam_user` and `update_iam_user`, in the order of the form fields.
/// A key given as `None` is not checked; a key given as `Some` must not be empty.
fn validate<'a>(
    name: &'a str,
    keys: [(Field, Option<&'a str>); 2],
    profile: &'a str,
    region: &str,
    mfa_device: Option<&str>,
) -> Result<Valid<'a>> {
    let name = required(Field::Name, name)?;
    let [(f0, k0), (f1, k1)] = keys;
    let keys = [
        k0.map(|k| required(f0, k)).transpose()?,
        k1.map(|k| required(f1, k)).transpose()?,
    ];
    let profile = required(Field::Profile, profile)?;
    check_profile_chars(profile)?;
    check_region(region)?;
    let mfa_device = mfa_device
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    Ok(Valid {
        name,
        keys,
        profile,
        mfa_device,
    })
}

/// The F0 rule for a profile name: it goes in a `[section]` header of the credentials file.
fn check_profile_chars(profile: &str) -> Result<()> {
    if profile.contains(['[', ']', '\n', '\r']) {
        return Err(Error::InvalidInput {
            field: Field::Profile,
            message: "must not contain [, ], or line breaks".into(),
        });
    }
    Ok(())
}

fn check_region(region: &str) -> Result<()> {
    if !regions::REGIONS.contains(&region) {
        return Err(Error::InvalidInput {
            field: Field::Region,
            message: format!("unknown region \"{region}\""),
        });
    }
    Ok(())
}

/// The id of the named profile `name`. Adds the profile to `ws` if it is not there.
fn profile_id_for(ws: &mut Workspace, name: &str) -> Uuid {
    if let Some(p) = ws.profiles.iter().find(|p| p.name == name) {
        return p.id;
    }
    let p = NamedProfile {
        id: Uuid::new_v4(),
        name: name.to_string(),
    };
    let id = p.id;
    ws.profiles.push(p);
    id
}

fn required(field: Field, value: &str) -> Result<&str> {
    let value = value.trim();
    if value.is_empty() {
        return Err(Error::InvalidInput {
            field,
            message: "must not be empty".into(),
        });
    }
    Ok(value)
}

/// Logs an error that the caller drops on purpose (a cleanup step after the main error, a delete
/// of a backup after the save): the main result is right, but the user can need to know. The
/// error text holds no secret.
pub(crate) fn warn_dropped<T>(what: &str, result: Result<T>) {
    if let Err(e) = result {
        tracing::warn!(error = %e, "dropped an error while trying to {what}");
    }
}
