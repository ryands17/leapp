//! The sync of an integration (spec 11.4 step 5): one SSO Role session for each role of each
//! account of the portal.

use uuid::Uuid;

use super::portal::{list_accounts, list_roles};
use super::{SyncProgress, SyncReport};
use crate::error::{Error, Result};
use crate::model::{
    DEFAULT_PROFILE, IntegrationId, Session, SessionKind, SessionStatus, Workspace,
};
use crate::{Leapp, profile_id_for, store};

/// A role that the portal gives.
struct Candidate {
    account_id: String,
    account_name: String,
    email: String,
    role_name: String,
}

impl Leapp {
    /// Syncs the sessions of the integration `id` with its portal. It logs in first if there is
    /// no valid access token. It lists all accounts and their roles, then adds a session for each
    /// role that has none: name = account name, region = the default region, named profile
    /// `default`. `on_progress` gets the number of accounts done after each account.
    pub async fn sync_integration(
        &self,
        id: IntegrationId,
        on_progress: &(dyn Fn(SyncProgress) + Send + Sync),
    ) -> Result<SyncReport> {
        let token = self.sso_token(id).await?;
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
        let accounts = list_accounts(&client, &token).await?;
        let total = accounts.len();
        let mut candidates = Vec::new();
        for (i, account) in accounts.into_iter().enumerate() {
            for role_name in list_roles(&client, &token, &account.id).await? {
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

        let mut state = self.state.lock().unwrap();
        if state.closing {
            return Err(Error::Closing);
        }
        if state.ws.integration(id).is_none() {
            return Err(Error::IntegrationNotFound(id));
        }
        let mut next = state.ws.clone();
        let added = add_new(&mut next, id, candidates);
        if added > 0 {
            store::save(&self.workspace_path, &next)?;
            state.ws = next;
        }
        Ok(SyncReport {
            added,
            removed: 0,
            kept_back: 0,
        })
    }
}

/// Adds a session for each candidate that has no session of `id` with its account and role.
/// Returns the number of new sessions.
fn add_new(ws: &mut Workspace, id: IntegrationId, candidates: Vec<Candidate>) -> usize {
    let mut added = 0;
    for c in candidates {
        let exists = ws.sessions.iter().any(|s| {
            matches!(&s.kind, SessionKind::SsoRole { integration_id, account_id, role_name, .. }
                if *integration_id == id && *account_id == c.account_id && *role_name == c.role_name)
        });
        if exists {
            continue;
        }
        let profile_id = profile_id_for(ws, DEFAULT_PROFILE);
        let region = ws.settings.default_region.clone();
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
        added += 1;
    }
    added
}
