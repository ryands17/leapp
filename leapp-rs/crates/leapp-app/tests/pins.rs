//! Pins: the row menu item, the pin icon and the Pinned view of the sidebar (F6 task 2).

mod common;

use common::{AppHarness, iam_user};
use leapp_core::{Nav, SessionId};

/// `a` and `b`, created in this order.
fn two() -> (AppHarness, [SessionId; 2]) {
    let (mut h, ids) = AppHarness::with_setup(|leapp| {
        [
            leapp.create_iam_user(iam_user("a", "a")).unwrap(),
            leapp.create_iam_user(iam_user("b", "b")).unwrap(),
        ]
    });
    h.frames(2);
    (h, ids)
}

/// Pins the session `id` from its row menu.
fn pin(h: &mut AppHarness, id: SessionId) {
    h.tap(&format!("row-menu-{id}"));
    h.tap_menu_item(id, "Pin");
    h.settle(|ui| ui.workspace().is_pinned(id));
}

#[test]
fn pin_from_the_row_menu_shows_the_pin_and_the_pinned_view() {
    let (mut h, [a, b]) = two();
    assert!(!h.has(&format!("pin-{a}")));

    pin(&mut h, a);
    assert!(h.has(&format!("pin-{a}")));
    assert!(!h.has(&format!("pin-{b}")));
    assert!(h.leapp.workspace().is_pinned(a));

    h.tap("nav-pinned");
    assert_eq!(h.row_keys(), vec![format!("row-{a}")]);
    assert_eq!(h.text_of("nav-pinned").as_deref(), Some("Pinned"));
    let ui = &h.rt.state;
    assert_eq!(ui.filter().nav(ui.workspace()), Some(Nav::Pinned));
}

#[test]
fn unpin_from_the_row_menu() {
    let (mut h, [a, _]) = two();
    pin(&mut h, a);
    h.tap("nav-pinned");

    h.tap(&format!("row-menu-{a}"));
    h.tap_menu_item(a, "Unpin");
    h.settle(|ui| !ui.workspace().is_pinned(a));

    assert!(!h.has(&format!("pin-{a}")));
    assert!(h.row_keys().is_empty());
    assert!(h.has("filter-empty"));
}

#[test]
fn pins_survive_a_restart() {
    let (mut h, [a, b]) = two();
    pin(&mut h, a);

    let h = h.reopen();
    assert!(h.has(&format!("pin-{a}")));
    assert!(!h.has(&format!("pin-{b}")));
    assert!(h.rt.state.filter().is_empty());
    assert_eq!(h.row_keys().len(), 2, "the filter is All Sessions");
}
