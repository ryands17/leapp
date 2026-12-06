//! Create, edit, logout and delete of AWS SSO integrations (spec 11.4, 14.6, F4).

use uuid::Uuid;

use crate::error::{Error, Field, Result};
use crate::model::{Integration, IntegrationId, IntegrationUpdate, NewIntegration, SessionStatus};
use crate::sso::{bump_login_generation, token_key};
use crate::{Leapp, check_region, regions, required, store};

impl Leapp {
    /// Adds an integration with no login. The checks are in the order of the form fields: the
    /// alias must not be empty; the portal URL (trimmed) must start with `https://` or `http://`
    /// and have a host; the portal region must be one of `regions::REGIONS`.
    pub fn create_integration(&self, req: NewIntegration) -> Result<IntegrationId> {
        let alias = required(Field::Alias, &req.alias)?;
        let portal_url = check_portal_url(&req.portal_url)?;
        check_portal_region(&req.portal_region)?;
        let session_region = check_session_region(req.session_region.as_deref())?;

        let id = Uuid::new_v4();
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        next.integrations.push(Integration {
            id,
            alias: alias.to_string(),
            portal_url: portal_url.to_string(),
            portal_region: req.portal_region.clone(),
            session_region,
            access_token_expiration: None,
        });
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(id)
    }

    /// Changes the alias, portal URL and portal region of the integration `id`, with the checks
    /// of `create_integration`.
    ///
    /// A change of the portal URL (trimmed) or of the portal region ends the login (F45-D4): it
    /// deletes the access token, clears `access_token_expiration` and bumps the login
    /// generation, so that a login or sync in flight keeps nothing and returns
    /// `Error::IntegrationChanged`. It makes no `Logout` call. Active sessions stay active; their
    /// next refresh or start logs in again. A change of the alias only keeps the token.
    ///
    /// The token delete and the save are one step under `token_lock`. The `state` lock is not
    /// held during the keychain delete.
    ///
    /// # Errors
    ///
    /// - `Error::InvalidInput`: a check failed. Nothing changes.
    /// - `Error::IntegrationNotFound`: there is no integration `id`. Nothing changes.
    /// - An error of the keychain delete or of the workspace save.
    pub fn update_integration(&self, id: IntegrationId, req: IntegrationUpdate) -> Result<()> {
        let alias = required(Field::Alias, &req.alias)?;
        let portal_url = check_portal_url(&req.portal_url)?;
        check_portal_region(&req.portal_region)?;
        let session_region = check_session_region(req.session_region.as_deref())?;

        let _token = self.token_lock.lock().unwrap();
        let portal_changed = {
            let state = self.state.lock().unwrap();
            let old = state
                .ws
                .integration(id)
                .ok_or(Error::IntegrationNotFound(id))?;
            old.portal_url != portal_url || old.portal_region != req.portal_region
        };
        if portal_changed {
            // No lock but `token_lock` is held here.
            self.config.secrets.delete(&token_key(id))?;
        }
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        let integration = next
            .integrations
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or(Error::IntegrationNotFound(id))?;
        integration.alias = alias.to_string();
        integration.portal_url = portal_url.to_string();
        integration.portal_region.clone_from(&req.portal_region);
        integration.session_region = session_region;
        if portal_changed {
            integration.access_token_expiration = None;
            // Also if the save below fails: the token is gone already.
            bump_login_generation(&mut state, id);
        }
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }

