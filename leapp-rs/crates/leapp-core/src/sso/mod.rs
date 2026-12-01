//! AWS SSO integrations (spec 11.4): the device-code login, the portal calls and the sync.

mod oidc;
mod portal;
mod sync;
mod throttle;

pub(crate) use oidc::LoginSlot;
pub(crate) use portal::{RoleCall, RoleKeys, role_credentials};

use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use crate::State;
use crate::model::IntegrationId;

/// An access token is used while more than this is left; else the action logs in first
/// (F45-D13).
pub const SSO_TOKEN_MARGIN: SignedDuration = SignedDuration::from_secs(60);
/// The page size of `ListAccounts` and `ListAccountRoles` (spec 11.4).
pub const SSO_PAGE_SIZE: i32 = 30;
/// At most this number of `ListAccountRoles` calls start in one throttle window (F45-D2).
pub const SSO_MAX_TPS: usize = 5;
/// The throttle window of `ListAccountRoles` (F45-D2). The 0.1 s margin keeps 6 calls out of any
/// 1 s window at the server, where the arrival times jitter.
pub const SSO_THROTTLE_WINDOW: Duration = Duration::from_millis(1100);
/// The waits before the retries of a `ListAccountRoles` call that AWS throttled (F45-D2). The
/// throttle error after the last wait fails the sync.
pub const SSO_RETRY_BACKOFF: [Duration; 3] = [
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
];

/// The operation timeout of each SSO and SSO-OIDC call (F45-D20).
const SSO_TIMEOUT: Duration = Duration::from_secs(10);

/// The result of a sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncReport {
    /// New sessions.
    pub added: usize,
    /// Sessions whose role is gone on the portal and that the sync deleted.
    pub removed: usize,
    /// Sessions whose role is gone, but that were busy; the next sync removes them (F45-D5).
    pub kept_back: usize,
}

/// The progress of a sync: `done` of `total` accounts have their roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncProgress {
    pub integration_id: IntegrationId,
    pub done: usize,
    pub total: usize,
}

/// The secret store key of the access token of an integration (F45-D10).
pub(crate) fn token_key(id: IntegrationId) -> String {
    format!("sso-token-{id}")
}

/// Whether an access token that ends at `expiration` has more than `SSO_TOKEN_MARGIN` left at
/// `now`. If not, an action that needs the token logs in first (F45-D13).
pub(crate) fn token_is_usable(expiration: Option<Timestamp>, now: Timestamp) -> bool {
    expiration.is_some_and(|e| e.duration_since(now) > SSO_TOKEN_MARGIN)
}

/// The login generation of the integration (missing = 0).
pub(crate) fn login_generation(state: &State, id: IntegrationId) -> u64 {
    state.login_generation.get(&id).copied().unwrap_or(0)
}

/// Makes each login and sync of the integration that is in flight invalid: such a login keeps no
/// token and such a sync saves no sessions; each one returns `Error::IntegrationChanged`
/// (F45-D4).
pub(crate) fn bump_login_generation(state: &mut State, id: IntegrationId) {
    *state.login_generation.entry(id).or_insert(0) += 1;
}
