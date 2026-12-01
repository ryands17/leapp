//! Row selection and the keyboard of the table (F6 task 6).

mod common;

use common::{AppHarness, iam_user};
use leapp_app::Msg;
use leapp_core::{SessionId, SessionStatus};
use rune::{Key, Mods};

/// Sessions `a`, `b` and `c`, in name order.
fn three() -> (AppHarness, [SessionId; 3]) {
    let (mut h, ids) = AppHarness::with_setup(|leapp| {
        [
            leapp.create_iam_user(iam_user("a", "pa")).unwrap(),
            leapp.create_iam_user(iam_user("b", "pb")).unwrap(),
            leapp.create_iam_user(iam_user("c", "pc")).unwrap(),
        ]
    });
    h.frames(2);
    (h, ids)
}

fn select(h: &mut AppHarness, id: SessionId) {
    h.tap(&format!("row-{id}"));
    assert_eq!(h.rt.state.selected(), Some(id));
}

fn status(h: &AppHarness, id: SessionId) -> SessionStatus {
    h.rt.state.workspace().session(id).unwrap().status
}

fn starts(h: &AppHarness) -> usize {
    h.fake.count("GetSessionToken")
}

#[test]
fn a_click_selects_a_row() {
    let (mut h, [_, b, _]) = three();
    assert_eq!(h.rt.state.selected(), None);
    h.tap(&format!("row-{b}"));
    assert_eq!(h.rt.state.selected(), Some(b));
    h.frames(10);
    assert_eq!(starts(&h), 0);
    assert_eq!(status(&h, b), SessionStatus::Inactive);
}

#[test]
fn arrows_move_the_selection_and_stop_at_the_ends() {
    let (mut h, [a, b, c]) = three();
    h.tap("table");
    h.press(Key::Down);
    assert_eq!(h.rt.state.selected(), Some(a));
    h.press(Key::Down);
    h.press(Key::Down);
    assert_eq!(h.rt.state.selected(), Some(c));
    h.press(Key::Down);
    assert_eq!(h.rt.state.selected(), Some(c), "stops at the bottom");
    h.press(Key::Up);
    assert_eq!(h.rt.state.selected(), Some(b));
    h.press(Key::Up);
    h.press(Key::Up);
    assert_eq!(h.rt.state.selected(), Some(a), "stops at the top");
}

#[test]
fn up_with_no_selection_selects_the_last_row() {
    let (mut h, [_, _, c]) = three();
    h.tap("table");
    h.press(Key::Up);
    assert_eq!(h.rt.state.selected(), Some(c));
}

#[test]
fn the_selected_row_looks_selected() {
    let (mut h, [a, b, _]) = three();
    select(&mut h, a);
    let before = h.rt.accessibility_json().to_string();
    select(&mut h, b);
    assert_ne!(before, h.rt.accessibility_json().to_string());
}

#[test]
fn enter_starts_and_stops_the_selected_session() {
    let (mut h, [a, _, _]) = three();
    select(&mut h, a);
    h.press(Key::Enter);
    h.settle(|ui| ui.workspace().session(a).unwrap().status == SessionStatus::Active);
    h.press(Key::Enter);
    h.settle(|ui| ui.workspace().session(a).unwrap().status == SessionStatus::Inactive);
    assert_eq!(starts(&h), 1);
}

#[test]
fn a_hidden_selection_clears() {
    let (mut h, [_, b, _]) = three();
    select(&mut h, b);
    h.tap("fld-search");
    h.type_text("a");
    h.frames(2);
    assert_eq!(h.rt.state.selected(), None);
    // Back on the table, Enter has nothing to start.
    h.tap("table");
    h.press(Key::Enter);
    h.frames(10);
    assert_eq!(starts(&h), 0);
    assert_eq!(status(&h, b), SessionStatus::Inactive);
}

#[test]
fn a_deleted_selection_clears() {
    let (mut h, [_, b, _]) = three();
    select(&mut h, b);
    let leapp = h.leapp.clone();
    h.block_on(leapp.delete_session(b)).unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle(|ui| ui.workspace().session(b).is_none());
    assert_eq!(h.rt.state.selected(), None);
    h.press(Key::Enter);
    h.frames(10);
    assert_eq!(starts(&h), 0);
}

#[test]
fn keys_in_the_search_box_do_not_reach_the_table() {
    let (mut h, [a, _, _]) = three();
    select(&mut h, a);
    h.tap("fld-search");
    h.press(Key::Enter);
    h.press(Key::Down);
    h.frames(10);
    assert_eq!(starts(&h), 0);
    assert_eq!(h.rt.state.selected(), Some(a));
}

#[test]
fn keys_in_a_dialog_field_do_not_reach_the_table() {
    let (mut h, [a, _, _]) = three();
    select(&mut h, a);
    h.open_iam_user_form();
    h.tap("fld-name");
    h.press(Key::Down);
    h.press(Key::Enter);
    h.frames(10);
    assert_eq!(starts(&h), 0);
    assert_eq!(status(&h, a), SessionStatus::Inactive);
    assert_eq!(h.rt.state.selected(), Some(a));
}

