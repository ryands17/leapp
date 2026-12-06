//! The menu bar tray: close hides, the tray shows, quit cleans up (F8 Task 1).

mod common;

use common::{AppHarness, iam_user, mfa_iam_user, synced_my_org};
use leapp_app::Msg;
use leapp_app::tray::{TrayAction, TrayItem};
use leapp_core::{NewIamRoleChained, SessionId, SessionStatus};

const PAST_THE_TOKEN: jiff::SignedDuration = jiff::SignedDuration::from_secs(36001);

fn status(h: &AppHarness, id: SessionId) -> SessionStatus {
    h.leapp.workspace().session(id).unwrap().status
}

fn credentials(h: &AppHarness) -> String {
    std::fs::read_to_string(h.home.path().join(".aws/credentials")).unwrap_or_default()
}

/// A harness with one IAM User `dev` on profile `default`, started from the table.
fn with_active_session() -> (AppHarness, SessionId) {
    let (mut h, id) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "default")).unwrap());
    h.tap(&format!("status-{id}"));
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Active);
    assert!(credentials(&h).contains("fake-token-1"));
    (h, id)
}

#[test]
fn close_hides_the_window_and_keeps_sessions() {
    let (mut h, id) = with_active_session();
    assert!(h.recorders.window.visible());

    h.rt.update(leapp_app::on_close);

    assert!(!h.recorders.window.visible());
    assert_eq!(status(&h, id), SessionStatus::Active);
    assert!(credentials(&h).contains("fake-token-1"));
}

#[test]
fn tray_open_shows_the_window() {
    let (mut h, _) = with_active_session();
    h.rt.update(leapp_app::on_close);

    h.tap_tray(TrayAction::Open);

    assert!(h.recorders.window.visible());
}

#[test]
fn tray_settings_shows_the_window_with_settings() {
    let (mut h, _) = with_active_session();
    h.rt.update(leapp_app::on_close);
    assert!(!h.has("dlg-settings"));

    h.tap_tray(TrayAction::Settings);

    assert!(h.recorders.window.visible());
    assert!(h.has("dlg-settings"));
}

#[test]
fn refresh_runs_while_hidden() {
    let (mut h, id) = with_active_session();
    let before = h.leapp.workspace().session(id).unwrap().start_time;
    h.rt.update(leapp_app::on_close);
    assert!(!h.recorders.window.visible());

    h.clock.advance(PAST_THE_TOKEN);
    let _refresh = h.spawn_refresh_loop();
    h.settle_with(|h| credentials(h).contains("fake-token-2"));

    let after = h.leapp.workspace().session(id).unwrap().start_time;
    assert_ne!(before, after, "the session refreshed while hidden");
    assert_eq!(status(&h, id), SessionStatus::Active);
}

#[test]
fn tray_quit_cleans_up() {
    let (mut h, id) = with_active_session();

    h.tap_tray(TrayAction::Quit);

    assert!(!credentials(&h).contains("fake-token-1"));
    assert_eq!(status(&h, id), SessionStatus::Inactive);
}

fn item_id(item: &TrayItem) -> &str {
    match item {
        TrayItem::Action { id, .. } | TrayItem::Submenu { id, .. } => id.as_str(),
        TrayItem::Separator => "separator",
    }
}

fn ids(items: &[TrayItem]) -> Vec<&str> {
    items.iter().map(item_id).collect()
}

fn menu(h: &AppHarness) -> leapp_app::tray::TrayMenu {
    h.recorders.tray.last_menu().expect("the UI set a menu")
}

