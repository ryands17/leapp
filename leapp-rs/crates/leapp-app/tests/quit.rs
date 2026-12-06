//! What `on_quit` does first: it hides the window, then it cleans up.

mod common;

use std::sync::{Arc, Mutex};

use common::{AppHarness, iam_user};
use leapp_core::SessionStatus;

fn credentials(h: &AppHarness) -> String {
    std::fs::read_to_string(h.home.path().join(".aws/credentials")).unwrap_or_default()
}

#[test]
fn quit_hides_the_window_before_cleanup() {
    let (mut h, id) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "default")).unwrap());
    h.tap(&format!("status-{id}"));
    h.settle(|ui| ui.workspace().session(id).unwrap().status == SessionStatus::Active);
    assert!(credentials(&h).contains("[default]"));

    // At the moment of `hide`, the credentials file is read: the cleanup has not run yet.
    let seen_at_hide: Arc<Mutex<Vec<String>>> = Arc::default();
    let home = h.home.path().to_path_buf();
    let seen = seen_at_hide.clone();
    h.recorders.window.on_hide(move || {
        let text = std::fs::read_to_string(home.join(".aws/credentials")).unwrap_or_default();
        seen.lock().unwrap().push(text);
    });

    h.rt.update(leapp_app::on_quit);

    let seen = seen_at_hide.lock().unwrap();
    assert_eq!(seen.len(), 1, "on_quit hides the window one time");
    assert!(
        seen[0].contains("[default]"),
        "the window hides while the profile is still in the file"
    );
    assert!(
        !credentials(&h).contains("[default]"),
        "then the cleanup runs"
    );
    assert!(!h.recorders.window.visible());
}
