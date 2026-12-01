//! The sync button of the toolbar and the status bar (spec F4, F45-D14, F45-D15, design 4.2).

mod common;

use std::time::Duration;

use common::{AppHarness, sso_session, synced_integration, synced_my_org, two_accounts};
use fake_aws::FakeAccount;
use leapp_app::Msg;
use leapp_core::{IntegrationId, NewIntegration};

/// Creates the integration `alias` through core, with no login, and shows it in the sidebar.
fn offline_integration(h: &mut AppHarness, alias: &str) -> IntegrationId {
    let id = h
        .leapp
        .create_integration(NewIntegration {
            alias: alias.to_string(),
            portal_url: format!("https://{alias}.awsapps.com/start"),
            portal_region: "eu-west-1".into(),
            session_region: None,
        })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.has(&format!("nav-integration-{id}")));
    id
}

/// [`two_accounts`] with one more role, `Billing`, in the first account.
fn two_accounts_and_a_new_role() -> Vec<FakeAccount> {
    let mut accounts = two_accounts();
    accounts[0] = FakeAccount::new(
        "111111111111",
        "prod",
        "prod@example.com",
        &["Admin", "ReadOnly", "Billing"],
    );
    accounts
}

/// The number of frames for `secs` of harness time (60 frames each second).
fn frames_for(secs: f64) -> usize {
    (secs * 60.0).round() as usize
}

#[test]
fn the_toolbar_syncs_online_integrations() {
    let mut h = AppHarness::new();
    let a = synced_my_org(&mut h);
    let b = offline_integration(&mut h, "other-org");
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    h.fake.set_sso_accounts(two_accounts_and_a_new_role());
    assert!(!h.is_disabled("btn-sync-all"));

    h.tap("btn-sync-all");
    h.settle_with(|h| h.row_keys().len() == 5);

    let ui = &h.rt.state;
    assert_eq!(ui.workspace().sessions_of(a).len(), 5, "a 5th row of A");
    assert!(ui.workspace().sessions_of(b).is_empty(), "B is not synced");
    assert_eq!(
        h.fake.count("StartDeviceAuthorization"),
        1,
        "the toolbar starts no login"
    );
    assert!(!h.has("dlg-device-code"));
}

#[test]
fn sync_all_is_disabled_offline() {
    let mut h = AppHarness::new();
    offline_integration(&mut h, "my-org");

    assert!(h.is_disabled("btn-sync-all"));
    h.tap("btn-sync-all");
    h.frames(10);
    assert_eq!(h.fake.count("ListAccounts"), 0);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 0);
}

#[test]
fn the_status_bar_shows_progress_and_the_result() {
    let mut h = AppHarness::new();
    h.fake.set_sso_accounts(two_accounts());
    // The queue delays the roles of the 2nd account, not of the 1st.
    h.fake.delay_next("ListAccountRoles", Duration::ZERO);
    h.fake
        .delay_next("ListAccountRoles", Duration::from_millis(1500));
    let id = offline_integration(&mut h, "my-org");
    assert!(!h.has("status-bar"), "no status bar before a sync");

    h.tap_integration_menu_item(id, "Log in and sync");
    h.settle_with(|h| {
        h.text_of("status-bar").as_deref() == Some("Syncing my-org: 1 of 2 accounts")
    });
    h.settle_with(|h| h.text_of("status-bar").as_deref() == Some("Sync done: 4 added, 0 removed"));

    // The result stays for `SYNC_DONE_SECONDS` (5 s) of `poll` time, then goes.
    h.frames(frames_for(4.5));
    assert_eq!(
        h.text_of("status-bar").as_deref(),
        Some("Sync done: 4 added, 0 removed")
    );
    h.frames(frames_for(0.6));
    assert!(!h.has("status-bar"));
}

#[test]
fn a_sync_error_shows_in_the_toast() {
    let mut h = AppHarness::new();
    synced_my_org(&mut h);
    h.fake
        .fail_next("ListAccounts", 403, "ForbiddenException", "no");

    h.tap("btn-sync-all");
    h.settle_with(|h| h.has("toast-error"));

    let toast = h.text_of("toast-error").unwrap_or_default();
    assert!(toast.starts_with("Sync of my-org failed:"), "{toast}");
    assert!(!h.has("status-bar"), "the error ends the progress line");
}

/// One tap syncs two online integrations and both fail: the toast holds both errors, in
/// workspace order, joined with `; ` (the toast shows one message at a time).
#[test]
fn two_sync_errors_of_one_tap_share_the_toast() {
    let mut h = AppHarness::new();
    synced_integration(&mut h, "my-org");
    synced_integration(&mut h, "other-org");
    h.fake
        .fail_next("ListAccounts", 403, "ForbiddenException", "no");
    h.fake
        .fail_next("ListAccounts", 403, "ForbiddenException", "denied");

    h.tap("btn-sync-all");
    h.settle_with(|h| h.has("toast-error"));

    assert_eq!(
        h.text_of("toast-error").as_deref(),
        Some("Sync of my-org failed: no; Sync of other-org failed: denied")
    );
}

/// A second tap on a sync while a sync of the integration runs starts no second sync: the
/// toolbar button, then the `Sync` item of the integration menu. The `ListAccounts` call of the
/// first sync waits 1500 ms; a second sync would call `ListAccounts` at once.
#[test]
fn a_second_tap_during_a_sync_starts_no_second_sync() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h);
    let before = h.fake.count("ListAccounts");
    h.fake
        .delay_next("ListAccounts", Duration::from_millis(1500));

    h.tap("btn-sync-all");
    h.tap("btn-sync-all");
    h.tap_integration_menu_item(id, "Sync");
    h.settle_with(|h| h.text_of("status-bar").as_deref() == Some("Sync done: 0 added, 0 removed"));
    assert_eq!(h.fake.count("ListAccounts") - before, 1);

    // The sync ended: a tap syncs again.
    h.tap("btn-sync-all");
    h.settle_with(|h| h.fake.count("ListAccounts") - before == 2);
}

/// A session whose role is gone but that is busy stays; the result line says so (F45-D5).
/// Real time: the start of the session waits 2 s for `GetRoleCredentials`, so it is `Pending`
/// during the sync. If the start ended first, the sync would remove the session and the line
/// would say `1 removed`: the test then fails, it cannot pass by chance.
#[test]
fn a_busy_session_is_kept_back_in_the_result_line() {
    let mut h = AppHarness::new();
    synced_my_org(&mut h);
    let sid = sso_session(&h.rt.state, "111111111111", "ReadOnly");
    h.fake
        .delay_next("GetRoleCredentials", Duration::from_secs(2));
    h.tap(&format!("status-{sid}"));
    h.settle_with(|h| h.text_of(&format!("status-{sid}")).as_deref() == Some("pending"));
    let mut accounts = two_accounts();
    accounts[0] = FakeAccount::new("111111111111", "prod", "prod@example.com", &["Admin"]);
    h.fake.set_sso_accounts(accounts);

    h.tap("btn-sync-all");
    h.settle_with(|h| {
        h.text_of("status-bar").as_deref()
            == Some("Sync done: 0 added, 0 removed (1 in use; the next sync removes them)")
    });
    assert!(h.has(&format!("row-{sid}")), "the busy session stays");
}
