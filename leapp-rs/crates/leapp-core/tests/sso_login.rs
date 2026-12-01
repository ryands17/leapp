//! F4 tracer: add an AWS SSO integration, log in with the device code, sync, and start one SSO
//! Role session. All calls go to `fake-aws`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{DeviceAnswer, FlakyStore, Harness, block_on, no_progress, two_accounts};
use jiff::SignedDuration;
use leapp_core::{
    Clock, Error, Field, IntegrationId, NewIntegration, SecretStore, SessionId, SessionKind,
    SessionStatus, SyncReport,
};

const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const PROD_ADMIN_ON_DEFAULT: &str = "[default]\naws_access_key_id = ASIASSO0001\naws_secret_access_key = fake-sso-secret-1\naws_session_token = fake-sso-token-1\nregion = us-east-1\n";
/// Parts of the secrets that `fake-aws` gives in the SSO flow.
const SECRET_PARTS: [&str; 5] = [
    "fake-sso-access-",
    "fake-client-secret-",
    "fake-device-",
    "fake-sso-secret-",
    "fake-sso-token-",
];
/// The operations that send the SSO access token.
const PORTAL_OPS: [&str; 4] = [
    "ListAccounts",
    "ListAccountRoles",
    "GetRoleCredentials",
    "Logout",
];

fn param<'a>(r: &'a fake_aws::Recorded, key: &str) -> Option<&'a str> {
    r.params.get(key).map(String::as_str)
}

/// The SSO Role session of `account_id` and `role_name`.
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

async fn synced() -> (Harness, IntegrationId) {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    (h, id)
}

#[tokio::test]
async fn add_log_in_sync_and_start_one_sso_session() {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let now = clock.now();

    assert_eq!(
        report,
        SyncReport {
            added: 4,
            removed: 0,
            kept_back: 0
        }
    );
    let log = h.fake.requests();
    let actions: Vec<&str> = log.iter().map(|r| r.action.as_str()).collect();
    assert_eq!(
        actions,
        [
            "RegisterClient",
            "StartDeviceAuthorization",
            "CreateToken",
            "ListAccounts",
            "ListAccountRoles",
            "ListAccountRoles",
        ]
    );
    assert_eq!(param(&log[0], "clientName"), Some("leapp-rs"));
    assert_eq!(param(&log[0], "clientType"), Some("public"));
    assert_eq!(
        param(&log[1], "startUrl"),
        Some("https://my-org.awsapps.com/start")
    );
    assert_eq!(param(&log[1], "clientId"), Some("fake-client-1"));
    assert_eq!(param(&log[2], "grantType"), Some(GRANT));
    assert_eq!(param(&log[2], "deviceCode"), Some("fake-device-1"));
    assert_eq!(param(&log[3], "max_result"), Some("30"));
    assert_eq!(log[3].bearer_token.as_deref(), Some("fake-sso-access-1"));
    for roles in &log[4..6] {
        assert_eq!(param(roles, "max_result"), Some("30"));
        assert_eq!(roles.bearer_token.as_deref(), Some("fake-sso-access-1"));
    }
    assert_eq!(param(&log[4], "account_id"), Some("111111111111"));
    assert_eq!(param(&log[5], "account_id"), Some("222222222222"));

    assert_eq!(
        h.opener.urls(),
        [format!("{}/device?user_code=ABCD-EFGH", h.fake.url())]
    );
    let codes = h.prompter.device_codes();
    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].user_code, "ABCD-EFGH");
    assert_eq!(codes[0].integration_alias, "my-org");

    let snap = h.secrets.snapshot();
    assert_eq!(
        snap.get(&format!("sso-token-{id}")).map(String::as_str),
        Some("fake-sso-access-1")
    );
    let ws = h.leapp.workspace();
    assert_eq!(
        ws.integration(id).unwrap().access_token_expiration,
        Some(now.checked_add(SignedDuration::from_secs(28800)).unwrap())
    );

    let names: Vec<&str> = ws.sessions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["prod", "prod", "dev", "dev"]);
    let admin = ws
        .session(sso_session(&h, "111111111111", "Admin"))
        .unwrap();
    assert_eq!(
        admin.kind,
        SessionKind::SsoRole {
            role_arn: "arn:aws:iam::111111111111/Admin".into(),
            account_id: "111111111111".into(),
            role_name: "Admin".into(),
            integration_id: id,
            email: "prod@example.com".into(),
        }
    );
    assert_eq!(admin.region, "us-east-1");
    assert_eq!(ws.profile_name(admin.profile_id), Some("default"));
    assert_eq!(admin.status, SessionStatus::Inactive);

    h.leapp.start(admin.id).await.unwrap();

    let call = h
        .fake
        .requests()
        .into_iter()
        .find(|r| r.action == "GetRoleCredentials")
        .expect("a GetRoleCredentials call");
    assert_eq!(param(&call, "account_id"), Some("111111111111"));
    assert_eq!(param(&call, "role_name"), Some("Admin"));
    assert_eq!(call.bearer_token.as_deref(), Some("fake-sso-access-1"));
    assert_eq!(h.credentials_text().as_deref(), Some(PROD_ADMIN_ON_DEFAULT));
    let ws = h.leapp.workspace();
    assert_eq!(ws.session(admin.id).unwrap().status, SessionStatus::Active);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
}

