//! F5 (spec F5, design 4.1, F45-D21): the session region of an integration and "Set region for
//! all sessions". All calls go to `fake-aws`.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Harness, ManualClock, no_progress};
use fake_aws::FakeAccount;
use jiff::SignedDuration;
use leapp_core::{
    Error, Field, IntegrationId, IntegrationUpdate, NewIntegration, SessionId, SessionKind,
    SessionStatus, Settings,
};

/// Account `111111111111` with the roles `Admin` and `ReadOnly`, account `222222222222` with the
/// roles in `dev_roles`.
fn accounts(dev_roles: &[&str]) -> Vec<FakeAccount> {
    vec![
        FakeAccount::new(
            "111111111111",
            "prod",
            "prod@example.com",
            &["Admin", "ReadOnly"],
        ),
        FakeAccount::new("222222222222", "dev", "dev@example.com", dev_roles),
    ]
}

/// The SSO Role session of `integration`, `account` and `role`.
fn sso_session(h: &Harness, integration: IntegrationId, account: &str, role: &str) -> SessionId {
    h.leapp
        .workspace()
        .sessions
        .iter()
        .find(|s| {
            matches!(&s.kind, SessionKind::SsoRole { integration_id, account_id, role_name, .. }
                if *integration_id == integration && account_id == account && role_name == role)
        })
        .unwrap_or_else(|| panic!("no session for {account}/{role}"))
        .id
}

fn region(h: &Harness, id: SessionId) -> String {
    h.leapp.workspace().session(id).unwrap().region.clone()
}

fn status(h: &Harness, id: SessionId) -> SessionStatus {
    h.leapp.workspace().session(id).unwrap().status
}

fn session_region(h: &Harness, id: IntegrationId) -> Option<String> {
    h.leapp
        .workspace()
        .integration(id)
        .unwrap()
        .session_region
        .clone()
}

