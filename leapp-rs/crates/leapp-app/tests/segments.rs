//! Segments: save from the filter menu, apply from the sidebar, delete (F6 task 4).

mod common;

use common::{AppHarness, iam_user};
use leapp_app::Msg;
use leapp_core::{Nav, NewIamRoleChained, Provider, SessionId};

/// `u1` and `u2` (IAM User) and `c1` (chained, below `u1`), created in this order.
fn three() -> (AppHarness, [SessionId; 3]) {
    let (mut h, ids) = AppHarness::with_setup(|leapp| {
        let u1 = leapp.create_iam_user(iam_user("u1", "p1")).unwrap();
        let u2 = leapp.create_iam_user(iam_user("u2", "p2")).unwrap();
        let c1 = leapp
            .create_iam_role_chained(NewIamRoleChained {
                name: "c1".to_string(),
                parent_session_id: u1,
                role_arn: "arn:aws:iam::123456789012:role/deploy".to_string(),
                role_session_name: None,
                external_id: None,
                profile_name: "p3".to_string(),
                region: "eu-west-1".to_string(),
            })
            .unwrap();
        [u1, u2, c1]
    });
    h.frames(2);
    (h, ids)
}

fn rows(ids: &[SessionId]) -> Vec<String> {
    ids.iter().map(|id| format!("row-{id}")).collect()
}

fn nav(h: &AppHarness) -> Option<Nav> {
    let ui = &h.rt.state;
    ui.filter().nav(ui.workspace())
}

/// Sets the provider IAM User from the menu, opens the name dialog and types `name`.
fn start_save(h: &mut AppHarness, name: &str) {
    h.tap("btn-filter");
    h.tap("chk-provider-iam_user");
    h.tap("btn-save-segment");
    assert!(h.has("dlg-save-segment"));
    h.type_text(name);
}

/// Saves the current IAM User filter as `name`.
fn save(h: &mut AppHarness, name: &str) {
    start_save(h, name);
    h.tap("btn-save-segment-ok");
}

#[test]
fn save_a_segment_and_apply_it_after_a_restart() {
    let (mut h, [u1, u2, _]) = three();
    save(&mut h, "IAM Users");
    assert!(!h.has("dlg-save-segment"));
    assert_eq!(h.text_of("nav-segments").as_deref(), Some("Segments"));
    assert_eq!(h.text_of("nav-segment-0").as_deref(), Some("IAM Users"));
    assert_eq!(nav(&h), Some(Nav::Segment(0)));
    assert_eq!(h.leapp.workspace().segments.len(), 1);

    let mut h = h.reopen();
    assert!(h.rt.state.filter().is_empty());
    assert_eq!(h.text_of("nav-segment-0").as_deref(), Some("IAM Users"));
    h.tap("nav-segment-0");
    assert_eq!(h.row_keys().len(), 2);
    assert!(
        h.row_keys()
            .iter()
            .all(|k| *k == rows(&[u1])[0] || *k == rows(&[u2])[0])
    );
    assert_eq!(nav(&h), Some(Nav::Segment(0)));
    assert_eq!(h.rt.state.filter().providers, vec![Provider::IamUser]);

    h.tap("btn-filter");
    assert!(h.has("chk-provider-iam_user"));
    // The box is checked: removing the provider shows every row again.
    h.tap("chk-provider-iam_user");
    assert_eq!(h.row_keys().len(), 3);
}

#[test]
fn the_segment_section_sits_between_pinned_and_integrations() {
    let (mut h, _) = three();
    save(&mut h, "S");
    let y = |h: &AppHarness, k: &str| h.rect(k)[1];
    assert!(y(&h, "nav-pinned") < y(&h, "nav-segments"));
    assert!(y(&h, "nav-segments") < y(&h, "nav-segment-0"));
    assert!(y(&h, "nav-segment-0") < y(&h, "nav-integrations"));
}

#[test]
fn an_empty_name_shows_the_error() {
    let (mut h, _) = three();
    start_save(&mut h, "  ");
    h.tap("btn-save-segment-ok");
    assert!(h.has("dlg-save-segment"));
    assert_eq!(
        h.text_of("err-segment-name").as_deref(),
        Some("A segment needs a name.")
    );
    assert!(h.leapp.workspace().segments.is_empty());
}

#[test]
fn typing_clears_the_name_error() {
    let (mut h, _) = three();
    start_save(&mut h, "");
    h.tap("btn-save-segment-ok");
    assert!(h.has("err-segment-name"));
    // A tap on a button takes the focus from the field.
    h.tap("fld-segment-name");
    h.type_text("x");
    assert!(!h.has("err-segment-name"));
}