#[tokio::test]
async fn the_login_polls_until_the_token_comes() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    for _ in 0..2 {
        h.fake.fail_next(
            "CreateToken",
            400,
            "AuthorizationPendingException",
            "pending",
        );
    }
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("CreateToken"), 3);
    assert_eq!(h.sleeper.slept(), [Duration::from_secs(5); 3]);
    assert_eq!(
        h.secrets
            .snapshot()
            .get(&format!("sso-token-{id}"))
            .map(String::as_str),
        Some("fake-sso-access-1")
    );
    assert_eq!(h.leapp.workspace().sessions.len(), 4);
}

#[tokio::test]
async fn the_dialog_closes_when_the_token_arrives() {
    let (h, _id) = synced().await;

    assert_eq!(h.prompter.device_codes().len(), 1);
    assert_eq!(h.prompter.device_closed(), 1);
}

#[tokio::test]
async fn an_sso_session_round_trips_in_the_workspace_file() {
    let (h, id) = synced().await;
    let before = h.leapp.workspace();

    let h = h.reopen();

    assert_eq!(h.leapp.workspace(), before);
    let json: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    let sessions = json["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 4);
    assert!(
        sessions.iter().all(|s| s["kind"]["type"] == "sso_role"),
        "{json}"
    );
    assert_eq!(json["integrations"][0]["alias"], "my-org");
    assert_eq!(json["integrations"][0]["id"], id.to_string());
    let admin = sso_session(&h, "111111111111", "Admin");
    assert_eq!(
        h.leapp.workspace().session(admin).unwrap().account(),
        Some("111111111111".to_string())
    );
}

#[tokio::test]
async fn no_sso_secret_leaves_the_keychain() {
    let (h, id) = synced().await;
    let admin = sso_session(&h, "111111111111", "Admin");
    h.leapp.start(admin).await.unwrap();

    let text = h.workspace_text();
    let debug = format!("{:?}", h.leapp.workspace());
    for part in SECRET_PARTS {
        assert!(!text.contains(part), "{part} in workspace.json");
        assert!(!debug.contains(part), "{part} in Debug output");
    }
    let snap = h.secrets.snapshot();
    assert!(
        snap.values()
            .all(|v| v != "fake-client-secret-1" && !v.contains("fake-device-")),
        "{:?}",
        snap.keys()
    );
    let holders: Vec<&String> = snap
        .iter()
        .filter(|(_, v)| v.contains("fake-sso-access-"))
        .map(|(k, _)| k)
        .collect();
    assert_eq!(holders, [&format!("sso-token-{id}")]);
    for r in h.fake.requests() {
        assert_eq!(
            r.bearer_token.is_some(),
            PORTAL_OPS.contains(&r.action.as_str()),
            "{}",
            r.action
        );
    }

    h.fake
        .fail_next("GetRoleCredentials", 403, "ForbiddenException", "no access");
    let read_only = sso_session(&h, "111111111111", "ReadOnly");
    let err = h.leapp.start(read_only).await.unwrap_err().to_string();
    assert!(err.contains("no access"), "{err}");
    assert!(!err.contains("fake-sso-access-"), "{err}");
}

#[tokio::test]
async fn integration_input_is_checked() {
    let h = Harness::new().await;
    h.my_org();
    let before = h.workspace_text();
    let valid = || NewIntegration {
        alias: "other".into(),
        portal_url: "https://other.awsapps.com/start".into(),
        portal_region: "eu-west-1".into(),
        session_region: None,
    };

    let cases: [(NewIntegration, Field); 3] = [
        (
            NewIntegration {
                alias: "  ".into(),
                ..valid()
            },
            Field::Alias,
        ),
        (
            NewIntegration {
                portal_url: "my-org.awsapps.com/start".into(),
                ..valid()
            },
            Field::PortalUrl,
        ),
        (
            NewIntegration {
                portal_region: "xx-nowhere-1".into(),
                ..valid()
            },
            Field::PortalRegion,
        ),
    ];
    for (req, expected) in cases {
        let result = h.leapp.create_integration(req);
        match result {
            Err(Error::InvalidInput { field, message }) => {
                assert_eq!(field, expected, "{message}");
                if field == Field::PortalUrl {
                    assert_eq!(message, "must start with https://");
                }
            }
            other => panic!("expected an error of {expected}, got {other:?}"),
        }
        assert_eq!(h.workspace_text(), before);
    }
    assert_eq!(h.leapp.workspace().integrations.len(), 1);
}

fn pending(h: &Harness, n: usize) {
    for _ in 0..n {
        h.fake.fail_next(
            "CreateToken",
            400,
            "AuthorizationPendingException",
            "pending",
        );
    }
}

fn token_of(h: &Harness, id: IntegrationId) -> Option<String> {
    h.secrets
        .snapshot()
        .get(&format!("sso-token-{id}"))
        .cloned()
}

/// Nothing of a login that failed is kept: no token, no expiration, no session, no portal call.
fn assert_no_login(h: &Harness, id: IntegrationId) {
    assert_eq!(token_of(h, id), None);
    let ws = h.leapp.workspace();
    assert_eq!(ws.integration(id).unwrap().access_token_expiration, None);
    assert_eq!(ws.sessions.len(), 0);
    assert_eq!(h.fake.count("ListAccounts"), 0);
}

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

#[tokio::test]
async fn slow_down_adds_five_seconds() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake
        .fail_next("CreateToken", 400, "SlowDownException", "slow down");
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.sleeper.slept(), [secs(5), secs(10)]);
    assert_eq!(h.fake.count("CreateToken"), 2);
}