/// The `session_region` of the integration `id` in `workspace.json`.
fn saved_session_region(h: &Harness, id: IntegrationId) -> serde_json::Value {
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    file["integrations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id.to_string())
        .unwrap()["session_region"]
        .clone()
}

fn sessions_json(h: &Harness) -> String {
    serde_json::to_string(&h.leapp.workspace().sessions).unwrap()
}

struct Synced {
    h: Harness,
    clock: Arc<ManualClock>,
    org: IntegrationId,
    s1: SessionId,
    s2: SessionId,
    s3: SessionId,
}

/// Logs in to `my-org` and syncs 3 sessions: S1 `prod/Admin`, S2 `prod/ReadOnly`,
/// S3 `dev/Admin`.
async fn synced() -> Synced {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(accounts(&["Admin"]));
    let org = h.my_org();
    h.leapp.sync_integration(org, &no_progress).await.unwrap();
    assert_eq!(h.leapp.workspace().sessions.len(), 3);
    let s1 = sso_session(&h, org, "111111111111", "Admin");
    let s2 = sso_session(&h, org, "111111111111", "ReadOnly");
    let s3 = sso_session(&h, org, "222222222222", "Admin");
    Synced {
        h,
        clock,
        org,
        s1,
        s2,
        s3,
    }
}

fn update(h: &Harness, id: IntegrationId, session_region: Option<&str>) -> leapp_core::Result<()> {
    h.leapp.update_integration(
        id,
        IntegrationUpdate {
            alias: "my-org".into(),
            portal_url: "https://my-org.awsapps.com/start".into(),
            portal_region: "eu-west-1".into(),
            session_region: session_region.map(str::to_string),
        },
    )
}

/// Spec F5 test 1, then F45-D21: a second call with the same region does nothing.
#[tokio::test]
async fn set_region_for_all_changes_every_session() {
    let Synced {
        h, org, s1, s2, s3, ..
    } = synced().await;
    h.leapp.change_region(s1, "us-west-2").await.unwrap();
    h.leapp.start(s2).await.unwrap();
    let roles = h.fake.count("GetRoleCredentials");

    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();

    for s in [s1, s2, s3] {
        assert_eq!(region(&h, s), "eu-central-1");
    }
    assert_eq!(status(&h, s2), SessionStatus::Active);
    let text = h.credentials_text().unwrap();
    assert!(text.starts_with("[default]\n"), "{text}");
    assert!(text.contains("region = eu-central-1\n"), "{text}");
    assert_eq!(session_region(&h, org).as_deref(), Some("eu-central-1"));
    assert_eq!(saved_session_region(&h, org), "eu-central-1");
    assert_eq!(h.fake.count("GetRoleCredentials"), roles + 1);

    // F45-D21: all have the region already. No stop, no start, no save.
    let file = h.workspace_text();
    let credentials = h.credentials_text();
    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();

    assert_eq!(h.fake.count("GetRoleCredentials"), roles + 1);
    assert_eq!(status(&h, s2), SessionStatus::Active);
    assert_eq!(h.workspace_text(), file);
    assert_eq!(h.credentials_text(), credentials);
}

/// F45-D21: the sessions have the region, but `session_region` does not: the call saves it.
#[tokio::test]
async fn set_region_for_all_saves_the_session_region_when_the_sessions_have_it() {
    let Synced {
        h, org, s1, s2, s3, ..
    } = synced().await;
    for s in [s1, s2, s3] {
        h.leapp.change_region(s, "eu-central-1").await.unwrap();
    }

    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();

    assert_eq!(session_region(&h, org).as_deref(), Some("eu-central-1"));
    assert_eq!(saved_session_region(&h, org), "eu-central-1");
}

/// Spec F5 test 2.
#[tokio::test]
async fn a_later_change_of_one_session_changes_only_it() {
    let Synced {
        h, org, s1, s2, s3, ..
    } = synced().await;
    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();

    h.leapp.change_region(s3, "eu-west-1").await.unwrap();

    assert_eq!(region(&h, s3), "eu-west-1");
    assert_eq!(region(&h, s1), "eu-central-1");
    assert_eq!(region(&h, s2), "eu-central-1");
    assert_eq!(session_region(&h, org).as_deref(), Some("eu-central-1"));
}

/// Spec F5 test 3.
#[tokio::test]
async fn a_sync_after_set_region_uses_it() {
    let Synced {
        h, org, s1, s2, s3, ..
    } = synced().await;
    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();
    h.leapp.change_region(s3, "eu-west-1").await.unwrap();
    h.fake.set_sso_accounts(accounts(&["Admin", "Deploy"]));

    h.leapp.sync_integration(org, &no_progress).await.unwrap();

    let deploy = sso_session(&h, org, "222222222222", "Deploy");
    assert_eq!(region(&h, deploy), "eu-central-1");
    assert_eq!(region(&h, s1), "eu-central-1");
    assert_eq!(region(&h, s2), "eu-central-1");
    assert_eq!(region(&h, s3), "eu-west-1");
}

/// Spec F5 test 4.
#[tokio::test]
async fn without_session_region_new_sessions_get_the_default_region() {
    let Synced { h, org, .. } = synced().await;
    h.leapp
        .update_settings(Settings {
            default_region: "ap-south-1".into(),
            ..Settings::default()
        })
        .unwrap();
    h.fake.set_sso_accounts(accounts(&["Admin", "Deploy"]));

    h.leapp.sync_integration(org, &no_progress).await.unwrap();

    let deploy = sso_session(&h, org, "222222222222", "Deploy");
    assert_eq!(region(&h, deploy), "ap-south-1");
    assert_eq!(session_region(&h, org), None);
}

/// Spec F5 test 5 (design anti-goal): only the sessions of the given integration change.
#[tokio::test]
async fn another_integration_does_not_change() {
    let Synced { h, org, .. } = synced().await;
    let other = h
        .leapp
        .create_integration(NewIntegration {
            alias: "other-org".into(),
            portal_url: "https://other-org.awsapps.com/start".into(),
            portal_region: "us-east-1".into(),
            session_region: None,
        })
        .unwrap();
    h.leapp.sync_integration(other, &no_progress).await.unwrap();
    let others = h.leapp.workspace().sessions_of(other);
    assert_eq!(others.len(), 3);
    for &s in &others {
        assert_eq!(region(&h, s), "us-east-1");
    }

    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();

    for &s in &others {
        assert_eq!(region(&h, s), "us-east-1");
    }
    for s in h.leapp.workspace().sessions_of(org) {
        assert_eq!(region(&h, s), "eu-central-1");
    }
    assert_eq!(session_region(&h, other), None);
    assert!(saved_session_region(&h, other).is_null());
}

/// Design 4.1: the field of the integration form changes only the region of new sessions. A new
/// value, a changed value and a clear do not change a session.
#[tokio::test]
async fn the_integration_field_never_changes_sessions() {
    let Synced { h, org, s2, .. } = synced().await;
    h.leapp.start(s2).await.unwrap();
    let sessions = sessions_json(&h);
    let credentials = h.credentials_text();
    let roles = h.fake.count("GetRoleCredentials");

    update(&h, org, Some("eu-west-2")).unwrap();
    assert_eq!(sessions_json(&h), sessions);
    assert_eq!(session_region(&h, org).as_deref(), Some("eu-west-2"));
    assert_eq!(saved_session_region(&h, org), "eu-west-2");

    update(&h, org, Some("eu-west-3")).unwrap();
    assert_eq!(sessions_json(&h), sessions);
    assert_eq!(session_region(&h, org).as_deref(), Some("eu-west-3"));
    assert_eq!(saved_session_region(&h, org), "eu-west-3");

    update(&h, org, None).unwrap();
    assert_eq!(sessions_json(&h), sessions);
    assert_eq!(session_region(&h, org), None);
    assert!(saved_session_region(&h, org).is_null());

    assert_eq!(h.credentials_text(), credentials);
    assert_eq!(h.fake.count("GetRoleCredentials"), roles);
}

/// The create saves the field; empty after trim is not set.
#[tokio::test]
async fn the_create_saves_the_session_region() {
    let h = Harness::new().await;
    let create = |alias: &str, session_region: Option<&str>| {
        h.leapp
            .create_integration(NewIntegration {
                alias: alias.into(),
                portal_url: "https://my-org.awsapps.com/start".into(),
                portal_region: "eu-west-1".into(),
                session_region: session_region.map(str::to_string),
            })
            .unwrap()
    };

    let set = create("set", Some(" eu-west-2 "));
    let blank = create("blank", Some("  "));
    let none = create("none", None);

    assert_eq!(session_region(&h, set).as_deref(), Some("eu-west-2"));
    assert_eq!(saved_session_region(&h, set), "eu-west-2");
    assert_eq!(session_region(&h, blank), None);
    assert_eq!(session_region(&h, none), None);
    update(&h, set, Some(" ")).unwrap();
    assert_eq!(session_region(&h, set), None);
}

/// Review Focus 3: the token ended, and the restarts of all sessions share one login.
#[tokio::test]
async fn one_login_serves_all_restarts() {
    let Synced {
        h,
        clock,
        org,
        s1,
        s2,
        ..
    } = synced().await;
    // Two sessions on one profile cannot both be active.
    h.leapp.change_profile(s2, "other").await.unwrap();
    h.leapp.start(s1).await.unwrap();
    h.leapp.start(s2).await.unwrap();
    assert_eq!(status(&h, s1), SessionStatus::Active);
    let logins = h.fake.count("StartDeviceAuthorization");
    clock.advance(SignedDuration::from_secs(28801));

    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), logins + 1);
    assert_eq!(status(&h, s1), SessionStatus::Active);
    assert_eq!(status(&h, s2), SessionStatus::Active);
    assert_eq!(region(&h, s1), "eu-central-1");
    assert_eq!(region(&h, s2), "eu-central-1");
}

