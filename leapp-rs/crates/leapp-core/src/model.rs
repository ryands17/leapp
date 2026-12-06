use std::collections::{BTreeMap, HashSet, VecDeque};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type SessionId = Uuid;
pub type IntegrationId = Uuid;

pub const WORKSPACE_VERSION: u32 = 1;
pub const DEFAULT_PROFILE: &str = "default";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Workspace {
    pub version: u32,
    pub sessions: Vec<Session>,
    pub profiles: Vec<NamedProfile>,
    #[serde(default)]
    pub managed_profiles: BTreeMap<String, ManagedProfile>,
    /// Missing in files from F0 and F1: the defaults.
    #[serde(default)]
    pub settings: Settings,
    /// The AWS SSO integrations. Missing in files from F0 to F3.
    #[serde(default)]
    pub integrations: Vec<Integration>,
    /// The pinned sessions. Missing in files from F5.
    #[serde(default)]
    pub pinned: Vec<SessionId>,
    /// The saved filters of the sidebar. Missing in files from F5.
    #[serde(default)]
    pub segments: Vec<Segment>,
}

/// A named, saved filter (design 4.2). Its filter names profiles, regions and integrations by
/// value or id; a value that is gone still applies and matches nothing.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Segment {
    pub name: String,
    pub filter: crate::filter::SessionFilter,
}

/// An AWS SSO integration (spec 11.4): one AWS access portal. It holds no secrets; the access
/// token is in the secret store only, under `sso-token-<id>`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Integration {
    pub id: IntegrationId,
    pub alias: String,
    /// The start URL of the portal, as the user typed it (trimmed).
    pub portal_url: String,
    /// The region of IAM Identity Center: the SSO and SSO-OIDC calls go there.
    pub portal_region: String,
    /// The region of new sessions that a sync adds. `None`: the default region.
    #[serde(default)]
    pub session_region: Option<String>,
    /// When the access token in the secret store ends. `None`: no login.
    #[serde(default)]
    pub access_token_expiration: Option<Timestamp>,
}

impl Integration {
    /// Whether the access token is usable at `now`: more than `SSO_TOKEN_MARGIN` is left. This
    /// is the rule of a sync (F45-D13), so an online integration syncs with no login.
    pub fn is_online(&self, now: Timestamp) -> bool {
        crate::sso::token_is_usable(self.access_token_expiration, now)
    }
}

/// The app settings that are saved in `workspace.json`.
/// A missing field gets its default (T1-m5).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// The region that the create forms show first.
    pub default_region: String,
    /// The table columns that show, in the fixed order of [`Column`]. Always has
    /// [`Column::Session`] (`Leapp::update_settings` refuses a list without it).
    pub visible_columns: Vec<Column>,
    /// The color theme of the app. `System` follows macOS.
    pub color_theme: ColorTheme,
}

/// The color theme setting. A missing value in `workspace.json` is `System`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ColorTheme {
    /// Follow the light or dark setting of macOS.
    #[default]
    System,
    Light,
    Dark,
}

/// A column of the session table.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Session,
    Role,
    Provider,
    NamedProfile,
    Region,
}

impl Column {
    /// Every column, in the order the table shows them.
    pub const ALL: [Column; 5] = [
        Column::Session,
        Column::Role,
        Column::Provider,
        Column::NamedProfile,
        Column::Region,
    ];
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            default_region: crate::regions::DEFAULT_REGION.to_string(),
            visible_columns: Column::ALL.to_vec(),
            color_theme: ColorTheme::default(),
        }
    }
}

impl Workspace {
    /// A new workspace with the `default` profile.
    pub fn new() -> Workspace {
        Workspace {
            version: WORKSPACE_VERSION,
            sessions: Vec::new(),
            profiles: vec![NamedProfile {
                id: Uuid::new_v4(),
                name: DEFAULT_PROFILE.to_string(),
            }],
            managed_profiles: BTreeMap::new(),
            settings: Settings::default(),
            integrations: Vec::new(),
            pinned: Vec::new(),
            segments: Vec::new(),
        }
    }

    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn integration(&self, id: IntegrationId) -> Option<&Integration> {
        self.integrations.iter().find(|i| i.id == id)
    }