/// P2: the 5 s of a slow down stay for the rest of the login.
#[tokio::test]
async fn slow_down_lasts_for_the_rest_of_the_login() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake
        .fail_next("CreateToken", 400, "SlowDownException", "slow down");
    pending(&h, 1);
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.sleeper.slept(), [secs(5), secs(10), secs(10)]);
}

#[tokio::test]
async fn the_interval_of_aws_is_used() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake.set_device_interval(2);
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.sleeper.slept(), [secs(2)]);
}

/// P3: an interval of 0 does not make a busy loop.
#[tokio::test]
async fn an_interval_of_zero_waits_five_seconds() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake.set_device_interval(0);
    pending(&h, 1);
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.sleeper.slept(), [secs(5), secs(5)]);
}

#[tokio::test]
async fn cancel_ends_the_login() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.prompter.device_answers(vec![DeviceAnswer::Cancel]);
    let id = h.my_org();

    let result = h.leapp.sync_integration(id, &no_progress).await;

    assert!(
        matches!(result, Err(Error::SsoLoginCancelled)),
        "{result:?}"
    );
    assert_eq!(result.unwrap_err().to_string(), "AWS SSO login cancelled");
    assert_no_login(&h, id);
}

/// P6: a cancel ends the login also while a `CreateToken` call waits for its answer.
#[tokio::test]
async fn a_cancel_during_a_token_call_ends_the_login() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.prompter.device_answers(vec![DeviceAnswer::CancelLater]);
    h.fake.delay_next("CreateToken", secs(30));
    let id = h.my_org();

    let cancel = async {
        while h.fake.count("CreateToken") == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        h.prompter.cancel();
    };
    let (result, ()) = tokio::time::timeout(secs(5), async {
        tokio::join!(h.leapp.sync_integration(id, &no_progress), cancel)
    })
    .await
    .expect("the cancel did not end the login");

    assert!(
        matches!(result, Err(Error::SsoLoginCancelled)),
        "{result:?}"
    );
    assert_no_login(&h, id);
    assert_eq!(h.prompter.device_closed(), 1);
}

