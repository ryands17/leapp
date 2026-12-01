//! F4 logout, edit and delete of an AWS SSO integration (spec F4, F45-D3, F45-D4, F45-D19). All
//! calls go to `fake-aws`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{FlakyStore, Gate, Harness, ManualClock, block_on, no_progress, two_accounts};
use leapp_core::{
    Error, Field, IntegrationId, IntegrationUpdate, NewIamRoleChained, NewIntegration, Session,
    SessionId, SessionKind, SessionStatus, SyncProgress,
};

const PORTAL: &str = "https://my-org.awsapps.com/start";

/// The requests of `action`, oldest first.
fn calls(h: &Harness, action: &str) -> Vec<fake_aws::Recorded> {
    h.fake
        .requests()
        .into_iter()
        .filter(|r| r.action == action)
        .collect()
}

/// The SSO Role session of `integration` for `account` and `role`.
fn sso_session(h: &Harness, integration: IntegrationId, account: &str, role: &str) -> SessionId {
    h.leapp
        .workspace()
        .sessions
        .iter()
        .find(|s| {
            matches!(&s.kind, SessionKind::SsoRole { account_id, role_name, integration_id, .. }
                if account_id == account && role_name == role && *integration_id == integration)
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

fn expiration_of(h: &Harness, id: IntegrationId) -> Option<jiff::Timestamp> {
    h.leapp
        .workspace()
        .integration(id)
        .unwrap()
        .access_token_expiration
}

/// The sessions of the integration `id`, in workspace order.
fn sessions_of(h: &Harness, id: IntegrationId) -> Vec<Session> {
    let ws = h.leapp.workspace();
    ws.sessions_of(id)
        .into_iter()
        .map(|s| ws.session(s).unwrap().clone())
        .collect()
}

fn update(alias: &str, portal_url: &str, portal_region: &str) -> IntegrationUpdate {
    IntegrationUpdate {
        alias: alias.into(),
        portal_url: portal_url.into(),
        portal_region: portal_region.into(),
        session_region: None,
    }
}

/// Logs in and syncs `two_accounts` for `my-org`.
async fn synced() -> (Harness, Arc<ManualClock>, IntegrationId) {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    (h, clock, id)
}

#[tokio::test]
async fn logout_calls_aws_deletes_the_token_and_stops_sessions() {
    let (h, _clock, id) = synced().await;
    let admin = sso_session(&h, id, "111111111111", "Admin");
    h.leapp.start(admin).await.unwrap();
    let dev = h.leapp.create_iam_user(h.iam_user("dev", "dev")).unwrap();
    h.leapp.start(dev).await.unwrap();
    let text = h.credentials_text().unwrap();
    assert!(text.contains("[default]"), "{text}");

    h.leapp.logout(id).await.unwrap();

    let logouts = calls(&h, "Logout");
    assert_eq!(logouts.len(), 1);
    assert_eq!(
        logouts[0].bearer_token.as_deref(),
        Some("fake-sso-access-1")
    );
    assert!(
        !h.secrets
            .snapshot()
            .keys()
            .any(|k| k.starts_with("sso-token-")),
        "{:?}",
        h.secrets.snapshot().keys().collect::<Vec<_>>()
    );
    assert_eq!(expiration_of(&h, id), None);
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    let saved = &file["integrations"][0]["access_token_expiration"];
    assert!(saved.is_null(), "{saved}");
    assert_eq!(status(&h, admin), SessionStatus::Inactive);
    let text = h.credentials_text().unwrap();
    assert!(!text.contains("[default]"), "{text}");
    assert!(text.contains("[dev]"), "{text}");
    assert_eq!(status(&h, dev), SessionStatus::Active);
}

/// Adds the chained session `name` on `profile` with the parent `parent`.
fn chained(h: &Harness, name: &str, parent: SessionId, profile: &str) -> SessionId {
    h.leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: name.into(),
            parent_session_id: parent,
            role_arn: "arn:aws:iam::123456789012:role/deploy".into(),
            role_session_name: None,
            external_id: None,
            profile_name: profile.into(),
            region: "eu-west-1".into(),
        })
        .unwrap()
}

/// Owner decision 2026-12-01: the logout also stops the chained sessions below the SSO
/// sessions of the integration, at each depth. A chain below an IAM User does not stop.
#[tokio::test]
async fn logout_stops_the_chained_sessions_below_its_sessions() {
    let (h, _clock, id) = synced().await;
    let admin = sso_session(&h, id, "111111111111", "Admin");
    let child = chained(&h, "child", admin, "child");
    let grandchild = chained(&h, "grandchild", child, "grandchild");
    let dev = h.leapp.create_iam_user(h.iam_user("dev", "dev")).unwrap();
    let dev_child = chained(&h, "dev-child", dev, "dev-child");
    for s in [admin, child, grandchild, dev, dev_child] {
        h.leapp.start(s).await.unwrap();
    }
    let text = h.credentials_text().unwrap();
    for section in [
        "[default]",
        "[child]",
        "[grandchild]",
        "[dev]",
        "[dev-child]",
    ] {
        assert!(text.contains(section), "{section} missing: {text}");
    }

    h.leapp.logout(id).await.unwrap();

    for s in [admin, child, grandchild] {
        assert_eq!(status(&h, s), SessionStatus::Inactive, "session {s}");
    }
    assert_eq!(status(&h, dev), SessionStatus::Active);
    assert_eq!(status(&h, dev_child), SessionStatus::Active);
    let text = h.credentials_text().unwrap();
    for section in ["[default]", "[child]", "[grandchild]"] {
        assert!(!text.contains(section), "{section} still there: {text}");
    }
    for section in ["[dev]", "[dev-child]"] {
        assert!(text.contains(section), "{section} missing: {text}");
    }
}

#[tokio::test]
async fn logout_while_offline_makes_no_call() {
    let (h, _clock) = Harness::with_manual_clock().await;
    let id = h.my_org();

    h.leapp.logout(id).await.unwrap();

    assert_eq!(h.fake.count("Logout"), 0);
    assert_eq!(expiration_of(&h, id), None);
}

#[tokio::test]
async fn logout_with_an_expired_token_makes_no_call() {
    let (h, clock, id) = synced().await;
    clock.advance(jiff::SignedDuration::from_secs(28801));

    h.leapp.logout(id).await.unwrap();

    assert_eq!(h.fake.count("Logout"), 0);
    assert_eq!(token_of(&h, id), None);
    assert_eq!(expiration_of(&h, id), None);
}

#[tokio::test]
async fn a_failed_logout_call_still_logs_out() {
    let (h, _clock, id) = synced().await;
    h.fake
        .fail_next("Logout", 500, "InternalServerException", "x");

    h.leapp.logout(id).await.unwrap();

    assert_eq!(h.fake.count("Logout"), 1);
    assert_eq!(token_of(&h, id), None);
    assert_eq!(expiration_of(&h, id), None);
}

/// Review Focus 4: a logout while the keychain write of a new token waits. The logout waits for
/// `token_lock`, so it sees the new token and deletes it.
///
/// Real time: the 300 ms sleep lets the logout come to `token_lock` before the gate opens. If it
/// comes later, the logout still runs after the write, so the sleep cannot make a false pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_logout_during_a_slow_token_write_leaves_no_token() {
    let store = Arc::new(FlakyStore::default());
    let (h, _clock) = Harness::with_store_and_manual_clock(store.clone()).await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    let gate = store.block_set("sso-token-");

    let leapp = &h.leapp;
    let logged_out = std::thread::scope(|scope| {
        let syncer = scope.spawn(|| block_on(leapp.sync_integration(id, &no_progress)));
        gate.wait_blocked();
        let logouter = scope.spawn(|| block_on(leapp.logout(id)));
        std::thread::sleep(Duration::from_millis(300));
        gate.open();
        // The sync result is not asserted: it can go on with the revoked token.
        let _ = syncer.join().unwrap();
        logouter.join().unwrap()
    });

    logged_out.unwrap();
    assert_eq!(token_of(&h, id), None);
    assert_eq!(expiration_of(&h, id), None);
    assert_eq!(h.fake.count("Logout"), 1);
}

