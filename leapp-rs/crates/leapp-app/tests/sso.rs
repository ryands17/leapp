//! AWS SSO in the app: add an integration, log in with the device code, see and start its
//! sessions (spec F4 app E2E).

mod common;

use std::time::Duration;

use common::AppHarness;
use fake_aws::FakeAccount;
use leapp_core::{IntegrationId, SessionId, SessionKind};

const PORTAL_URL: &str = "https://my-org.awsapps.com/start";

/// Two accounts with two roles each: 4 sessions after a sync.
fn two_accounts() -> Vec<FakeAccount> {
    vec![
        FakeAccount::new(
            "111111111111",
            "prod",
            "prod@example.com",
            &["Admin", "ReadOnly"],
        ),
        FakeAccount::new(
            "222222222222",
            "dev",
            "dev@example.com",
            &["Admin", "Deploy"],
        ),
    ]
}

/// Adds the integration `my-org` through the form (portal region `eu-west-1`) and returns its id.
fn add_my_org(h: &mut AppHarness) -> IntegrationId {
    h.open_integration_form();
    h.tap("fld-alias");
    h.type_text("my-org");
    h.tap("fld-portal-url");
    h.type_text(PORTAL_URL);
    h.tap("sel-portal-region-value-trigger");
    h.type_text("eu-west-1");
    h.frames(10);
    h.tap("sel-portal-region-option-eu-west-1");
    h.tap("btn-integration-submit");
    h.settle(|ui| ui.workspace().integrations.len() == 1);
    h.rt.state.workspace().integrations[0].id
}

/// The SSO Role session of `account` and `role`.
fn sso_session(h: &AppHarness, account: &str, role: &str) -> SessionId {
    h.rt.state
        .workspace()
        .sessions
        .iter()
        .find(|s| {
            matches!(&s.kind, SessionKind::SsoRole { account_id, role_name, .. }
                if account_id == account && role_name == role)
        })
        .unwrap_or_else(|| panic!("no session for {account} {role}"))
        .id
}

/// Adds `my-org`, logs in and syncs through the UI, and waits for its 4 rows. The token comes
/// after 1 s, so the device-code dialog shows first.
fn add_and_sync(h: &mut AppHarness) -> IntegrationId {
    h.fake.set_sso_accounts(two_accounts());
    h.fake.delay_next("CreateToken", Duration::from_secs(1));
    let id = add_my_org(h);
    assert_eq!(
        h.text_of(&format!("nav-integration-{id}")).as_deref(),
        Some("my-org")
    );
    h.tap_integration_menu_item(id, "Log in and sync");
    h.settle_with(|h| h.has("dlg-device-code"));
    assert_eq!(h.text_of("txt-user-code").as_deref(), Some("ABCD-EFGH"));
    assert_eq!(
        h.opener.urls().len(),
        1,
        "the login opens the browser one time"
    );
    h.settle_with(|h| h.row_keys().len() == 4);
    id
}

#[test]
fn add_an_integration_log_in_and_see_rows() {
    let mut h = AppHarness::new();
    add_and_sync(&mut h);

    let sid = sso_session(&h, "111111111111", "Admin");
    assert_eq!(
        h.text_of(&format!("cell-provider-{sid}")).as_deref(),
        Some("AWS Single Sign-On")
    );
    assert_eq!(
        h.text_of(&format!("cell-role-{sid}")).as_deref(),
        Some("Admin")
    );
    assert_eq!(
        h.text_of(&format!("cell-name-{sid}")).as_deref(),
        Some("prod")
    );
    assert!(!h.tree_contains("fake-sso-access"), "no token in the tree");
}

#[test]
fn the_device_dialog_closes_after_the_login() {
    let mut h = AppHarness::new();
    add_and_sync(&mut h);
    h.frames(2);

    assert!(!h.has("dlg-device-code"));
    assert_eq!(h.rt.state.pending_question_count(), 0);
}

#[test]
fn an_sso_row_starts() {
    let mut h = AppHarness::new();
    add_and_sync(&mut h);
    let sid = sso_session(&h, "111111111111", "Admin");

    h.tap(&format!("status-{sid}"));
    h.settle_with(|h| h.text_of(&format!("status-{sid}")).as_deref() == Some("active"));

    let credentials =
        std::fs::read_to_string(h.home.path().join(".aws/credentials")).unwrap_or_default();
    assert!(credentials.contains("ASIASSO0001"), "{credentials}");
}