#[tokio::test]
async fn the_login_times_out() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake.set_device_expires_in(12);
    pending(&h, 10);
    let id = h.my_org();

    let result = h.leapp.sync_integration(id, &no_progress).await;

    assert!(matches!(result, Err(Error::SsoLoginTimeout)), "{result:?}");
    assert_eq!(
        result.unwrap_err().to_string(),
        "AWS SSO login timed out. Log in again."
    );
    // Waits end at 5 s and 10 s; the 3rd wait ends at 15 s, after the 12 s of the code.
    assert_eq!(h.fake.count("CreateToken"), 2);
    assert_eq!(h.prompter.device_closed(), 1);
    assert_no_login(&h, id);
}

#[tokio::test]
async fn another_token_error_fails_the_login() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake
        .fail_next("CreateToken", 400, "AccessDeniedException", "denied");
    let id = h.my_org();

    let result = h.leapp.sync_integration(id, &no_progress).await;

    assert!(matches!(result, Err(Error::SsoLoginTimeout)), "{result:?}");
    assert_eq!(h.fake.count("CreateToken"), 1);
    assert_no_login(&h, id);
}

#[tokio::test]
async fn a_register_error_shows_the_aws_message() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake.fail_next(
        "RegisterClient",
        400,
        "InvalidRequestException",
        "bad client",
    );
    let id = h.my_org();

    let result = h.leapp.sync_integration(id, &no_progress).await;

    match result {
        Err(Error::Aws(m)) => assert!(m.contains("bad client"), "{m}"),
        other => panic!("expected an AWS error, got {other:?}"),
    }
    assert!(h.opener.urls().is_empty());
    assert!(h.prompter.device_codes().is_empty());
    assert_no_login(&h, id);
}

#[tokio::test]
async fn a_valid_token_is_reused() {
    let (h, id) = synced().await;

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(h.fake.count("ListAccounts"), 2);
}

#[tokio::test]
async fn a_token_near_its_end_logs_in_again() {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    clock.advance(SignedDuration::from_secs(28800 - 30));
    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    let lists: Vec<_> = h
        .fake
        .requests()
        .into_iter()
        .filter(|r| r.action == "ListAccounts")
        .collect();
    assert_eq!(lists.len(), 2);
    assert_eq!(lists[1].bearer_token.as_deref(), Some("fake-sso-access-2"));
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
}

#[tokio::test]
async fn a_missing_keychain_token_logs_in_again() {
    let (h, id) = synced().await;
    h.secrets.delete(&format!("sso-token-{id}")).unwrap();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
}

/// Review Focus 5: the user clicks "Sync" two times.
#[tokio::test]
async fn two_syncs_at_once_share_one_login_and_make_no_duplicates() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake.delay_next("CreateToken", Duration::from_millis(300));
    let id = h.my_org();

    let (a, b) = tokio::join!(
        h.leapp.sync_integration(id, &no_progress),
        h.leapp.sync_integration(id, &no_progress)
    );

    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(h.prompter.device_codes().len(), 1);
    assert_eq!(h.leapp.workspace().sessions.len(), 4);
    assert_eq!(a.added + b.added, 4);
}