#[tokio::test]
async fn delete_integration_removes_its_sessions_and_token() {
    let (h, _clock, a) = synced().await;
    let b = h
        .leapp
        .create_integration(NewIntegration {
            alias: "other-org".into(),
            portal_url: "https://other-org.awsapps.com/start".into(),
            portal_region: "us-east-1".into(),
            session_region: None,
        })
        .unwrap();
    h.leapp.sync_integration(b, &no_progress).await.unwrap();
    let a_sessions = h.leapp.workspace().sessions_of(a);
    assert_eq!(a_sessions.len(), 4);
    let admin = sso_session(&h, a, "111111111111", "Admin");
    let deploy = sso_session(&h, a, "222222222222", "Deploy");
    let c = h
        .leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "C".into(),
            parent_session_id: deploy,
            role_arn: "arn:aws:iam::123456789012:role/deploy".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "ci".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    h.leapp.start(admin).await.unwrap();
    let b_before = sessions_of(&h, b);
    assert_eq!(b_before.len(), 4);
    let b_integration = h.leapp.workspace().integration(b).unwrap().clone();

    h.leapp.delete_integration(a).await.unwrap();

    let ws = h.leapp.workspace();
    assert!(ws.integration(a).is_none());
    for s in &a_sessions {
        assert!(ws.session(*s).is_none(), "session {s} of A is still there");
    }
    assert!(ws.session(c).is_none());
    assert_eq!(token_of(&h, a), None);
    let text = h.credentials_text().unwrap_or_default();
    assert!(!text.contains("[default]"), "{text}");
    assert_eq!(ws.integration(b), Some(&b_integration));
    assert_eq!(sessions_of(&h, b), b_before);
    assert_eq!(token_of(&h, b).as_deref(), Some("fake-sso-access-2"));
    let logouts = calls(&h, "Logout");
    assert_eq!(logouts.len(), 1);
    assert_eq!(
        logouts[0].bearer_token.as_deref(),
        Some("fake-sso-access-1")
    );
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    assert_eq!(file["integrations"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn delete_of_an_offline_integration_works() {
    let (h, _clock, id) = synced().await;
    h.leapp.logout(id).await.unwrap();

    h.leapp.delete_integration(id).await.unwrap();

    let ws = h.leapp.workspace();
    assert!(ws.integration(id).is_none());
    assert!(ws.sessions.is_empty(), "{:?}", ws.sessions);
    assert_eq!(h.fake.count("Logout"), 1);
}

/// Real time: the `GetRoleCredentials` answer waits 2 s, so the start stays `Pending` during the
/// delete. If the answer came early, the session would be `Active`, the delete would work and
/// the test would fail: the wait cannot make a false pass.
#[tokio::test]
async fn delete_with_a_busy_session_keeps_the_integration() {
    let (h, _clock, id) = synced().await;
    let admin = sso_session(&h, id, "111111111111", "Admin");
    h.fake
        .delay_next("GetRoleCredentials", Duration::from_secs(2));

    let delete = async {
        while h.fake.count("GetRoleCredentials") == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(status(&h, admin), SessionStatus::Pending);
        h.leapp.delete_integration(id).await
    };
    let (_started, deleted) = tokio::join!(h.leapp.start(admin), delete);

    assert!(
        matches!(deleted, Err(Error::ProfilePending(_))),
        "{deleted:?}"
    );
    let ws = h.leapp.workspace();
    assert!(ws.integration(id).is_some());
    assert!(ws.session(admin).is_some());
}

/// A sync that adds sessions while the delete removes the sessions of the integration stops the
/// delete with `IntegrationChanged`: the integration and the new sessions stay (F45-D19).
///
/// No time race: two keychain gates hold the delete. `admin` is `Active` on `default`, so the
/// logout in the delete stops it and reads its backup: gate 1 holds that read. `readonly` (on the
/// profile `work`) starts while gate 1 holds, after the logout listed its active sessions, so the
/// delete itself stops it and reads its backup: gate 2 holds that read, after the delete listed
/// the sessions. The sync runs while gate 2 holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_during_the_delete_keeps_the_integration() {
    let store = Arc::new(FlakyStore::default());
    let (h, _clock) = Harness::with_store_and_manual_clock(store.clone()).await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let admin = sso_session(&h, id, "111111111111", "Admin");
    let readonly = sso_session(&h, id, "111111111111", "ReadOnly");
    h.leapp.change_profile(readonly, "work").await.unwrap();
    std::fs::create_dir_all(h.home.path().join(".aws")).unwrap();
    std::fs::write(
        h.credentials_path(),
        "[default]\naws_access_key_id = MYKEY\naws_secret_access_key = MYSECRET\n\n\
         [work]\naws_access_key_id = WORKKEY\naws_secret_access_key = WORKSECRET\n",
    )
    .unwrap();
    h.leapp.start(admin).await.unwrap();
    let mut accounts = two_accounts();
    accounts.push(fake_aws::FakeAccount::new(
        "333333333333",
        "test",
        "test@example.com",
        &["Admin"],
    ));
    let gate1 = store.block_next_get("aws-profile-backup-");

    let leapp = &h.leapp;
    let deleted = std::thread::scope(|scope| {
        let deleter = scope.spawn(|| block_on(leapp.delete_integration(id)));
        // If an assert below fails, the gates open, so the deleter ends and the test fails
        // (it does not hang).
        let _open1 = OpenOnDrop(gate1.clone());
        gate1.wait_blocked();
        // `block_on` cannot run on the test thread, which drives the test runtime.
        let started = scope.spawn(|| block_on(leapp.start(readonly)));
        started.join().unwrap().unwrap();
        let gate2 = store.block_next_get("aws-profile-backup-");
        let _open2 = OpenOnDrop(gate2.clone());
        gate1.open();
        gate2.wait_blocked();
        h.fake.set_sso_accounts(accounts);
        let synced = scope.spawn(|| block_on(leapp.sync_integration(id, &no_progress)));
        let report = synced.join().unwrap().unwrap();
        assert!(report.added >= 1, "{report:?}");
        gate2.open();
        deleter.join().unwrap()
    });

    assert!(
        matches!(deleted, Err(Error::IntegrationChanged)),
        "{deleted:?}"
    );
    let ws = h.leapp.workspace();
    assert!(ws.integration(id).is_some());
    let kept = sessions_of(&h, id);
    assert!(
        kept.iter().any(|s| matches!(&s.kind,
            SessionKind::SsoRole { account_id, .. } if account_id == "333333333333")),
        "the new session stays"
    );
}

/// Opens the gate when it is dropped, also during a panic.
struct OpenOnDrop(Gate);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[tokio::test]
async fn an_alias_edit_keeps_the_login() {
    let (h, _clock, id) = synced().await;
    let before = expiration_of(&h, id);
    assert!(before.is_some());

    // The URL is trimmed before the compare.
    h.leapp
        .update_integration(id, update("renamed", &format!("  {PORTAL} "), "eu-west-1"))
        .unwrap();

    let ws = h.leapp.workspace();
    let integration = ws.integration(id).unwrap();
    assert_eq!(integration.alias, "renamed");
    assert_eq!(integration.portal_url, PORTAL);
    assert_eq!(integration.access_token_expiration, before);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-1"));
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    assert_eq!(file["integrations"][0]["alias"], "renamed");
}

#[tokio::test]
async fn a_portal_edit_clears_the_login() {
    let (h, _clock, id) = synced().await;
    let new_url = "https://new-org.awsapps.com/start";

    h.leapp
        .update_integration(id, update("my-org", new_url, "eu-west-1"))
        .unwrap();

    assert_eq!(token_of(&h, id), None);
    assert_eq!(expiration_of(&h, id), None);
    assert_eq!(h.fake.count("Logout"), 0);
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    assert_eq!(file["integrations"][0]["portal_url"], new_url);
    assert!(file["integrations"][0]["access_token_expiration"].is_null());

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    let starts = calls(&h, "StartDeviceAuthorization");
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[1].params.get("startUrl").map(String::as_str),
        Some(new_url)
    );
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
}

/// The poll of the login is held (no `CreateToken` yet) while the edit runs; then the token
/// comes and must not be kept.
#[tokio::test]
async fn a_portal_edit_during_a_login_keeps_no_token() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.sleeper.hold();

    let edit = async {
        h.sleeper.wait_held().await;
        assert_eq!(h.prompter.device_codes().len(), 1);
        h.leapp
            .update_integration(id, update("my-org", PORTAL, "us-east-1"))
            .unwrap();
        h.sleeper.release();
    };
    let (result, ()) = tokio::join!(h.leapp.sync_integration(id, &no_progress), edit);

    assert!(
        matches!(result, Err(Error::IntegrationChanged)),
        "{result:?}"
    );
    assert_eq!(h.fake.count("CreateToken"), 1);
    assert_eq!(token_of(&h, id), None);
    assert_eq!(expiration_of(&h, id), None);
    assert!(h.leapp.workspace().sessions.is_empty());
}

