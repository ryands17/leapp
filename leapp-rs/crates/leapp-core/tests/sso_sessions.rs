//! F4 SSO Role sessions (spec 11.3, design 4.2): start, refresh, the login again after a 401
//! (F45-D9), an SSO session as the parent of a chained session (F45-D6), and the edits that an
//! SSO session refuses. All calls go to `fake-aws`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{DeviceAnswer, Harness, ManualClock, no_progress, two_accounts};
use jiff::SignedDuration;
use leapp_core::{
    Error, IamRoleChainedUpdate, IamUserUpdate, IntegrationId, NewIamRoleChained, SessionId,
    SessionKind, SessionStatus,
};

const MINE: &str = "[default]\naws_access_key_id = MYKEY\naws_secret_access_key = MYSECRET\n";
const UNAUTHORIZED: &str = "Session token not found or invalid";

fn param<'a>(r: &'a fake_aws::Recorded, key: &str) -> Option<&'a str> {
    r.params.get(key).map(String::as_str)
}

/// The requests of `action`, oldest first.
fn calls(h: &Harness, action: &str) -> Vec<fake_aws::Recorded> {
    h.fake
        .requests()
        .into_iter()
        .filter(|r| r.action == action)
        .collect()
}

/// The SSO Role session of `account` and `role`.
fn sso_session(h: &Harness, account: &str, role: &str) -> SessionId {
    h.leapp
        .workspace()
        .sessions
        .iter()
        .find(|s| {
            matches!(&s.kind, SessionKind::SsoRole { account_id, role_name, .. }
                if account_id == account && role_name == role)
        })
        .unwrap_or_else(|| panic!("no session for {account}/{role}"))
        .id
}

fn status(h: &Harness, id: SessionId) -> SessionStatus {
    h.leapp.workspace().session(id).unwrap().status
}

fn token_of(h: &Harness, id: IntegrationId) -> Option<String> {
    h.secrets
        .snapshot()
        .get(&format!("sso-token-{id}"))
        .cloned()
}

/// Logs in and syncs `two_accounts`. Returns the session `prod/Admin`.
async fn synced() -> (Harness, Arc<ManualClock>, IntegrationId, SessionId) {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let admin = sso_session(&h, "111111111111", "Admin");
    (h, clock, id, admin)
}

fn unauthorized(h: &Harness) {
    h.fake.fail_next(
        "GetRoleCredentials",
        401,
        "UnauthorizedException",
        UNAUTHORIZED,
    );
}

#[tokio::test]
async fn a_failed_role_call_logs_in_again_one_time() {
    let (h, _clock, id, admin) = synced().await;
    h.fake.revoke_sso_tokens();

    h.leapp.start(admin).await.unwrap();

    assert_eq!(h.fake.count("GetRoleCredentials"), 2);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    let roles = calls(&h, "GetRoleCredentials");
    assert_eq!(roles[0].bearer_token.as_deref(), Some("fake-sso-access-1"));
    assert_eq!(roles[1].bearer_token.as_deref(), Some("fake-sso-access-2"));
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
    assert_eq!(status(&h, admin), SessionStatus::Active);
    let text = h.credentials_text().unwrap();
    assert!(text.contains("aws_access_key_id = ASIASSO0001"), "{text}");
}

#[tokio::test]
async fn a_second_401_fails_the_start() {
    let (h, _clock, id, admin) = synced().await;
    h.write_credentials(MINE);
    unauthorized(&h);
    unauthorized(&h);

    let err = h.leapp.start(admin).await.unwrap_err();

    match err {
        Error::Aws(m) => assert_eq!(m, UNAUTHORIZED),
        other => panic!("expected an AWS error, got {other:?}"),
    }
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(h.fake.count("GetRoleCredentials"), 2);
    // The new token of the login again is kept; only the token that got the first 401 went.
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
}

