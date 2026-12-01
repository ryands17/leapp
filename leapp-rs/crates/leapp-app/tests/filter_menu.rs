//! The filter menu of the toolbar (F6 task 3).

mod common;

use common::{AppHarness, iam_user, synced_my_org};
use leapp_app::Msg;
use leapp_core::{NewIamRoleChained, SessionId};

/// `u1` (IAM User, `eu-west-1`), `u2` (IAM User, `us-east-1`) and `c1` (chained, below `u1`,
/// `eu-west-1`), created in this order.
fn three() -> (AppHarness, [SessionId; 3]) {
    let (mut h, ids) = AppHarness::with_setup(|leapp| {
        let u1 = leapp.create_iam_user(iam_user("u1", "p1")).unwrap();
        let mut second = iam_user("u2", "p2");
        second.region = "us-east-1".to_string();
        let u2 = leapp.create_iam_user(second).unwrap();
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

/// True if the check box `key` is checked, from the accessibility tree.
fn checked(h: &AppHarness, key: &str) -> bool {
    fn find<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if v["key"] == key {
            return Some(v);
        }
        v["children"].as_array()?.iter().find_map(|c| find(c, key))
    }
    let tree = h.rt.accessibility_json();
    let node = find(&tree, key).unwrap_or_else(|| panic!("no node keyed {key:?}"));
    node["states"]
        .as_array()
        .is_some_and(|s| s.iter().any(|v| v == "checked"))
}

/// The keys of the filter check boxes of the open menu (not the column boxes).
fn boxes(h: &AppHarness) -> Vec<String> {
    let mut keys = h.keys_with_prefix("chk-");
    keys.retain(|k| !k.starts_with("chk-column-"));
    keys
}

#[test]
fn provider_and_region_combine_with_and_across_groups_or_inside() {
    let (mut h, [u1, u2, c1]) = three();
    h.tap("btn-filter");
    assert!(h.has("menu-filter"));

    h.tap("chk-provider-iam_user");
    assert_eq!(h.row_keys(), rows(&[u1, u2]));
    h.tap("chk-region-eu-west-1");
    assert_eq!(h.row_keys(), rows(&[u1]));
    h.tap("chk-region-us-east-1");
    assert_eq!(h.row_keys(), rows(&[u1, u2]));
    h.tap("chk-provider-iam_role_chained");
    assert_eq!(h.row_keys(), rows(&[c1, u1, u2]));
}

#[test]
fn the_button_counts_the_active_groups() {
    let (mut h, _) = three();
    assert_eq!(h.text_of("btn-filter").as_deref(), Some("Filter"));

    h.tap("btn-filter");
    h.tap("chk-provider-iam_user");
    h.tap("chk-region-eu-west-1");
    h.tap("chk-region-us-east-1");
    assert_eq!(h.text_of("btn-filter").as_deref(), Some("Filter · 2"));
    h.tap("chk-pinned-only");
    assert_eq!(h.text_of("btn-filter").as_deref(), Some("Filter · 3"));

    // The search text is not a group.
    h.tap("fld-search");
    h.type_text("u1");
    assert_eq!(h.text_of("btn-filter").as_deref(), Some("Filter · 3"));
}

#[test]
fn the_menu_sets_the_one_filter_of_the_sidebar() {
    let (mut h, _) = three();
    h.tap("btn-filter");
    h.tap("chk-pinned-only");
    let ui = &h.rt.state;
    assert_eq!(
        ui.filter().nav(ui.workspace()),
        Some(leapp_core::Nav::Pinned)
    );
    assert!(ui.filter().pinned_only);
    // A tap on a sidebar item replaces what the menu set. The first tap only closes the menu.
    h.tap("nav-all-sessions");
    assert!(h.rt.state.filter().pinned_only);
    h.tap("nav-all-sessions");
    assert!(h.rt.state.filter().is_empty());
}

#[test]
fn a_named_profile_box_filters_by_profile() {
    let (mut h, [u1, _, _]) = three();
    let p1 = h.leapp.workspace().session(u1).unwrap().profile_id;
    h.tap("btn-filter");
    h.tap(&format!("chk-profile-{p1}"));
    assert_eq!(h.row_keys(), rows(&[u1]));
    assert_eq!(h.text_of("btn-filter").as_deref(), Some("Filter · 1"));
}

#[test]
fn an_integration_click_shows_in_the_menu() {
    let (mut h, _) = three();
    let id = synced_my_org(&mut h);
    h.tap(&format!("nav-integration-{id}"));
    h.tap("btn-filter");

    let on = format!("chk-integration-{id}");
    assert!(h.has(&on));
    assert!(checked(&h, &on));
    for key in boxes(&h).into_iter().filter(|k| *k != on) {
        assert!(!checked(&h, &key), "{key} must not be checked");
    }
}

#[test]
fn a_selected_region_that_no_session_uses_still_shows() {
    let (mut h, [u1, u2, c1]) = three();
    h.tap("btn-filter");
    h.tap("chk-region-us-east-1");
    assert_eq!(h.row_keys(), rows(&[u2]));

    let leapp = h.leapp.clone();
    h.block_on(async move { leapp.change_region(u2, "eu-west-1").await })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.row_keys().is_empty());

    assert!(h.has("chk-region-us-east-1"));
    assert!(checked(&h, "chk-region-us-east-1"));
    assert!(h.has("filter-empty"));

    h.tap("chk-region-us-east-1");
    assert!(!h.has("chk-region-us-east-1"), "no session uses it now");
    assert_eq!(h.row_keys(), rows(&[c1, u1, u2]));
}

#[test]
fn the_menu_lists_only_regions_in_use() {
    let (mut h, _) = three();
    h.tap("btn-filter");
    assert!(h.has("chk-region-eu-west-1"));
    assert!(h.has("chk-region-us-east-1"));
    assert!(!h.has("chk-region-ap-south-1"));
}

#[test]
fn a_press_outside_closes_the_menu_and_keeps_the_filter() {
    let (mut h, [u1, u2, _]) = three();
    h.tap("btn-filter");
    h.tap("chk-provider-iam_user");
    assert!(h.has("menu-filter"));

    // A press on the sidebar is outside the menu: it closes the menu and does nothing else.
    h.tap("nav-pinned");
    assert!(!h.has("menu-filter"));
    assert_eq!(h.row_keys(), rows(&[u1, u2]));
    assert_eq!(h.text_of("btn-filter").as_deref(), Some("Filter · 1"));
}

#[test]
fn a_selected_profile_that_was_deleted_still_shows_and_can_be_cleared() {
    let (mut h, [u1, u2, c1]) = three();
    let p1 = h.leapp.workspace().session(u1).unwrap().profile_id;
    h.tap("btn-filter");
    h.tap(&format!("chk-profile-{p1}"));
    assert_eq!(h.row_keys(), rows(&[u1]));

    let leapp = h.leapp.clone();
    h.block_on(async move { leapp.delete_profile(p1).await })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.row_keys().is_empty());

    let key = format!("chk-profile-{p1}");
    assert!(h.has(&key));
    assert!(checked(&h, &key));
    assert_eq!(h.text_of(&key).as_deref(), Some("Deleted profile"));

    h.tap(&key);
    assert!(!h.has(&key));
    assert_eq!(h.row_keys(), rows(&[c1, u1, u2]));
}

#[test]
fn a_selected_integration_that_is_not_in_the_workspace_still_shows_and_can_be_cleared() {
    let (mut h, [u1, u2, c1]) = three();
    // A segment can name an integration that is gone. `Ui::refresh` only resets a filter that
    // is the click on one integration, so the filter is set directly.
    let gone = uuid::Uuid::from_u128(0xdead);
    h.rt.state.set_filter(leapp_core::SessionFilter {
        integration_ids: vec![gone],
        pinned_only: false,
        ..leapp_core::SessionFilter::default()
    });
    // The tap redraws the view.
    h.tap("btn-filter");
    assert!(h.row_keys().is_empty());

    let key = format!("chk-integration-{gone}");
    assert!(h.has(&key));
    assert!(checked(&h, &key));
    assert_eq!(h.text_of(&key).as_deref(), Some("Deleted integration"));

    h.tap(&key);
    assert!(!h.has(&key));
    assert_eq!(h.row_keys(), rows(&[c1, u1, u2]));
}
