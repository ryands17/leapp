//! The search box of the toolbar and the no-match state of the table (F6 task 1).

mod common;

use common::{AppHarness, iam_user, synced_my_org};
use leapp_core::SessionId;
use rune::Key;

/// `prod-admin`, `dev` and `prod-db`, created in this order.
fn three() -> (AppHarness, [SessionId; 3]) {
    let (mut h, ids) = AppHarness::with_setup(|leapp| {
        [
            leapp.create_iam_user(iam_user("prod-admin", "a")).unwrap(),
            leapp.create_iam_user(iam_user("dev", "b")).unwrap(),
            leapp.create_iam_user(iam_user("prod-db", "c")).unwrap(),
        ]
    });
    h.frames(2);
    (h, ids)
}

fn rows(ids: &[SessionId]) -> Vec<String> {
    ids.iter().map(|id| format!("row-{id}")).collect()
}

fn search(h: &mut AppHarness, text: &str) {
    h.tap("fld-search");
    h.type_text(text);
}

#[test]
fn typing_in_search_shows_only_matching_rows() {
    let (mut h, [admin, dev, db]) = three();
    assert_eq!(h.row_keys().len(), 3);

    search(&mut h, "prod");

    // Name order: prod-admin before prod-db. `dev` is hidden.
    assert_eq!(h.row_keys(), rows(&[admin, db]));
    assert!(!h.has(&format!("row-{dev}")));
    assert_eq!(h.rt.state.filter().search, "prod");
    assert_eq!(h.rt.state.shown_ids(), vec![admin, db]);
}

#[test]
fn esc_clears_the_search() {
    let (mut h, _) = three();
    search(&mut h, "prod");
    assert_eq!(h.row_keys().len(), 2);

    h.press(Key::Escape);

    assert_eq!(h.row_keys().len(), 3);
    assert_eq!(h.rt.state.filter().search, "");
    assert_eq!(h.text_of("fld-search").unwrap_or_default(), "");
    // The field keeps the focus: typing goes on in it.
    h.type_text("dev");
    assert_eq!(h.row_keys().len(), 1);
}

#[test]
fn a_filter_with_no_rows_offers_clear_filter() {
    let (mut h, _) = three();
    search(&mut h, "zzz");

    assert!(h.row_keys().is_empty());
    assert!(h.has("filter-empty"));
    assert_eq!(
        h.text_of("filter-empty").as_deref(),
        Some("No sessions match the filter")
    );
    assert!(!h.has("empty-state"));
    assert!(h.has("fld-search"), "the toolbar stays");

    h.tap("btn-clear-filter");

    assert_eq!(h.row_keys().len(), 3);
    assert_eq!(h.rt.state.filter().search, "");
    assert!(!h.has("filter-empty"));
}

#[test]
fn a_workspace_with_no_sessions_keeps_the_empty_state() {
    let mut h = AppHarness::new();
    h.frames(2);
    assert!(h.has("empty-state"));
    assert!(!h.has("filter-empty"));
}

#[test]
fn all_sessions_clears_the_search_and_the_integration() {
    let (mut h, _) = three();
    let id = synced_my_org(&mut h);
    let all = h.rt.state.workspace().sessions.len();
    h.tap(&format!("nav-integration-{id}"));
    assert_eq!(h.row_keys().len(), 4);
    search(&mut h, "admin");
    assert!(h.row_keys().len() < 4);

    h.tap("nav-all-sessions");

    assert_eq!(h.row_keys().len(), all);
    assert_eq!(h.rt.state.filter().search, "");
    assert!(h.rt.state.filter().integration_ids.is_empty());
    assert_eq!(h.text_of("fld-search").unwrap_or_default(), "");
}
