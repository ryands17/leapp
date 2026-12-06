//! The sync of an integration (spec 11.4 step 5, design 4.1): one SSO Role session for each role
//! of each account of the portal.

use uuid::Uuid;

use super::portal::{Listed, list_accounts, list_roles};
use super::throttle::Throttle;
use super::{
    SSO_MAX_TPS, SSO_THROTTLE_WINDOW, SyncProgress, SyncReport, login_generation, token_is_usable,
};
use crate::error::{Error, Result};
use crate::model::{
    DEFAULT_PROFILE, IntegrationId, Session, SessionId, SessionKind, SessionStatus, Workspace,
};
use crate::sessions::Interaction;
use crate::{Leapp, profile_id_for, store};

/// A role that the portal gives.
struct Candidate {
    account_id: String,
    account_name: String,
    email: String,
    role_name: String,
}

/// What the critical section of a sync did.
struct Diff {
    added: usize,
    /// The sessions of the integration whose role the portal does not give now.
    gone: Vec<SessionId>,
}

impl Leapp {
    /// Syncs the sessions of the integration `id` with its portal. It logs in first if there is
    /// no valid access token. The match key of a session is (`integration_id`, `account_id`,
    /// `role_name`).
    ///
    /// 1. Gets all accounts and their roles. The `ListAccountRoles` calls pass a throttle and
    ///    are retried when AWS throttles them (F45-D2). `on_progress` gets the number of
    ///    accounts done after each account. An error here changes nothing and is returned.
    ///    If AWS refuses the token (`UnauthorizedException`), the token is forgotten, the
    ///    integration logs in again one time and step 1 runs again from the start; a second
    ///    refusal is returned (spec 4.1, as F45-D9 for `GetRoleCredentials`).
    /// 2. In one workspace save: a session with a match gets the account name and email in
    ///    place (its id, region, profile, status and chained sessions stay). A role with no
    ///    session gets a new `Inactive` session: name = account name, region = the
    ///    `session_region` of the integration, else the default region, named profile
    ///    `default`.
    /// 3. Deletes each session of the integration whose role is gone with `delete_session` (an
    ///    `Active` one stops; its chained sessions go too). A session that is busy
    ///    (`Error::ProfilePending`) stays and counts in `SyncReport::kept_back`; the next sync
    ///    removes it (F45-D5). A missing backup counts as removed, and the sync returns
    ///    `Error::BackupMissing` at the end (F1-R8). Another error is returned after the other
    ///    deletes ran.
    ///
    /// This function does blocking file and keychain I/O. Call it from a task that may block.
    ///
    /// # Errors
    ///
    /// - `Error::IntegrationNotFound`: there is no integration `id`.
    /// - An error of the login, if there is no valid access token or AWS refused it (see
    ///   `sso_token`).
    /// - The `Error::Aws` of a second `UnauthorizedException` after the login again.
    /// - An error of `ListAccounts` or `ListAccountRoles` (a throttle error after the last
    ///   retry). The workspace does not change.
    /// - `Error::IntegrationChanged`: a portal edit or a logout ran after the sync began. The
    ///   fetched roles can be of the old portal, so the workspace does not change.
    /// - `Error::Closing`, or an error of the workspace save: the workspace does not change.
    /// - The first error of a delete in step 3 other than `ProfilePending` and `NotFound`, else
    ///   `Error::BackupMissing` if a backup was missing. The other deletes ran.
    ///
    /// A session that the user deletes during the sync is ignored: it is not an error and it
    /// does not count in the report.
    pub async fn sync_integration(
        &self,
        id: IntegrationId,
        on_progress: &(dyn Fn(SyncProgress) + Send + Sync),
    ) -> Result<SyncReport> {
        let result = self.sync_one(id, on_progress).await;
        let alias = self
            .state
            .lock()
            .unwrap()
            .ws
            .integration(id)
            .map_or_else(|| "?".to_string(), |i| i.alias.clone());
        match &result {
            Ok(r) => tracing::info!(
                integration = %alias,
                added = r.added,
                removed = r.removed,
                kept_back = r.kept_back,
                "sync finished"
            ),
            Err(e) => tracing::warn!(integration = %alias, error = %e, "sync failed"),
        }
        result
    }

    async fn sync_one(
        &self,
        id: IntegrationId,
        on_progress: &(dyn Fn(SyncProgress) + Send + Sync),
    ) -> Result<SyncReport> {
        // A portal edit or a logout after this point makes the fetch below stale: the save
        // then changes nothing (F45-D4).
        let generation = login_generation(&self.state.lock().unwrap(), id);
        let region = {
            let state = self.state.lock().unwrap();
            state
                .ws
                .integration(id)
                .ok_or(Error::IntegrationNotFound(id))?
                .portal_region
                .clone()
        };
        let client = self.portal_client(&region);
        let throttle = Throttle::new(SSO_MAX_TPS, SSO_THROTTLE_WINDOW);
        let mut logged_in_again = false;
        let candidates = loop {
            let token = self.sso_token(id, Interaction::Ask).await?;
            match fetch(&client, &token, id, &throttle, on_progress).await? {
                Listed::Items(candidates) => break candidates,
                Listed::Unauthorized(e) if logged_in_again => return Err(e),
                Listed::Unauthorized(_) => {
                    self.forget_sso_token(id, &token)?;
                    logged_in_again = true;
                }
            }
        };

        let diff = {
            let mut state = self.state.lock().unwrap();
            if state.closing {
                return Err(Error::Closing);
            }
            if state.ws.integration(id).is_none() {
                return Err(Error::IntegrationNotFound(id));
            }
            if login_generation(&state, id) != generation {
                return Err(Error::IntegrationChanged);
            }
            let mut next = state.ws.clone();
            let diff = apply(&mut next, id, candidates);
            if next != state.ws {
                store::save(&self.workspace_path, &next)?;
                state.ws = next;
            }
            diff
        };

        let mut report = SyncReport {
            added: diff.added,
            removed: 0,
            kept_back: 0,
        };
        let mut failure = None;
        let mut backup_missing = None;
        for session in diff.gone {
            match self.delete_session(session).await {
                Ok(()) => report.removed += 1,
                Err(Error::BackupMissing(p)) => {
                    report.removed += 1;
                    backup_missing.get_or_insert(Error::BackupMissing(p));
                }
                Err(Error::ProfilePending(_)) => report.kept_back += 1,
                // The user deleted it meanwhile: it is gone, as the sync wants.
                Err(Error::NotFound(_)) => {}
                Err(e) => {
                    failure.get_or_insert(e);
                }
            }
        }
        match failure.or(backup_missing) {
            Some(e) => Err(e),
            None => Ok(report),
        }
    }