/// F45-D12: a sync that waited for the login of another gets its cancel; it does not open a
/// second login.
#[tokio::test]
async fn a_waiting_sync_gets_the_cancel_of_the_first() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.prompter.device_answers(vec![DeviceAnswer::Cancel]);
    h.fake
        .delay_next("RegisterClient", Duration::from_millis(100));
    let id = h.my_org();

    // A second login would wait for ever: its device question has no answer.
    let (a, b) = tokio::time::timeout(secs(5), async {
        tokio::join!(
            h.leapp.sync_integration(id, &no_progress),
            h.leapp.sync_integration(id, &no_progress)
        )
    })
    .await
    .expect("the second sync logged in again");

    assert!(matches!(a, Err(Error::SsoLoginCancelled)), "{a:?}");
    assert!(matches!(b, Err(Error::SsoLoginCancelled)), "{b:?}");
    assert_eq!(h.fake.count("RegisterClient"), 1);
    assert_no_login(&h, id);
}

/// F45-D12: a keychain failure at the end of a login is also shared with a sync that waited for
/// it. The waiting sync does not open a second login.
#[tokio::test]
async fn a_waiting_sync_gets_the_keychain_failure_of_the_first() {
    let store = Arc::new(FlakyStore::default());
    let (h, _clock) = Harness::with_store_and_manual_clock(store.clone()).await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake
        .delay_next("RegisterClient", Duration::from_millis(100));
    let id = h.my_org();
    // The next keychain write is the `sso-token-` write of the login.
    store.fail_set_after(0);

    let (a, b) = tokio::join!(
        h.leapp.sync_integration(id, &no_progress),
        h.leapp.sync_integration(id, &no_progress)
    );

    assert!(matches!(a, Err(Error::Secret(_))), "{a:?}");
    assert!(matches!(b, Err(Error::Secret(_))), "{b:?}");
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert!(
        store
            .inner
            .snapshot()
            .keys()
            .all(|k| !k.starts_with("sso-token-"))
    );
}

/// After a failed login, the next request logs in again: the failure is only for the requests
/// that waited for that login.
#[tokio::test]
async fn a_login_after_a_failed_login_asks_again() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.prompter.device_answers(vec![DeviceAnswer::Cancel]);
    let id = h.my_org();
    let first = h.leapp.sync_integration(id, &no_progress).await;
    assert!(matches!(first, Err(Error::SsoLoginCancelled)), "{first:?}");

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(h.leapp.workspace().sessions.len(), 4);
}

/// P7: the poll waits; `shutdown` runs; then the poll goes on and must stop.
#[tokio::test]
async fn a_login_stops_at_shutdown() {
    let h = Harness::new().await;
    h.fake.set_sso_accounts(two_accounts());
    pending(&h, 50);
    h.sleeper.hold();
    let id = h.my_org();

    let stop = async {
        h.sleeper.wait_held().await;
        assert_eq!(h.prompter.device_codes().len(), 1);
        h.leapp.shutdown().await.unwrap();
        h.sleeper.release();
    };
    let (result, ()) = tokio::join!(h.leapp.sync_integration(id, &no_progress), stop);

    assert!(matches!(result, Err(Error::Closing)), "{result:?}");
    assert_eq!(h.fake.count("CreateToken"), 0);
    assert_eq!(h.prompter.device_closed(), 1);
    assert_no_login(&h, id);
}

