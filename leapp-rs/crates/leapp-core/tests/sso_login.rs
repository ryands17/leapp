//! F4 tracer: add an AWS SSO integration, log in with the device code, sync, and start one SSO
//! Role session. All calls go to `fake-aws`.

mod common;

use std::time::Duration;

use common::{Harness, no_progress, two_accounts};
use jiff::SignedDuration;
use leapp_core::{
    Clock, Error, Field, IntegrationId, NewIntegration, SessionId, SessionKind, SessionStatus,
    SyncReport,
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