/// Real time: the `GetRoleCredentials` answer of the start of S1 waits 500 ms, and the test
/// calls `set_region_for_all` while S1 is `Pending` (it checks that state just before). A slow
/// machine can only make the test fail on the "did not begin" timeout, not pass falsely: the
/// call comes only after S1 is seen `Pending`, and the start cannot end before its answer.
#[tokio::test]
async fn a_busy_session_stops_set_region_for_all() {
    let Synced {
        h, org, s1, s2, s3, ..
    } = synced().await;
    let before = sessions_json(&h);
    h.fake
        .delay_next("GetRoleCredentials", Duration::from_millis(500));

    let start = h.leapp.start(s1);
    let set_while_pending = async {
        let t0 = Instant::now();
        while h.fake.count("GetRoleCredentials") == 0 {
            assert!(
                t0.elapsed() < Duration::from_secs(5),
                "the start did not begin"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(status(&h, s1), SessionStatus::Pending);
        let result = h.leapp.set_region_for_all(org, "eu-central-1").await;
        assert_eq!(status(&h, s1), SessionStatus::Pending);
        result
    };
    let (started, result) = tokio::join!(start, set_while_pending);
    started.unwrap();

    assert!(
        matches!(result, Err(Error::ProfilePending(_))),
        "{result:?}"
    );
    for s in [s1, s2, s3] {
        assert_eq!(region(&h, s), "us-east-1");
    }
    assert_eq!(session_region(&h, org), None);
    assert!(saved_session_region(&h, org).is_null());
    let mut after: serde_json::Value = serde_json::from_str(&sessions_json(&h)).unwrap();
    let before: serde_json::Value = serde_json::from_str(&before).unwrap();
    for (a, b) in after
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(before.as_array().unwrap())
    {
        // Only the start of S1 changed these.
        a["status"] = b["status"].clone();
        a["start_time"] = b["start_time"].clone();
        a["session_token_expiration"] = b["session_token_expiration"].clone();
    }
    assert_eq!(after, before);
}

#[tokio::test]
async fn session_region_is_checked() {
    let Synced { h, org, s1, .. } = synced().await;
    let file = h.workspace_text();
    let field_of = |result: leapp_core::Result<()>| match result {
        Err(Error::InvalidInput { field, .. }) => field,
        other => panic!("expected InvalidInput, got {other:?}"),
    };

    let created = h.leapp.create_integration(NewIntegration {
        alias: "other".into(),
        portal_url: "https://other.awsapps.com/start".into(),
        portal_region: "eu-west-1".into(),
        session_region: Some("xx-nowhere-1".into()),
    });
    assert_eq!(field_of(created.map(|_| ())), Field::SessionRegion);
    assert_eq!(
        field_of(update(&h, org, Some("xx-nowhere-1"))),
        Field::SessionRegion
    );
    assert_eq!(
        field_of(h.leapp.set_region_for_all(org, "xx-nowhere-1").await),
        Field::Region
    );

    assert_eq!(h.workspace_text(), file);
    assert_eq!(region(&h, s1), "us-east-1");
}