#[test]
fn an_existing_name_asks_to_replace() {
    let (mut h, _) = three();
    save(&mut h, "IAM Users");
    // A second filter: also the pinned-only box.
    h.tap("btn-filter");
    h.tap("chk-pinned-only");
    h.tap("btn-save-segment");
    h.type_text("iam users");
    h.tap("btn-save-segment-ok");
    assert!(!h.has("dlg-save-segment"));
    assert!(h.has("dlg-replace-segment"));
    assert_eq!(
        h.text_of("dlg-replace-segment").as_deref(),
        Some("Replace the segment \"iam users\"?")
    );

    // Cancel keeps the old filter.
    h.wait_for_arming();
    h.tap("btn-replace-segment-cancel");
    assert!(!h.has("dlg-replace-segment"));
    assert!(!h.has("dlg-save-segment"));
    let segments = h.leapp.workspace().segments;
    assert_eq!(segments.len(), 1);
    assert!(!segments[0].filter.pinned_only);

    // Replace saves the new one, in place, with the first name.
    h.tap("btn-filter");
    h.tap("btn-save-segment");
    h.type_text("iam users");
    h.tap("btn-save-segment-ok");
    h.wait_for_arming();
    h.tap("btn-replace-segment");
    assert!(!h.has("dlg-replace-segment"));
    let segments = h.leapp.workspace().segments;
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].name, "IAM Users");
    assert!(segments[0].filter.pinned_only);
}

#[test]
fn a_fast_second_click_cannot_replace() {
    let (mut h, _) = three();
    save(&mut h, "A");
    h.tap("btn-filter");
    h.tap("chk-pinned-only");
    h.tap("btn-save-segment");
    h.type_text("a");
    h.tap("btn-save-segment-ok");
    assert!(h.is_disabled("btn-replace-segment"));
    assert!(!h.leapp.workspace().segments[0].filter.pinned_only);
}

#[test]
fn delete_a_segment_from_its_menu() {
    let (mut h, _) = three();
    save(&mut h, "A");
    h.tap("btn-filter");
    h.tap("btn-save-segment");
    h.type_text("B");
    h.tap("btn-save-segment-ok");
    assert_eq!(h.leapp.workspace().segments.len(), 2);

    h.tap("btn-segment-menu-0");
    let item = h
        .keys_with_prefix("menu-segment-0-item")
        .into_iter()
        .find(|k| h.text_of(k).as_deref() == Some("Delete"))
        .expect("a Delete item");
    h.tap(&item);
    let names: Vec<_> = h
        .leapp
        .workspace()
        .segments
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["B"]);
    assert_eq!(h.text_of("nav-segment-0").as_deref(), Some("B"));
    assert!(!h.has("nav-segment-1"));
    // The filter stays as it is; it equals segment B now, so B is highlighted.
    assert_eq!(nav(&h), Some(Nav::Segment(0)));
}

#[test]
fn a_segment_of_a_deleted_profile_still_applies_and_shows_no_rows() {
    let (mut h, [u1, _, _]) = three();
    let p1 = h.leapp.workspace().session(u1).unwrap().profile_id;
    h.tap("btn-filter");
    h.tap(&format!("chk-profile-{p1}"));
    h.tap("btn-save-segment");
    h.type_text("P1");
    h.tap("btn-save-segment-ok");

    let leapp = h.leapp.clone();
    h.block_on(async move {
        // c1 is below u1: deleting u1 deletes it too.
        leapp.delete_session(u1).await.unwrap();
        leapp.delete_profile(p1).await
    })
    .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.tap("nav-all-sessions");
    h.settle_with(|h| h.row_keys().len() == 1);

    h.tap("nav-segment-0");
    assert!(h.row_keys().is_empty());
    assert!(h.has("filter-empty"));
    assert_eq!(h.rt.state.filter().profile_ids, vec![p1]);
}

#[test]
fn a_segment_stays_highlighted_after_untick_and_retick() {
    let (mut h, _) = three();
    // A segment with two values in the provider group.
    h.tap("btn-filter");
    h.tap("chk-provider-iam_user");
    h.tap("chk-provider-iam_role_chained");
    h.tap("btn-save-segment");
    h.type_text("Two");
    h.tap("btn-save-segment-ok");
    h.tap("nav-all-sessions");
    h.tap("nav-segment-0");
    assert_eq!(nav(&h), Some(Nav::Segment(0)));

    // Untick and retick the first box: the saved order is now different.
    if !h.has("chk-provider-iam_user") {
        h.tap("btn-filter");
    }
    h.tap("chk-provider-iam_user");
    assert_eq!(nav(&h), None);
    h.tap("chk-provider-iam_user");
    assert_eq!(
        h.rt.state.filter().providers,
        vec![Provider::IamRoleChained, Provider::IamUser]
    );
    assert_eq!(nav(&h), Some(Nav::Segment(0)));
}

#[test]
fn deleting_a_pinned_selected_session_of_the_applied_segment() {
    let (mut h, [u1, u2, _]) = three();
    save(&mut h, "IAM Users");
    h.tap("nav-all-sessions");
    h.tap("nav-segment-0");
    h.leapp.set_pinned(u2, true).unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.has(&format!("pin-{u2}")));
    h.tap(&format!("row-{u2}"));
    assert_eq!(h.rt.state.selected(), Some(u2));
    assert!(h.row_keys().contains(&format!("row-{u2}")));

    let leapp = h.leapp.clone();
    h.block_on(leapp.delete_session(u2)).unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| !h.has(&format!("row-{u2}")));

    let file: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(h.home.path().join(".leapp-rs/workspace.json")).unwrap(),
    )
    .unwrap();
    assert!(file["pinned"].as_array().unwrap().is_empty(), "{file}");
    assert_eq!(h.rt.state.selected(), None);
    assert_eq!(nav(&h), Some(Nav::Segment(0)));
    assert_eq!(h.row_keys(), rows(&[u1]));
}
