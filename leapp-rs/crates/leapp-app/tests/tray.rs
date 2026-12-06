//! The menu bar tray: close hides, the tray shows, quit cleans up (F8 Task 1).

mod common;

use common::{AppHarness, iam_user};
use leapp_app::tray::{TrayAction, TrayItem};
use leapp_core::{SessionId, SessionStatus};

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

#[test]
fn menu_has_open_settings_quit() {
    let (h, _) = with_active_session();

    let menu = h.recorders.tray.last_menu().expect("the UI set a menu");

    let ids: Vec<&str> = menu
        .items
        .iter()
        .map(|item| match item {
            TrayItem::Action { id, .. } | TrayItem::Submenu { id, .. } => id.as_str(),
            TrayItem::Separator => "separator",
        })
        .collect();
    assert_eq!(ids, ["tray-open", "tray-settings", "tray-quit"]);
}