fn label_of(h: &AppHarness, id: SessionId) -> String {
    let want = format!("tray-session-{id}");
    menu(h)
        .items
        .iter()
        .find_map(|item| match item {
            TrayItem::Action { id, label, .. } if *id == want => Some(label.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no top-level item {want}"))
}

fn start_from_table(h: &mut AppHarness, id: SessionId) {
    h.tap(&format!("status-{id}"));
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Active);
}

#[test]
fn menu_groups_active_pinned_and_all_sessions() {
    let (mut h, (b_act, a_act, pinned, user)) = AppHarness::with_setup(|l| {
        (
            l.create_iam_user(iam_user("b-act", "p1")).unwrap(),
            l.create_iam_user(iam_user("a-act", "p2")).unwrap(),
            l.create_iam_user(iam_user("Pinned", "p3")).unwrap(),
            l.create_iam_user(iam_user("plain", "p4")).unwrap(),
        )
    });
    h.leapp.set_pinned(pinned, true).unwrap();
    let integration = synced_my_org(&mut h);
    let ws = h.leapp.workspace();
    let sso = ws.sessions_of(integration);
    // Three SSO sessions stay; a chained session hangs below the first.
    h.block_on(h.leapp.delete_session(sso[3])).unwrap();
    let chained = h
        .leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "chained".into(),
            parent_session_id: sso[0],
            role_arn: "arn:aws:iam::123456789012:role/Chained".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "p5".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    start_from_table(&mut h, b_act);
    start_from_table(&mut h, a_act);
    h.bridge.send(Msg::Refreshed);
    h.frames(2);

    let m = menu(&h);

    assert!(m.active);
    assert_eq!(
        ids(&m.items),
        [
            &format!("tray-session-{a_act}"),
            &format!("tray-session-{b_act}"),
            "separator",
            &format!("tray-session-{pinned}"),
            "separator",
            "tray-all",
            "separator",
            "tray-open",
            "tray-settings",
            "tray-quit",
        ]
    );
    let TrayItem::Submenu { label, items, .. } = &m.items[5] else {
        panic!("tray-all is a submenu");
    };
    assert_eq!(label, "All Sessions");
    let TrayItem::Submenu {
        id,
        label,
        items: below,
    } = &items[0]
    else {
        panic!("the integration comes first");
    };
    assert_eq!(id, &format!("tray-integration-{integration}"));
    assert_eq!(label, "my-org");
    let mut got: Vec<String> = ids(below).iter().map(|s| s.to_string()).collect();
    got.sort();
    let mut want: Vec<String> = sso[..3]
        .iter()
        .chain([&chained])
        .map(|id| format!("tray-session-{id}"))
        .collect();
    want.sort();
    assert_eq!(got, want, "3 SSO sessions and the chained one");
    assert!(
        items
            .iter()
            .any(|i| item_id(i) == format!("tray-session-{user}")),
        "the IAM User is below All Sessions"
    );
    assert!(
        items
            .iter()
            .all(|i| item_id(i) != format!("tray-session-{chained}")),
        "the chained session shows only in its integration"
    );
    assert_eq!(label_of(&h, a_act), "● a-act (p2)");
}

#[test]
fn menu_without_active_or_pinned_has_no_empty_groups() {
    let (h, _) = AppHarness::with_setup(|l| {
        l.create_iam_user(iam_user("one", "default")).unwrap();
        l.create_iam_user(iam_user("two", "default")).unwrap();
    });

    let m = menu(&h);

    assert!(!m.active);
    assert_eq!(
        ids(&m.items),
        [
            "tray-all",
            "separator",
            "tray-open",
            "tray-settings",
            "tray-quit"
        ]
    );
}

#[test]
fn tray_click_starts_and_stops_a_session() {
    let (mut h, id) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "default")).unwrap());

    h.tap_tray(TrayAction::Session(id));
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Active);
    assert!(credentials(&h).contains("fake-token-1"));

    h.tap_tray(TrayAction::Session(id));
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Inactive);
    assert!(!credentials(&h).contains("fake-token-1"));
}

#[test]
fn tray_click_switches_on_the_same_profile() {
    let (mut h, (first, second)) = AppHarness::with_setup(|l| {
        (
            l.create_iam_user(iam_user("first", "default")).unwrap(),
            l.create_iam_user(iam_user("second", "default")).unwrap(),
        )
    });
    start_from_table(&mut h, first);

    h.tap_tray(TrayAction::Session(second));
    h.settle(|ui| ui.workspace().session(second).unwrap().status == SessionStatus::Active);

    assert_eq!(status(&h, second), SessionStatus::Active);
    assert_eq!(status(&h, first), SessionStatus::Inactive);
}