    /// Syncs each integration whose access token has more than `SSO_TOKEN_MARGIN` left, one
    /// after another, in workspace order (F45-D14). Other integrations are skipped, also an
    /// online one in the last `SSO_TOKEN_MARGIN` of its token: this never starts a login.
    ///
    /// The app does not call this; see `Ui::spawn_syncs` in `leapp-app`.
    ///
    /// This function does blocking file and keychain I/O. Call it from a task that may block.
    ///
    /// # Errors
    ///
    /// This function does not fail. Each synced integration has its own result, with the errors
    /// of `sync_integration`; an error stops only the sync of that integration. A session that
    /// the user deletes during the sync is ignored.
    pub async fn sync_all(
        &self,
        on_progress: &(dyn Fn(SyncProgress) + Send + Sync),
    ) -> Vec<(IntegrationId, Result<SyncReport>)> {
        let online: Vec<IntegrationId> = {
            let now = self.config.clock.now();
            let state = self.state.lock().unwrap();
            state
                .ws
                .integrations
                .iter()
                .filter(|i| token_is_usable(i.access_token_expiration, now))
                .map(|i| i.id)
                .collect()
        };
        let mut results = Vec::with_capacity(online.len());
        for id in online {
            results.push((id, self.sync_integration(id, on_progress).await));
        }
        results
    }
}

/// Step 1 of a sync: all roles of all accounts of the portal, with `token`. Each
/// `ListAccountRoles` call passes `throttle`. A refused token gives `Listed::Unauthorized`.
async fn fetch(
    client: &aws_sdk_sso::Client,
    token: &str,
    id: IntegrationId,
    throttle: &Throttle,
    on_progress: &(dyn Fn(SyncProgress) + Send + Sync),
) -> Result<Listed<Vec<Candidate>>> {
    let accounts = match list_accounts(client, token).await? {
        Listed::Items(accounts) => accounts,
        Listed::Unauthorized(e) => return Ok(Listed::Unauthorized(e)),
    };
    let total = accounts.len();
    let mut candidates = Vec::new();
    for (i, account) in accounts.into_iter().enumerate() {
        let roles = match list_roles(client, token, &account.id, throttle).await? {
            Listed::Items(roles) => roles,
            Listed::Unauthorized(e) => return Ok(Listed::Unauthorized(e)),
        };
        for role_name in roles {
            candidates.push(Candidate {
                account_id: account.id.clone(),
                account_name: account.name.clone(),
                email: account.email.clone(),
                role_name,
            });
        }
        on_progress(SyncProgress {
            integration_id: id,
            done: i + 1,
            total,
        });
    }
    Ok(Listed::Items(candidates))
}

/// Step 2 of a sync on `ws`: updates the sessions of `id` with a match in place and adds a
/// session for each candidate with no match. Returns the number of new sessions and the sessions
/// of `id` with no candidate.
fn apply(ws: &mut Workspace, id: IntegrationId, candidates: Vec<Candidate>) -> Diff {
    let mut matched = vec![false; ws.sessions.len()];
    let mut added = 0;
    for c in candidates {
        let mut found = false;
        for (i, s) in ws.sessions.iter_mut().enumerate() {
            let Session { name, kind, .. } = s;
            if let SessionKind::SsoRole {
                integration_id,
                account_id,
                role_name,
                email,
                ..
            } = kind
                && *integration_id == id
                && *account_id == c.account_id
                && *role_name == c.role_name
            {
                name.clone_from(&c.account_name);
                email.clone_from(&c.email);
                matched[i] = true;
                found = true;
            }
        }
        if found {
            continue;
        }
        let profile_id = profile_id_for(ws, DEFAULT_PROFILE);
        let region = ws
            .integration(id)
            .and_then(|i| i.session_region.clone())
            .unwrap_or_else(|| ws.settings.default_region.clone());
        ws.sessions.push(Session {
            id: Uuid::new_v4(),
            name: c.account_name,
            region,
            profile_id,
            status: SessionStatus::Inactive,
            start_time: None,
            session_token_expiration: None,
            kind: SessionKind::SsoRole {
                role_arn: format!("arn:aws:iam::{}/{}", c.account_id, c.role_name),
                account_id: c.account_id,
                role_name: c.role_name,
                integration_id: id,
                email: c.email,
            },
        });
        matched.push(true);
        added += 1;
    }
    let gone = ws
        .sessions
        .iter()
        .zip(&matched)
        .filter(|(s, m)| {
            !**m && matches!(&s.kind, SessionKind::SsoRole { integration_id, .. }
                    if *integration_id == id)
        })
        .map(|(s, _)| s.id)
        .collect();
    Diff { added, gone }
}