/// `CreateToken` is in flight when `shutdown` runs, and then gives the token. The login keeps
/// nothing: no keychain write and no workspace write after `shutdown`.
#[tokio::test]
async fn a_token_that_arrives_after_shutdown_is_not_kept() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    // The fake records the call before this wait, so the test sees it in flight. The wait is
    // much longer than the time between that and `shutdown`.
    h.fake.delay_next("CreateToken", secs(2));
    let id = h.my_org();

    let stop = async {
        while h.fake.count("CreateToken") == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        h.leapp.shutdown().await.unwrap();
    };
    let (result, ()) = tokio::join!(h.leapp.sync_integration(id, &no_progress), stop);

    assert!(matches!(result, Err(Error::Closing)), "{result:?}");
    assert_eq!(h.fake.count("CreateToken"), 1);
    assert_no_login(&h, id);
}

/// A keychain write of an SSO token can wait for a macOS prompt. During that wait, the core
/// state stays free: the UI reads the workspace, and the token is still kept after the write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_sso_token_write_does_not_hold_the_workspace() {
    let store = Arc::new(FlakyStore::default());
    let (h, _clock) = Harness::with_store_and_manual_clock(store.clone()).await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    let gate = store.block_set("sso-token-");

    let leapp = &h.leapp;
    let (synced, read_while_blocked) = std::thread::scope(|scope| {
        let syncer = scope.spawn(|| block_on(leapp.sync_integration(id, &no_progress)));
        gate.wait_blocked();
        let (tx, rx) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = tx.send(leapp.workspace());
        });
        let read = rx.recv_timeout(secs(2));
        // Open the gate in all cases, so that the sync ends and the test does not hang.
        gate.open();
        (syncer.join().unwrap(), read.is_ok())
    });

    assert!(
        read_while_blocked,
        "the workspace read waited for the keychain write"
    );
    synced.unwrap();
    let ws = h.leapp.workspace();
    assert!(
        ws.integration(id)
            .unwrap()
            .access_token_expiration
            .is_some()
    );
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-1"));
}

/// T2-M1: a login whose workspace save fails keeps no token in the keychain.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_save_of_the_login_keeps_no_token() {
    let probe = tempfile::TempDir::new().unwrap();
    common::set_mode(probe.path(), 0o500);
    let ignored = std::fs::write(probe.path().join("probe"), "x").is_ok();
    common::set_mode(probe.path(), 0o700);
    if ignored {
        eprintln!("skipped: this process ignores folder modes");
        return;
    }
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    let ws_dir = h.home.path().join(".leapp-rs");

    common::set_mode(&ws_dir, 0o500);
    let result = h.leapp.sync_integration(id, &no_progress).await;
    common::set_mode(&ws_dir, 0o700);

    assert!(matches!(result, Err(Error::Io(_))), "{result:?}");
    assert_eq!(h.fake.count("CreateToken"), 1);
    assert!(
        h.secrets
            .snapshot()
            .keys()
            .all(|k| !k.starts_with("sso-token-")),
        "a token stayed in the keychain"
    );
    assert_no_login(&h, id);
}

/// T2-M4: the rules of the portal URL.
#[tokio::test]
async fn the_portal_url_rules() {
    let h = Harness::new().await;
    let create = |url: &str| {
        h.leapp.create_integration(NewIntegration {
            alias: "org".into(),
            portal_url: url.into(),
            portal_region: "eu-west-1".into(),
            session_region: None,
        })
    };
    let rejected = |url: &str| {
        let result = create(url);
        assert!(
            matches!(
                result,
                Err(Error::InvalidInput {
                    field: Field::PortalUrl,
                    ..
                })
            ),
            "{url:?}: {result:?}"
        );
    };

    let http = create("http://localhost:8080/start").unwrap();
    rejected("https://");
    rejected("https:///start");
    rejected("https://my org.awsapps.com/start");
    let trimmed = create("  https://my-org.awsapps.com/start \t").unwrap();

    let ws = h.leapp.workspace();
    assert_eq!(ws.integrations.len(), 2);
    assert_eq!(
        ws.integration(http).unwrap().portal_url,
        "http://localhost:8080/start"
    );
    assert_eq!(
        ws.integration(trimmed).unwrap().portal_url,
        "https://my-org.awsapps.com/start"
    );
}