#[test]
fn cmd_f_focuses_the_search_box() {
    let (mut h, [_, b, _]) = three();
    h.tap(&format!("row-{b}"));
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    h.press_with(Key::Text("f".into()), cmd);
    h.type_text("b");
    assert_eq!(h.rt.state.filter().search, "b");
    assert_eq!(h.row_keys(), vec![format!("row-{b}")]);
}

#[test]
fn the_selection_follows_the_session_when_the_sort_changes() {
    let (mut h, [a, _, c]) = three();
    select(&mut h, c);
    let leapp = h.leapp.clone();
    h.block_on(leapp.start(c)).unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle(|ui| ui.workspace().session(c).unwrap().status == SessionStatus::Active);
    h.frames(60);
    assert!(h.rect(&format!("row-{c}"))[1] < h.rect(&format!("row-{a}"))[1]);
    assert_eq!(h.rt.state.selected(), Some(c));
}

#[test]
fn double_click_still_starts_and_the_menu_still_opens() {
    let (mut h, [a, b, _]) = three();
    let (x, y) = h.rt.find(&format!("row-{a}")).unwrap();
    h.rt.pointer_down(x, y);
    h.rt.pointer_up(x, y);
    h.rt.pointer_down(x, y);
    h.rt.pointer_up(x, y);
    h.settle(|ui| ui.workspace().session(a).unwrap().status == SessionStatus::Active);
    h.secondary_tap(&format!("row-{b}"));
    assert!(h.has(&format!("menu-{b}-menu")));
}

/// Presses Tab until the element `key` has the focus.
fn tab_to(h: &mut AppHarness, key: &str) {
    for _ in 0..40 {
        if h.focused().as_deref() == Some(key) {
            return;
        }
        h.press(Key::Tab);
    }
    panic!("Tab never reached {key:?}");
}

#[test]
fn cmd_f_works_with_nothing_focused() {
    let (mut h, [_, b, _]) = three();
    assert_eq!(h.focused(), None);
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    h.press_with(Key::Text("f".into()), cmd);
    h.type_text("b");
    assert_eq!(h.rt.state.filter().search, "b");
    assert_eq!(h.row_keys(), vec![format!("row-{b}")]);
}

#[test]
fn enter_on_the_row_menu_button_does_not_start_the_selected_session() {
    let (mut h, [_, b, _]) = three();
    select(&mut h, b);
    tab_to(&mut h, &format!("row-menu-{b}"));
    h.press(Key::Enter);
    h.frames(10);
    assert_eq!(starts(&h), 0);
    assert_eq!(status(&h, b), SessionStatus::Inactive);
    // The button still has the focus and still works: Space presses it.
    h.press(Key::Text(" ".into()));
    assert!(
        !h.keys_with_prefix(&format!("menu-{b}-item")).is_empty(),
        "Space opened the row menu"
    );
}

#[test]
fn modifier_keys_do_not_drive_the_table() {
    let (mut h, [a, _, _]) = three();
    select(&mut h, a);
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    h.press_with(Key::Down, shift);
    assert_eq!(h.rt.state.selected(), Some(a));
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    h.press_with(Key::Enter, cmd);
    h.frames(10);
    assert_eq!(starts(&h), 0);
}

fn cmd() -> Mods {
    Mods {
        cmd: true,
        ..Mods::default()
    }
}

#[test]
fn cmd_f_works_after_a_reopen() {
    let (h, [_, b, _]) = three();
    let mut h = h.reopen();
    h.press_with(Key::Text("f".into()), cmd());
    h.type_text("b");
    assert_eq!(h.rt.state.filter().search, "b");
    assert_eq!(h.row_keys(), vec![format!("row-{b}")]);
}

#[test]
fn cmd_f_does_nothing_in_the_settings_dialog() {
    let (mut h, _) = three();
    h.tap("btn-settings");
    assert!(h.has("dlg-settings"));
    let before = h.focused();
    h.press_with(Key::Text("f".into()), cmd());
    assert_ne!(h.focused().as_deref(), Some("fld-search"));
    assert_eq!(h.focused(), before, "the focus stays where it was");
    h.type_text("zz");
    assert_eq!(h.rt.state.filter().search, "");
}

#[test]
fn cmd_f_does_nothing_in_the_create_dialog() {
    let (mut h, _) = three();
    h.open_iam_user_form();
    h.tap("fld-name");
    let before = h.focused();
    h.press_with(Key::Text("f".into()), cmd());
    assert_eq!(h.focused(), before, "the focus stays where it was");
    h.type_text("zz");
    assert_eq!(h.rt.state.filter().search, "");
    assert_eq!(h.text_of("fld-name").as_deref(), Some("zz"));
}

#[test]
fn down_and_enter_start_the_selected_session() {
    let (mut h, [a, _, _]) = three();
    assert_eq!(h.rt.state.selected(), None);
    h.tap("table");
    h.press(Key::Down);
    assert_eq!(h.rt.state.selected(), Some(a));
    h.press(Key::Enter);
    h.settle(|ui| ui.workspace().session(a).unwrap().status == SessionStatus::Active);
    let credentials =
        std::fs::read_to_string(h.home.path().join(".aws/credentials")).unwrap_or_default();
    assert!(credentials.contains("[pa]"), "{credentials}");
    assert!(credentials.contains("ASIAFAKE"), "{credentials}");
    assert_eq!(starts(&h), 1);
}