#[test]
fn tray_start_that_needs_mfa_shows_the_window() {
    let (mut h, id) =
        AppHarness::with_setup(|l| l.create_iam_user(mfa_iam_user("dev", "default")).unwrap());
    h.rt.update(leapp_app::on_close);
    assert!(!h.recorders.window.visible());

    h.tap_tray(TrayAction::Session(id));
    h.settle(|ui| ui.pending_mfa().is_some());

    assert!(h.recorders.window.visible());
    assert!(h.has("dlg-mfa"));
    h.wait_for_arming();
    h.tap("btn-mfa-cancel");
    h.settle(|ui| ui.pending_question_count() == 0);
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Inactive);
}

#[test]
fn tray_click_on_a_gone_or_pending_session_does_nothing() {
    let (mut h, (gone, pending)) = AppHarness::with_setup(|l| {
        (
            l.create_iam_user(iam_user("gone", "p1")).unwrap(),
            l.create_iam_user(mfa_iam_user("pending", "p2")).unwrap(),
        )
    });
    h.block_on(h.leapp.delete_session(gone)).unwrap();

    h.tap_tray(TrayAction::Session(gone));

    assert!(!h.has("toast-error"));
    let m = menu(&h);
    let TrayItem::Submenu { items, .. } = &m.items[0] else {
        panic!("tray-all first");
    };
    assert_eq!(items.len(), 1, "the menu has only the other session");

    // A start that waits for an MFA code is Pending: its item is disabled, its click is ignored.
    h.tap_tray(TrayAction::Session(pending));
    h.settle(|ui| ui.pending_mfa().is_some());
    h.settle(|ui| ui.workspace().session(pending).unwrap().status == SessionStatus::Pending);
    let m = menu(&h);
    let TrayItem::Submenu { items, .. } = &m.items[0] else {
        panic!("tray-all first");
    };
    assert!(matches!(&items[0], TrayItem::Action { enabled: false, .. }));
    h.tap_tray(TrayAction::Session(pending));
    assert_eq!(h.rt.state.pending_question_count(), 1, "no second start");
}

#[test]
fn a_refresh_keeps_a_starting_session_disabled_in_the_menu() {
    let (mut h, id) = AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "p1")).unwrap());
    // No worker runs, so core still says Inactive: only the UI knows the start is under way.
    let gate = h.hold_workers();
    h.tap_tray(TrayAction::Session(id));

    h.bridge.send(Msg::Refreshed);
    h.frames(2);

    let item = menu(&h)
        .items
        .iter()
        .find_map(|i| match i {
            TrayItem::Submenu { items, .. } => items.first().cloned(),
            _ => None,
        })
        .expect("tray-all has the session");
    assert!(
        matches!(item, TrayItem::Action { enabled: false, .. }),
        "a refresh keeps the starting item disabled"
    );
    gate.open();
}

#[test]
fn menu_updates_after_a_refresh_failure() {
    let (mut h, id) = with_active_session();
    assert!(
        h.recorders
            .tray
            .last_menu()
            .is_some_and(|m| m.active && label_of(&h, id).starts_with('●'))
    );
    h.clock.advance(PAST_THE_TOKEN);
    h.fake.fail_next(
        "GetSessionToken",
        403,
        "ExpiredToken",
        "The security token expired",
    );

    let _refresh = h.spawn_refresh_loop();
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Inactive);

    let m = menu(&h);
    assert!(!m.active);
    let TrayItem::Submenu { items, .. } = &m.items[0] else {
        panic!("tray-all first");
    };
    assert!(matches!(&items[0], TrayItem::Action { label, .. } if label == "○ dev (default)"));
}
