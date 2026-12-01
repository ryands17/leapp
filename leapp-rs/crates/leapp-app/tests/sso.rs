//! AWS SSO in the app: add an integration, log in with the device code, see and start its
//! sessions (spec F4 app E2E).

mod common;

use std::future::Future;
use std::task::Poll;
use std::time::Duration;

use common::{AppHarness, sso_session, two_accounts};
use leapp_core::IntegrationId;

const PORTAL_URL: &str = "https://my-org.awsapps.com/start";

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

    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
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
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");

    h.tap(&format!("status-{sid}"));
    h.settle_with(|h| h.text_of(&format!("status-{sid}")).as_deref() == Some("active"));

    let credentials =
        std::fs::read_to_string(h.home.path().join(".aws/credentials")).unwrap_or_default();
    assert!(credentials.contains("ASIASSO0001"), "{credentials}");
}

/// Queues `n` `AuthorizationPendingException` answers of `CreateToken`: the login waits for the
/// user for `n` polls (about 10 ms each with the harness sleeper).
fn pending_polls(h: &AppHarness, n: usize) {
    for _ in 0..n {
        h.fake.fail_next(
            "CreateToken",
            400,
            "AuthorizationPendingException",
            "pending",
        );
    }
}

/// Adds `my-org`, taps `Log in and sync` and waits for the device-code dialog. The login keeps
/// on polling (300 pending answers).
fn open_device_dialog(h: &mut AppHarness) -> IntegrationId {
    h.fake.set_sso_accounts(two_accounts());
    pending_polls(h, 300);
    let id = add_my_org(h);
    h.tap_integration_menu_item(id, "Log in and sync");
    h.settle_with(|h| h.has("dlg-device-code"));
    id
}

#[test]
fn open_browser_again_opens_the_url_again() {
    let mut h = AppHarness::new();
    open_device_dialog(&mut h);
    let url = format!("{}/device?user_code=ABCD-EFGH", h.fake.url());

    h.wait_for_arming();
    h.tap("btn-device-open-browser");
    h.settle_with(|h| h.opener.urls().len() == 2);

    assert_eq!(h.opener.urls(), vec![url.clone(), url]);
    assert!(h.has("dlg-device-code"), "the dialog stays open");
}

#[test]
fn cancel_in_the_device_dialog_ends_the_login() {
    let mut h = AppHarness::new();
    let id = open_device_dialog(&mut h);
    // A second sync waits for the login in flight and gets its result (F45-D12): this reads
    // the error of the core login directly. Its first poll runs it up to its wait for the
    // login slot (all steps before that wait are synchronous, and the login of the dialog holds
    // the slot), so it is surely in the queue of the slot before the cancel.
    let leapp = h.leapp.clone();
    let (queued_tx, queued_rx) = std::sync::mpsc::channel();
    let waiter = h.spawn(async move {
        let mut sync = std::pin::pin!(leapp.sync_integration(id, &|_| {}));
        let first = std::future::poll_fn(|cx| Poll::Ready(sync.as_mut().poll(cx))).await;
        queued_tx.send(first.is_pending()).unwrap();
        match first {
            Poll::Ready(result) => result,
            Poll::Pending => sync.await,
        }
    });
    assert!(
        queued_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        "the waiting sync did not wait for the login slot"
    );

    h.wait_for_arming();
    h.tap("btn-device-cancel");
    h.settle_with(|h| h.has("toast-error"));

    let toast = h.text_of("toast-error").unwrap_or_default();
    assert!(toast.contains("AWS SSO login cancelled"), "{toast}");
    let waited = h.block_on(waiter).unwrap();
    assert!(
        matches!(waited, Err(leapp_core::Error::SsoLoginCancelled)),
        "{waited:?}"
    );
    assert_eq!(
        h.fake.count("StartDeviceAuthorization"),
        1,
        "the waiting sync opens no second login"
    );
    h.frames(2);
    assert!(!h.has("dlg-device-code"), "the dialog closes");
    assert_eq!(h.rt.state.pending_question_count(), 0);
    assert!(h.row_keys().is_empty());
    let keys: Vec<String> = h.secrets.snapshot().into_keys().collect();
    assert!(
        keys.iter().all(|k| !k.starts_with("sso-token-")),
        "no token: {keys:?}"
    );
    assert!(!h.rt.state.workspace().integrations[0].is_online(h.leapp.now()));
}

#[test]
fn the_dialog_title_names_the_integration() {
    let mut h = AppHarness::new();
    open_device_dialog(&mut h);

    assert!(h.has_text("Log in to my-org"));
}

/// Design 4.2: a refresh of an active SSO session whose token ended logs in again through the
/// same device-code question.
#[test]
fn a_refresh_tick_logs_in_through_the_dialog() {
    let mut h = AppHarness::new();
    add_and_sync(&mut h);
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
    h.tap(&format!("status-{sid}"));
    h.settle_with(|h| h.text_of(&format!("status-{sid}")).as_deref() == Some("active"));
    let opened = h.opener.urls().len();

    h.clock.advance(jiff::SignedDuration::from_secs(28_801));
    h.fake.delay_next("CreateToken", Duration::from_secs(1));
    let refresh = h.spawn_refresh_loop();
    h.settle_with(|h| h.has("dlg-device-code"));
    assert_eq!(
        h.opener.urls().len(),
        opened + 1,
        "the login opens the browser"
    );

    h.settle_with(|h| !h.has("dlg-device-code"));
    h.settle_with(|h| {
        std::fs::read_to_string(h.home.path().join(".aws/credentials"))
            .unwrap_or_default()
            .contains("ASIASSO0002")
    });
    refresh.abort();
    assert_eq!(
        h.text_of(&format!("status-{sid}")).as_deref(),
        Some("active"),
        "the row stays active"
    );
    assert_eq!(
        h.fake.count("StartDeviceAuthorization"),
        2,
        "the tick logged in one time"
    );
}