/// After a 401 the token is gone and the integration is offline, also when the login again is
/// cancelled: the toolbar sync then skips it (F45-D14).
#[tokio::test]
async fn a_cancelled_login_after_a_401_leaves_the_integration_offline() {
    let (h, _clock, id, admin) = synced().await;
    h.fake.revoke_sso_tokens();
    h.prompter.device_answers(vec![DeviceAnswer::Cancel]);

    let err = h.leapp.start(admin).await.unwrap_err();

    assert!(matches!(err, Error::SsoLoginCancelled), "{err:?}");
    assert_eq!(token_of(&h, id), None);
    let ws = h.leapp.workspace();
    assert_eq!(ws.integration(id).unwrap().access_token_expiration, None);
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    let saved = &file["integrations"][0]["access_token_expiration"];
    assert!(saved.is_null(), "{saved}");
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
    assert_eq!(h.fake.count("GetRoleCredentials"), 1);
    assert!(h.leapp.sync_all(&no_progress).await.is_empty());
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
}

#[tokio::test]
async fn another_role_error_does_not_log_in() {
    let (h, _clock, id, admin) = synced().await;
    h.fake
        .fail_next("GetRoleCredentials", 403, "ForbiddenException", "no access");

    let err = h.leapp.start(admin).await.unwrap_err();

    assert!(err.to_string().contains("no access"), "{err}");
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(h.fake.count("GetRoleCredentials"), 1);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-1"));
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
}

#[tokio::test]
async fn a_start_logs_in_when_the_token_expired() {
    let (h, clock, id, admin) = synced().await;
    clock.advance(SignedDuration::from_secs(28801));

    h.leapp.start(admin).await.unwrap();

    assert_eq!(h.prompter.device_codes().len(), 2);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    let roles = calls(&h, "GetRoleCredentials");
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0].bearer_token.as_deref(), Some("fake-sso-access-2"));
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
    assert_eq!(status(&h, admin), SessionStatus::Active);
}

#[tokio::test]
async fn an_active_sso_session_is_refreshed() {
    let (h, clock, _id, admin) = synced().await;
    h.leapp.start(admin).await.unwrap();
    clock.advance(SignedDuration::from_secs(1201));

    let report = h.leapp.refresh_tick().await;

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.refreshed, [admin]);
    let text = h.credentials_text().unwrap();
    assert!(text.contains("aws_access_key_id = ASIASSO0002"), "{text}");
    assert!(
        text.contains("aws_session_token = fake-sso-token-2"),
        "{text}"
    );
    assert_eq!(h.fake.count("GetRoleCredentials"), 2);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(status(&h, admin), SessionStatus::Active);
}

#[tokio::test]
async fn a_refresh_logs_in_when_the_token_expired() {
    let (h, clock, id, admin) = synced().await;
    h.leapp.start(admin).await.unwrap();
    clock.advance(SignedDuration::from_secs(28801));

    let report = h.leapp.refresh_tick().await;

    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.refreshed, [admin]);
    assert_eq!(h.prompter.device_codes().len(), 2);
    let roles = calls(&h, "GetRoleCredentials");
    assert_eq!(roles.len(), 2);
    assert_eq!(roles[1].bearer_token.as_deref(), Some("fake-sso-access-2"));
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
    let text = h.credentials_text().unwrap();
    assert!(text.contains("aws_access_key_id = ASIASSO0002"), "{text}");
    assert_eq!(status(&h, admin), SessionStatus::Active);
}

/// Adds the chained session `C` on profile `ci` with the parent `parent`.
fn chained_on(h: &Harness, parent: SessionId) -> SessionId {
    h.leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "C".into(),
            parent_session_id: parent,
            role_arn: "arn:aws:iam::123456789012:role/deploy".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "ci".into(),
            region: "eu-west-1".into(),
        })
        .unwrap()
}

#[tokio::test]
async fn an_sso_session_can_be_a_parent() {
    let (h, _clock, _id, admin) = synced().await;
    let c = chained_on(&h, admin);

    h.leapp.start(c).await.unwrap();

    let log = h.fake.requests();
    let actions: Vec<&str> = log
        .iter()
        .map(|r| r.action.as_str())
        .filter(|a| *a == "GetRoleCredentials" || *a == "AssumeRole")
        .collect();
    assert_eq!(actions, ["GetRoleCredentials", "AssumeRole"]);
    let role = &calls(&h, "GetRoleCredentials")[0];
    assert_eq!(param(role, "account_id"), Some("111111111111"));
    assert_eq!(param(role, "role_name"), Some("Admin"));
    let assume = &calls(&h, "AssumeRole")[0];
    assert_eq!(assume.access_key_id.as_deref(), Some("ASIASSO0001"));
    assert_eq!(assume.session_token.as_deref(), Some("fake-sso-token-1"));
    assert_eq!(
        param(assume, "RoleArn"),
        Some("arn:aws:iam::123456789012:role/deploy")
    );
    let text = h.credentials_text().unwrap();
    assert!(text.starts_with("[ci]\n"), "{text}");
    assert!(
        text.contains("aws_session_token = fake-chained-token-1"),
        "{text}"
    );
    assert!(!text.contains("[default]"), "{text}");
    assert_eq!(status(&h, c), SessionStatus::Active);
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
}

