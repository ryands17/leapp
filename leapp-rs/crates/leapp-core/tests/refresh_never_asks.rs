//! F8 Task 3: a refresh never asks the user (no MFA question, no SSO login). It stops the session
//! and says why; the report lists SSO logins that expired.

mod common;

use std::sync::Arc;

use common::{Harness, ManualClock, no_progress, two_accounts};
use jiff::SignedDuration;
use leapp_core::{
    ExpiredLogin, IntegrationId, RefreshReport, SessionId, SessionKind, SessionStatus, StopReason,
};

const DEVICE: &str = "arn:aws:iam::123456789012:mfa/dev";

fn secs(n: i64) -> SignedDuration {
    SignedDuration::from_secs(n)
}

fn sso_session(h: &Harness) -> SessionId {
    h.leapp
        .workspace()
        .sessions
        .iter()
        .find(|s| {
            matches!(&s.kind, SessionKind::SsoRole { account_id, role_name, .. }
            if account_id == "111111111111" && role_name == "Admin")
        })
        .unwrap()
        .id
}

fn status(h: &Harness, id: SessionId) -> SessionStatus {
    h.leapp.workspace().session(id).unwrap().status
}

async fn synced() -> (Harness, Arc<ManualClock>, IntegrationId, SessionId) {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let admin = sso_session(&h);
    (h, clock, id, admin)
}

fn single_failure(report: &RefreshReport) -> &StopReason {
    assert_eq!(report.failures.len(), 1, "{report:?}");
    &report.failures[0].reason
}

#[tokio::test]
async fn refresh_with_expired_sso_token_stops_without_login() {
    let (h, clock, _id, admin) = synced().await;
    h.leapp.start(admin).await.unwrap();
    // The sync login is the only login so far.
    let (urls, codes) = (h.opener.urls().len(), h.prompter.device_codes().len());
    clock.advance(secs(36001));

    let report = h.leapp.refresh_tick().await;

    assert_eq!(status(&h, admin), SessionStatus::Inactive);
    assert!(
        !h.credentials_text()
            .unwrap_or_default()
            .contains("[default]")
    );
    assert_eq!(h.fake.count("RegisterClient"), 1);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(h.fake.count("CreateToken"), 1);
    assert_eq!(h.opener.urls().len(), urls);
    assert_eq!(h.prompter.device_codes().len(), codes);
    assert!(matches!(single_failure(&report),
        StopReason::SsoLoginExpired { alias, .. } if alias == "my-org"));
}

#[tokio::test]
async fn refresh_on_401_does_not_log_in_again() {
    let (h, clock, _id, admin) = synced().await;
    h.leapp.start(admin).await.unwrap();
    clock.advance(secs(1300));
    h.fake
        .fail_next("GetRoleCredentials", 401, "UnauthorizedException", "nope");

    let report = h.leapp.refresh_tick().await;

    assert_eq!(status(&h, admin), SessionStatus::Inactive);
    assert!(!h.credentials_text().unwrap_or_default().contains("ASIASSO"));
    assert_eq!(h.fake.count("RegisterClient"), 1);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(h.fake.count("CreateToken"), 1);
    assert_eq!(h.opener.urls().len(), 1);
    assert_eq!(h.prompter.device_codes().len(), 1);
    assert!(matches!(
        single_failure(&report),
        StopReason::SsoLoginExpired {
            already_reported: false,
            ..
        }
    ));
}

#[tokio::test]
async fn refresh_that_needs_mfa_stops_with_mfa_needed() {
    let (h, clock) = Harness::with_manual_clock().await;
    let mut req = h.iam_user("dev", "default");
    req.mfa_device = Some(DEVICE.to_string());
    let id = h.leapp.create_iam_user(req).unwrap();
    h.prompter.mfa_answers(vec![Some("123456"), Some("654321")]);
    h.leapp.start(id).await.unwrap();
    // The cached token has less than the reuse margin left.
    clock.advance(secs(35000));

    let report = h.leapp.refresh_tick().await;

    assert_eq!(
        h.prompter.mfa_asked(),
        ["dev"],
        "only the question of the start"
    );
    assert_eq!(status(&h, id), SessionStatus::Inactive);
    assert_eq!(h.fake.count("GetSessionToken"), 1);
    assert_eq!(*single_failure(&report), StopReason::MfaNeeded);
}