    /// Logs out of the integration `id` (spec F4, F45-D3):
    ///
    /// 1. Ends the login: a login or sync in flight keeps nothing, the access token is deleted
    ///    and `access_token_expiration` is cleared.
    /// 2. If the token was valid, sends `Logout` with it. Each error of this call is ignored:
    ///    the token is gone locally in all cases. With no valid token, no call.
    /// 3. Stops each `Active` SSO Role session of the integration, and each `Active` chained
    ///    session below one of them, at each depth (owner decision 2026-12-01). The chained
    ///    sessions stop before their parents. A stop does not look at the parent, so the order
    ///    cannot make a stop fail. Sessions of other integrations and chains below other
    ///    sessions do not stop.
    ///
    /// This function does blocking file and keychain I/O. Call it from a task that may block.
    ///
    /// # Errors
    ///
    /// - `Error::IntegrationNotFound`: there is no integration `id`.
    /// - An error of the keychain delete or of the workspace save in step 1.
    /// - The first error of a stop other than `Error::BackupMissing`, else `BackupMissing` if a
    ///   backup was missing. The other sessions stopped.
    pub async fn logout(&self, id: IntegrationId) -> Result<()> {
        if let Some(token) = self.end_sso_login(id)? {
            let region = {
                let state = self.state.lock().unwrap();
                state.ws.integration(id).map(|i| i.portal_region.clone())
            };
            if let Some(region) = region
                && let Err(e) = self
                    .portal_client(&region)
                    .logout()
                    .access_token(token)
                    .send()
                    .await
            {
                tracing::warn!(error = %e, "the portal logout failed; the token is gone here");
            }
        }

        let active: Vec<_> = {
            let state = self.state.lock().unwrap();
            let ws = &state.ws;
            ws.sessions_of(id)
                .into_iter()
                .flat_map(|sso| {
                    // The chained sessions first, the deepest first, then the SSO session.
                    let mut tree = ws.descendants(sso);
                    tree.reverse();
                    tree.push(sso);
                    tree
                })
                .filter(|s| {
                    ws.session(*s)
                        .is_some_and(|s| s.status == SessionStatus::Active)
                })
                .collect()
        };
        let mut failure = None;
        let mut backup_missing = None;
        for session in active {
            match self.stop(session).await {
                // The user deleted it meanwhile: it is not active.
                Ok(()) | Err(Error::NotFound(_)) => {}
                Err(Error::BackupMissing(p)) => {
                    backup_missing.get_or_insert(Error::BackupMissing(p));
                }
                Err(e) => {
                    failure.get_or_insert(e);
                }
            }
        }
        match failure.or(backup_missing) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Deletes the integration `id` (F45-D19): `logout`, then `delete_session` for each of its
    /// SSO Role sessions (their chained sessions go too), then the integration.
    ///
    /// A busy session (`Error::ProfilePending`) stops the delete with that error: the
    /// integration stays, the sessions deleted so far stay deleted, and the user can try again.
    ///
    /// This function does blocking file and keychain I/O. Call it from a task that may block.
    ///
    /// # Errors
    ///
    /// - `Error::IntegrationNotFound`: there is no integration `id`.
    /// - An error of `logout` other than `Error::BackupMissing`, or of a `delete_session`. The
    ///   integration stays.
    /// - `Error::IntegrationChanged`: a sync added sessions during the delete. The integration
    ///   and those sessions stay.
    /// - An error of the workspace save. The integration stays.
    /// - `Error::BackupMissing` after the integration is deleted, if a stop missed a backup.
    pub async fn delete_integration(&self, id: IntegrationId) -> Result<()> {
        let mut backup_missing = None;
        match self.logout(id).await {
            Ok(()) => {}
            Err(Error::BackupMissing(p)) => backup_missing = Some(Error::BackupMissing(p)),
            Err(e) => return Err(e),
        }
        let sessions = self.state.lock().unwrap().ws.sessions_of(id);
        for session in sessions {
            match self.delete_session(session).await {
                // The user deleted it meanwhile.
                Ok(()) | Err(Error::NotFound(_)) => {}
                Err(Error::BackupMissing(p)) => {
                    backup_missing.get_or_insert(Error::BackupMissing(p));
                }
                Err(e) => return Err(e),
            }
        }

        {
            // The same step as `save_sso_token`: a login that saves its token after this sees
            // that the integration is gone, and a token that it saved before is deleted below.
            let _token = self.token_lock.lock().unwrap();
            {
                let mut state = self.state.lock().unwrap();
                if state.ws.integration(id).is_none() {
                    return Err(Error::IntegrationNotFound(id));
                }
                if !state.ws.sessions_of(id).is_empty() {
                    return Err(Error::IntegrationChanged);
                }
                let mut next = state.ws.clone();
                next.integrations.retain(|i| i.id != id);
                store::save(&self.workspace_path, &next)?;
                state.ws = next;
                state.login_generation.remove(&id);
            }
            // No lock but `token_lock` is held here.
            self.config.secrets.delete(&token_key(id))?;
        }
        self.logins.lock().unwrap().remove(&id);
        match backup_missing {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Sets `region` as the region of each SSO Role session of the integration `id`, and as
    /// its `session_region`, in one save (spec F5, F45-D21). Sessions of other integrations and
    /// chained sessions do not change.
    ///
    /// If each session of `id` and the `session_region` have `region` already, it does nothing:
    /// no stop, no start, no save. Else it uses `change_sessions`: the `Active` sessions stop
    /// and start again in the new region. The restarts share one login if the token ended.
    ///
    /// This function does blocking file and keychain I/O. Call it from a task that may block.
    ///
    /// # Errors
    ///
    /// - `Error::InvalidInput` (`Field::Region`): `region` is not one of `regions::REGIONS`.
    /// - `Error::IntegrationNotFound`: there is no integration `id`.
    /// - `Error::ProfilePending`: a session of `id` is busy. Nothing changes.
    /// - `Error::IntegrationChanged`: a sync added or removed a session of `id` during the
    ///   call. Nothing changes.
    /// - The errors of `change_sessions`.
    pub async fn set_region_for_all(&self, id: IntegrationId, region: &str) -> Result<()> {
        check_region(region)?;
        let mut sessions = {
            let state = self.state.lock().unwrap();
            let ws = &state.ws;
            let integration = ws.integration(id).ok_or(Error::IntegrationNotFound(id))?;
            let sessions = ws.sessions_of(id);
            let all_set = integration.session_region.as_deref() == Some(region)
                && sessions
                    .iter()
                    .all(|&s| ws.session(s).is_some_and(|s| s.region == region));
            if all_set {
                return Ok(());
            }
            sessions
        };
        sessions.sort_unstable();
        self.change_sessions(&sessions, |ws| {
            let mut now = ws.sessions_of(id);
            now.sort_unstable();
            if now != sessions {
                return Err(Error::IntegrationChanged);
            }
            ws.integrations
                .iter_mut()
                .find(|i| i.id == id)
                .ok_or(Error::IntegrationNotFound(id))?
                .session_region = Some(region.to_string());
            for s in ws.sessions.iter_mut().filter(|s| sessions.contains(&s.id)) {
                s.region = region.to_string();
            }
            Ok(())
        })
        .await
    }
}

/// The trimmed portal URL, if it starts with `https://` or `http://` and has a host. It is used
/// as typed: no redirect is followed (F45-D11).
fn check_portal_url(url: &str) -> Result<&str> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host = rest.and_then(|r| r.split(['/', '?', '#']).next());
    let valid = host.is_some_and(|h| !h.is_empty()) && !url.chars().any(char::is_whitespace);
    if !valid {
        return Err(Error::InvalidInput {
            field: Field::PortalUrl,
            message: "must start with https://".into(),
        });
    }
    Ok(url)
}

/// The session region to save: `None` if `region` is `None` or empty after trim, else the
/// trimmed region, which must be one of `regions::REGIONS`.
fn check_session_region(region: Option<&str>) -> Result<Option<String>> {
    match region.map(str::trim) {
        None | Some("") => Ok(None),
        Some(region) if regions::REGIONS.contains(&region) => Ok(Some(region.to_string())),
        Some(region) => Err(Error::InvalidInput {
            field: Field::SessionRegion,
            message: format!("unknown region \"{region}\""),
        }),
    }
}

fn check_portal_region(region: &str) -> Result<()> {
    if !regions::REGIONS.contains(&region) {
        return Err(Error::InvalidInput {
            field: Field::PortalRegion,
            message: format!("unknown region \"{region}\""),
        });
    }
    Ok(())
}