#[tokio::test]
async fn a_chained_start_logs_in_again_after_a_401_of_its_sso_parent() {
    let (h, _clock, id, admin) = synced().await;
    let c = chained_on(&h, admin);
    h.fake.revoke_sso_tokens();

    h.leapp.start(c).await.unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(h.fake.count("GetRoleCredentials"), 2);
    let assume = &calls(&h, "AssumeRole")[0];
    assert_eq!(assume.access_key_id.as_deref(), Some("ASIASSO0001"));
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
    assert_eq!(status(&h, c), SessionStatus::Active);
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
}

/// Two starts get a 401 for the same token. The 401 that comes after the other start logged in
/// again must not delete the new token: one login again in all.
///
/// Real time: the second `GetRoleCredentials` answer waits 500 ms, so that it comes after the
/// login again of the first start (that login makes only local calls and does not wait). The
/// correct code passes in each order of the two answers. A shorter wait can only hide a
/// mutation of the "same token" check; it cannot make the correct code fail.
#[tokio::test]
async fn a_late_401_keeps_the_token_of_a_new_login() {
    let (h, _clock, id, admin) = synced().await;
    let dev = sso_session(&h, "222222222222", "Admin");
    h.leapp.change_profile(dev, "dev").await.unwrap();
    h.fake.revoke_sso_tokens();
    h.fake.delay_next("GetRoleCredentials", Duration::ZERO);
    h.fake
        .delay_next("GetRoleCredentials", Duration::from_millis(500));

    let (a, b) = tokio::join!(h.leapp.start(admin), h.leapp.start(dev));

    a.unwrap();
    b.unwrap();
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(h.fake.count("GetRoleCredentials"), 4);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
    assert_eq!(status(&h, admin), SessionStatus::Active);
    assert_eq!(status(&h, dev), SessionStatus::Active);
}

#[tokio::test]
async fn sso_sessions_cannot_be_edited() {
    let (h, _clock, _id, admin) = synced().await;
    let other = sso_session(&h, "222222222222", "Admin");
    let before = h.workspace_text();

    let user = h
        .leapp
        .update_iam_user(
            admin,
            IamUserUpdate {
                name: "edited".into(),
                profile_name: "default".into(),
                region: "us-east-1".into(),
                mfa_device: None,
                access_key_id: Some("AKIDNEW".into()),
                secret_access_key: Some("SECRETNEW".into()),
            },
        )
        .await;
    let chained = h
        .leapp
        .update_iam_role_chained(
            admin,
            IamRoleChainedUpdate {
                name: "edited".into(),
                parent_session_id: other,
                role_arn: "arn:aws:iam::123456789012:role/deploy".into(),
                role_session_name: None,
                external_id: None,
                profile_name: "default".into(),
                region: "us-east-1".into(),
            },
        )
        .await;

    assert!(
        matches!(user, Err(Error::WrongSessionType(s)) if s == admin),
        "{user:?}"
    );
    assert!(
        matches!(chained, Err(Error::WrongSessionType(s)) if s == admin),
        "{chained:?}"
    );
    assert_eq!(h.workspace_text(), before);

    h.leapp.change_region(admin, "eu-west-1").await.unwrap();
    h.leapp.change_profile(admin, "work").await.unwrap();

    let ws = h.leapp.workspace();
    let session = ws.session(admin).unwrap();
    assert_eq!(session.region, "eu-west-1");
    assert_eq!(ws.profile_name(session.profile_id), Some("work"));
    assert_eq!(session.name, "prod");
}