/// T2-M5: a sync whose fetch ran with the login of the old portal saves no sessions. The edit
/// runs in the progress callback, after the first account.
#[tokio::test]
async fn a_portal_edit_during_a_sync_saves_no_sessions() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    let edit = |p: SyncProgress| {
        if p.done == 1 {
            h.leapp
                .update_integration(
                    id,
                    update("my-org", "https://new-org.awsapps.com/start", "eu-west-1"),
                )
                .unwrap();
        }
    };

    let result = h.leapp.sync_integration(id, &edit).await;

    assert!(
        matches!(result, Err(Error::IntegrationChanged)),
        "{result:?}"
    );
    assert_eq!(h.fake.count("ListAccountRoles"), 2);
    assert!(h.leapp.workspace().sessions.is_empty());
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    assert!(file["sessions"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn integration_edit_is_checked() {
    let (h, _clock, id) = synced().await;
    let before = h.workspace_text();

    let cases = [
        (update("  ", PORTAL, "eu-west-1"), Field::Alias),
        (
            update("my-org", "my-org.awsapps.com", "eu-west-1"),
            Field::PortalUrl,
        ),
        (update("my-org", "https://", "eu-west-1"), Field::PortalUrl),
        (update("my-org", PORTAL, "mars-1"), Field::PortalRegion),
    ];
    for (req, field) in cases {
        let err = h.leapp.update_integration(id, req).unwrap_err();
        assert!(
            matches!(err, Error::InvalidInput { field: f, .. } if f == field),
            "{err:?}"
        );
    }
    assert_eq!(h.workspace_text(), before);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-1"));

    let unknown = uuid::Uuid::new_v4();
    let err = h
        .leapp
        .update_integration(unknown, update("x", PORTAL, "eu-west-1"))
        .unwrap_err();
    assert!(
        matches!(err, Error::IntegrationNotFound(i) if i == unknown),
        "{err:?}"
    );
    assert_eq!(h.workspace_text(), before);
}