    /// The SSO Role sessions of the integration `id`, in workspace order.
    pub fn sessions_of(&self, id: IntegrationId) -> Vec<SessionId> {
        self.sessions
            .iter()
            .filter(|s| {
                matches!(&s.kind, SessionKind::SsoRole { integration_id, .. } if *integration_id == id)
            })
            .map(|s| s.id)
            .collect()
    }

    /// All chained sessions below `id`, at any depth, each one time, without `id`. The order is
    /// stable: breadth-first from `id`, and in workspace order on each level. A loop of parents
    /// (only a hand edit of `workspace.json` can make one) does not make it run without end.
    pub fn descendants(&self, id: SessionId) -> Vec<SessionId> {
        let mut seen = HashSet::from([id]);
        let mut found = Vec::new();
        let mut queue = VecDeque::from([id]);
        while let Some(parent) = queue.pop_front() {
            for s in &self.sessions {
                let SessionKind::IamRoleChained {
                    parent_session_id, ..
                } = &s.kind
                else {
                    continue;
                };
                if *parent_session_id == parent && seen.insert(s.id) {
                    found.push(s.id);
                    queue.push_back(s.id);
                }
            }
        }
        found
    }

    pub fn profile_name(&self, profile_id: Uuid) -> Option<&str> {
        self.profiles
            .iter()
            .find(|p| p.id == profile_id)
            .map(|p| p.name.as_str())
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Workspace::new()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub id: SessionId,
    pub name: String,
    pub region: String,
    pub profile_id: Uuid,
    pub status: SessionStatus,
    pub start_time: Option<Timestamp>,
    pub session_token_expiration: Option<Timestamp>,
    pub kind: SessionKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionKind {
    IamUser {
        mfa_device: Option<String>,
        account: Option<String>,
    },
    /// Assumes `role_arn` with the temporary keys of the parent session (spec 12).
    IamRoleChained {
        role_arn: String,
        parent_session_id: SessionId,
        /// `None`: `DEFAULT_ROLE_SESSION_NAME` is sent.
        role_session_name: Option<String>,
        external_id: Option<String>,
    },
    /// A role of an AWS account that an SSO integration gives (spec 11.3). A sync adds it.
    SsoRole {
        /// Leapp's format: `arn:aws:iam::<account id>/<role name>`.
        role_arn: String,
        account_id: String,
        role_name: String,
        integration_id: IntegrationId,
        email: String,
    },
}

impl Session {
    /// The role name of the Role column (F45-D17): the role of an SSO Role session, the last
    /// part of the role ARN of a chained session, nothing for an IAM User.
    pub fn role_name(&self) -> Option<&str> {
        match &self.kind {
            SessionKind::IamUser { .. } => None,
            SessionKind::IamRoleChained { role_arn, .. } => {
                role_arn.rsplit_once('/').map(|(_, n)| n)
            }
            SessionKind::SsoRole { role_name, .. } => Some(role_name),
        }
    }

    /// The AWS account number: the one fetched for an IAM User, the one in the role ARN of a
    /// chained session (F23-R10), the account of an SSO Role session.
    pub fn account(&self) -> Option<String> {
        match &self.kind {
            SessionKind::IamUser { account, .. } => account.clone(),
            SessionKind::IamRoleChained { role_arn, .. } => {
                role_arn_account(role_arn).map(str::to_string)
            }
            SessionKind::SsoRole { account_id, .. } => Some(account_id.clone()),
        }
    }
}

/// The account number of a role ARN, if it looks like
/// `arn:<aws|aws-cn|aws-us-gov>:iam::<12 digits>:role/<path and name>` (F23-R10).
pub(crate) fn role_arn_account(arn: &str) -> Option<&str> {
    let mut parts = arn.splitn(6, ':');
    let (Some("arn"), Some(partition), Some("iam"), Some(""), Some(account), Some(resource)) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return None;
    };
    let partition_ok = matches!(partition, "aws" | "aws-cn" | "aws-us-gov");
    let account_ok = account.len() == 12 && account.bytes().all(|b| b.is_ascii_digit());
    // The role name is the part after the last `/` of the path; it must not be empty.
    let name_ok = resource.strip_prefix("role/").is_some_and(|path| {
        path.rsplit('/').next().is_some_and(|name| !name.is_empty())
            && !path.chars().any(|c| c.is_whitespace() || c.is_control())
    });
    (partition_ok && account_ok && name_ok).then_some(account)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Inactive,
    Pending,
    Active,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NamedProfile {
    pub id: Uuid,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ManagedProfile {
    pub session_id: SessionId,
    pub had_original: bool,
}

#[derive(Clone)]
pub struct NewIamUser {
    pub name: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub profile_name: String,
    pub region: String,
    /// Serial number or ARN of the MFA device. Empty after trim means no MFA.
    pub mfa_device: Option<String>,
}

impl std::fmt::Debug for NewIamUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewIamUser")
            .field("name", &self.name)
            .field("access_key_id", &"<redacted>")
            .field("secret_access_key", &"<redacted>")
            .field("profile_name", &self.profile_name)
            .field("region", &self.region)
            .field("mfa_device", &self.mfa_device)
            .finish()
    }
}

/// A new IAM Role Chained session. It holds no secrets: a role ARN, a role session name and an
/// external ID are not secret.
#[derive(Clone, Debug)]
pub struct NewIamRoleChained {
    pub name: String,
    pub parent_session_id: SessionId,
    pub role_arn: String,
    /// Empty after trim means not set: `DEFAULT_ROLE_SESSION_NAME` is sent.
    pub role_session_name: Option<String>,
    /// Empty after trim means not set.
    pub external_id: Option<String>,
    pub profile_name: String,
    pub region: String,
}

/// A new AWS SSO integration. It holds no secrets.
#[derive(Clone, Debug)]
pub struct NewIntegration {
    pub alias: String,
    /// Must start with `https://` or `http://` and have a host. It is trimmed.
    pub portal_url: String,
    /// One of `regions::REGIONS`.
    pub portal_region: String,
    /// The region of new sessions that a sync adds. `None` or empty after trim: not set (new
    /// sessions get the default region). Else one of `regions::REGIONS`. It changes no session
    /// that is there already (design 4.1).
    pub session_region: Option<String>,
}

/// New values for an AWS SSO integration: the fields of `NewIntegration`. A change of
/// `portal_url` or `portal_region` ends the login (F45-D4). A change or a clear of
/// `session_region` changes no session. It holds no secrets.
#[derive(Clone, Debug)]
pub struct IntegrationUpdate {
    pub alias: String,
    /// Must start with `https://` or `http://` and have a host. It is trimmed.
    pub portal_url: String,
    /// One of `regions::REGIONS`.
    pub portal_region: String,
    /// The region of new sessions that a sync adds. `None` or empty after trim: not set (new
    /// sessions get the default region). Else one of `regions::REGIONS`. It changes no session
    /// that is there already (design 4.1).
    pub session_region: Option<String>,
}

/// New values for an IAM User session. A key field that is `None` or empty after trim keeps the
/// old key.
#[derive(Clone)]
pub struct IamUserUpdate {
    pub name: String,
    pub profile_name: String,
    pub region: String,
    /// Serial number or ARN of the MFA device. Empty after trim means no MFA.
    pub mfa_device: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
}

impl std::fmt::Debug for IamUserUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted = |v: &Option<String>| v.as_ref().map(|_| "<redacted>");
        f.debug_struct("IamUserUpdate")
            .field("name", &self.name)
            .field("profile_name", &self.profile_name)
            .field("region", &self.region)
            .field("mfa_device", &self.mfa_device)
            .field("access_key_id", &redacted(&self.access_key_id))
            .field("secret_access_key", &redacted(&self.secret_access_key))
            .finish()
    }
}

/// New values for an IAM Role Chained session: the fields of `NewIamRoleChained`. It holds no
/// secrets.
#[derive(Clone, Debug)]
pub struct IamRoleChainedUpdate {
    pub name: String,
    pub parent_session_id: SessionId,
    pub role_arn: String,
    /// Empty after trim means not set: `DEFAULT_ROLE_SESSION_NAME` is sent.
    pub role_session_name: Option<String>,
    /// Empty after trim means not set.
    pub external_id: Option<String>,
    pub profile_name: String,
    pub region: String,
}