#[tokio::test]
async fn a_cached_token_still_refreshes_an_mfa_session() {
    let (h, clock) = Harness::with_manual_clock().await;
    let mut req = h.iam_user("dev", "default");
    req.mfa_device = Some(DEVICE.to_string());
    let id = h.leapp.create_iam_user(req).unwrap();
    h.prompter.mfa_answers(vec![Some("123456")]);
    h.leapp.start(id).await.unwrap();
    clock.advance(secs(1300));

    let report = h.leapp.refresh_tick().await;

    assert_eq!(report.refreshed, vec![id]);
    assert_eq!(h.prompter.mfa_asked(), ["dev"]);
}

#[tokio::test]
async fn refresh_never_logs_in_and_other_sessions_still_refresh() {
    let (h, clock, _id, admin) = synced().await;
    let iam = h.leapp.create_iam_user(h.iam_user("dev", "other")).unwrap();
    h.leapp.start(admin).await.unwrap();
    h.leapp.start(iam).await.unwrap();
    clock.advance(secs(36001));

    let report = h.leapp.refresh_tick().await;

    assert_eq!(report.refreshed, vec![iam]);
    assert_eq!(status(&h, iam), SessionStatus::Active);
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].session_id, admin);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
}

#[tokio::test]
async fn start_still_logs_in_when_the_token_expired() {
    let (h, clock, _id, admin) = synced().await;
    clock.advance(secs(36001));

    h.leapp.start(admin).await.unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(h.prompter.device_codes().len(), 2);
    assert_eq!(status(&h, admin), SessionStatus::Active);
}

#[tokio::test]
async fn login_expiry_is_reported_once() {
    let (h, clock, id, admin) = synced().await;
    // No active session: never listed.
    clock.advance(secs(36001));
    let report = h.leapp.refresh_tick().await;
    assert!(report.logins_expired.is_empty(), "{report:?}");

    // A new login gives a new expiration; an active session now.
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    h.leapp.start(admin).await.unwrap();
    // The fake token lives 28800 s; the session refreshes with the token that is left.
    clock.advance(secs(28700));
    assert!(h.leapp.refresh_tick().await.logins_expired.is_empty());
    clock.advance(secs(150));
    let report = h.leapp.refresh_tick().await;
    assert_eq!(
        report.logins_expired,
        vec![ExpiredLogin {
            integration_id: id,
            alias: "my-org".to_string()
        }]
    );
    let again = h.leapp.refresh_tick().await;
    assert!(again.logins_expired.is_empty(), "{again:?}");
}

#[tokio::test]
async fn stop_after_reported_expiry_is_marked() {
    let (h, clock, id, admin) = synced().await;
    // Start late in the token life, so that the session is young when the token ends.
    clock.advance(secs(28700));
    h.leapp.start(admin).await.unwrap();
    clock.advance(secs(150));
    let first = h.leapp.refresh_tick().await;
    assert_eq!(first.logins_expired.len(), 1, "{first:?}");
    assert!(first.failures.is_empty());
    clock.advance(secs(1100));

    let second = h.leapp.refresh_tick().await;

    assert_eq!(
        *single_failure(&second),
        StopReason::SsoLoginExpired {
            integration_id: id,
            alias: "my-org".to_string(),
            already_reported: true
        }
    );
}

#[test]
fn stop_reasons_have_the_texts_for_the_app() {
    let id = IntegrationId::nil();
    let sso = StopReason::SsoLoginExpired {
        integration_id: id,
        alias: "a".into(),
        already_reported: false,
    };
    assert_eq!(sso.to_string(), "SSO login expired");
    assert_eq!(StopReason::MfaNeeded.to_string(), "MFA code needed");
    assert_eq!(StopReason::Other(String::new()).to_string(), "");
    let long = "é".repeat(100);
    let text = StopReason::from_error(&leapp_core::Error::Aws(long)).to_string();
    assert_eq!(text.chars().count(), 80);
}
