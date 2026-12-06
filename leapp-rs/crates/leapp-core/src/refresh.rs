//! Refresh of old active sessions (spec 10.4, F1-R2, F1-R7).

use jiff::{SignedDuration, Timestamp};

use crate::error::Error;
use crate::model::{IntegrationId, Session, SessionId, SessionKind, SessionStatus};
use crate::{Leapp, State};

/// The interval at which the app calls `Leapp::refresh_tick` (F1-R7: core has no timer).
pub const REFRESH_TICK: std::time::Duration = std::time::Duration::from_secs(10);

/// An `Active` session is refreshed when `now - start_time` is greater than this.
pub const SESSION_DURATION: SignedDuration = SignedDuration::from_secs(1200);

/// The result of one `refresh_tick`.
#[derive(Debug, Default)]
pub struct RefreshReport {
    pub refreshed: Vec<SessionId>,
    pub failures: Vec<RefreshFailure>,
    /// SSO logins whose access token ended and that have an `Active` session. Each token
    /// expiration is listed one time.
    pub logins_expired: Vec<ExpiredLogin>,
}

impl RefreshReport {
    pub fn is_empty(&self) -> bool {
        self.refreshed.is_empty() && self.failures.is_empty() && self.logins_expired.is_empty()
    }
}

/// An SSO login that ended while a session of its integration is `Active`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpiredLogin {
    pub integration_id: IntegrationId,
    pub alias: String,
}

/// Why a refresh stopped a session. `Display` gives the short text for the app.
#[derive(Clone, Debug, PartialEq)]
pub enum StopReason {
    /// The refresh needs an SSO login. `already_reported`: core listed this integration in
    /// `RefreshReport::logins_expired` for the same token expiration (this tick or earlier).
    SsoLoginExpired {
        integration_id: IntegrationId,
        alias: String,
        already_reported: bool,
    },
    MfaNeeded,
    /// Any other error: its text, cut to `OTHER_REASON_CHARS` characters.
    Other(String),
}

/// The longest text of `StopReason::Other`, in characters.
const OTHER_REASON_CHARS: usize = 80;

impl StopReason {
    /// The reason for an error that holds no login or MFA need: its text, cut on a character
    /// boundary.
    pub fn from_error(error: &Error) -> StopReason {
        StopReason::Other(error.to_string().chars().take(OTHER_REASON_CHARS).collect())
    }
}

impl std::fmt::Display for StopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StopReason::SsoLoginExpired { .. } => f.write_str("SSO login expired"),
            StopReason::MfaNeeded => f.write_str("MFA code needed"),
            StopReason::Other(text) => f.write_str(text),
        }
    }
}

/// An error of a refresh that failed. The session is `Inactive`. A session can have two entries
/// in one report: the first is the error of the refresh, the second the error of the release of
/// its profile (for example `Error::BackupMissing`).
#[derive(Debug)]
pub struct RefreshFailure {
    pub session_id: SessionId,
    pub session_name: String,
    pub error: Error,
    pub reason: StopReason,
}

/// What one refresh did.
pub(crate) enum Refresh {
    /// The session was not refreshed this tick, and nothing failed.
    Skipped,
    Done,
    /// The refresh failed and the session is stopped. The first error is the one of the refresh;
    /// a second one is from the release of the profile (for example `Error::BackupMissing`).
    Failed {
        name: String,
        errors: Vec<Error>,
    },
}

/// `Active`, and started more than `SESSION_DURATION` before `now`.
pub(crate) fn is_due(session: &Session, now: Timestamp) -> bool {
    session.status == SessionStatus::Active
        && session
            .start_time
            .is_some_and(|start| now.duration_since(start) > SESSION_DURATION)
}

impl Leapp {
    /// One pass of the refresh loop (F1-R7: the app calls it every `REFRESH_TICK`). Each session
    /// that is due is refreshed, one after another. A session that an edit, a stop or a start
    /// has now is skipped this tick. After `shutdown` began, it does nothing.
    ///
    /// This function does blocking file and keychain I/O. Call it from a task that may block.
    pub async fn refresh_tick(&self) -> RefreshReport {
        let mut report = RefreshReport::default();
        let due: Vec<SessionId> = {
            let mut state = self.state.lock().unwrap();
            if state.closing {
                return RefreshReport::default();
            }
            let now = self.config.clock.now();
            // Before the refreshes: a refresh that stops a session must still see it `Active`.
            report.logins_expired = expired_logins(&mut state, now);
            for login in &report.logins_expired {
                tracing::info!(integration = %login.alias, "SSO login expired");
            }
            state
                .ws
                .sessions
                .iter()
                .filter(|s| is_due(s, now))
                .map(|s| s.id)
                .collect()
        };
        for id in due {
            match self.refresh_session(id).await {
                Refresh::Skipped => {}
                Refresh::Done => {
                    tracing::info!(
                        session_id = %id,
                        session = %self.session_name(id),
                        "session refreshed"
                    );
                    report.refreshed.push(id);
                }
                Refresh::Failed { name, errors } => {
                    for error in &errors {
                        tracing::warn!(
                            session_id = %id,
                            session = %name,
                            error = %error,
                            "session refresh failed; the session is stopped"
                        );
                    }
                    report
                        .failures
                        .extend(errors.into_iter().map(|error| RefreshFailure {
                            session_id: id,
                            session_name: name.clone(),
                            reason: self.stop_reason(&error),
                            error,
                        }));
                }
            }
        }
        report
    }
}

/// The integrations whose token ended at or before `now`, that have an `Active` SSO session and
/// that `state` did not list for this expiration yet. It records what it lists.
fn expired_logins(state: &mut State, now: Timestamp) -> Vec<ExpiredLogin> {
    let mut listed = Vec::new();
    for integration in &state.ws.integrations {
        let Some(expiration) = integration.access_token_expiration else {
            continue;
        };
        let has_active = state.ws.sessions.iter().any(|s| {
            s.status == SessionStatus::Active
                && matches!(&s.kind, SessionKind::SsoRole { integration_id, .. }
                    if *integration_id == integration.id)
        });
        if expiration <= now
            && has_active
            && state.reported_expiry.get(&integration.id) != Some(&expiration)
        {
            listed.push((integration.id, expiration, integration.alias.clone()));
        }
    }
    listed
        .into_iter()
        .map(|(integration_id, expiration, alias)| {
            state.reported_expiry.insert(integration_id, expiration);
            ExpiredLogin {
                integration_id,
                alias,
            }
        })
        .collect()
}

impl Leapp {
    /// The reason that a refresh stopped a session with `error`.
    fn stop_reason(&self, error: &Error) -> StopReason {
        match error {
            Error::MfaNeeded => StopReason::MfaNeeded,
            Error::SsoLoginNeeded(id) => {
                let state = self.state.lock().unwrap();
                let integration = state.ws.integration(*id);
                // `None`: a forgotten token (a 401), so no expiration was reported.
                let expiration = integration.and_then(|i| i.access_token_expiration);
                StopReason::SsoLoginExpired {
                    integration_id: *id,
                    alias: integration.map(|i| i.alias.clone()).unwrap_or_default(),
                    already_reported: expiration.is_some()
                        && state.reported_expiry.get(id) == expiration.as_ref(),
                }
            }
            other => StopReason::from_error(other),
        }
    }
}
