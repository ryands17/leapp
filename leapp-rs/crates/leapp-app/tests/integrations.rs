//! The integrations in the sidebar: the online dot, the `⋯` menu (sync, log out, edit, delete),
//! the filter of the table, and the add buttons (spec 14.1, 14.2, F4).

mod common;

use common::{AppHarness, iam_user, sso_session, synced_integration, synced_my_org, two_accounts};
use fake_aws::FakeAccount;
use jiff::SignedDuration;
use leapp_app::Msg;
use leapp_core::{IntegrationId, NewIamRoleChained, NewIntegration};
use rune::Key;

/// The `expiresIn` of the fake's `CreateToken`: 8 hours.
const TOKEN_SECONDS: i64 = 28_800;

fn dot(id: IntegrationId) -> String {
    format!("dot-integration-{id}")
}

fn nav(id: IntegrationId) -> String {
    format!("nav-integration-{id}")
}

/// Creates the integration `my-org` through core, with no login, and shows it in the sidebar.
fn offline_my_org(h: &mut AppHarness) -> IntegrationId {
    let id = h
        .leapp
        .create_integration(NewIntegration {
            alias: "my-org".into(),
            portal_url: "https://my-org.awsapps.com/start".into(),
            portal_region: "eu-west-1".into(),
            session_region: None,
        })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.has(&nav(id)));
    id
}

/// Moves the harness clock by `secs` and lets the UI draw again.
fn advance(h: &mut AppHarness, secs: i64) {
    h.clock.advance(SignedDuration::from_secs(secs));
    h.bridge.send(Msg::Refreshed);
    h.frames(2);
}

/// Opens the `⋯` menu of the integration `id` and returns the texts of its items, top to
/// bottom. Escape closes the menu again.
fn menu_items(h: &mut AppHarness, id: IntegrationId) -> Vec<String> {
    h.tap(&format!("integration-menu-{id}"));
    let items = h
        .keys_with_prefix(&format!("imenu-{id}-item"))
        .iter()
        .map(|k| h.text_of(k).unwrap_or_default())
        .collect();
    h.press(Key::Escape);
    items
}

/// Focuses `field` and deletes its text.
fn clear(h: &mut AppHarness, field: &str) {
    h.tap(field);
    h.press(Key::End);
    for _ in 0..80 {
        h.press(Key::Backspace);
    }
}

/// The keys of the rows of `ids`, sorted.
fn rows_of(ids: impl IntoIterator<Item = leapp_core::SessionId>) -> Vec<String> {
    let mut rows: Vec<_> = ids.into_iter().map(|id| format!("row-{id}")).collect();
    rows.sort();
    rows
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[test]
fn the_dot_shows_online_and_offline() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h);

    assert_eq!(
        h.text_of(&dot(id)).as_deref(),
        Some("online, expires in 8 hours")
    );

    advance(&mut h, TOKEN_SECONDS + 1);
    assert_eq!(h.text_of(&dot(id)).as_deref(), Some("offline"));
}

/// The dot and the menu use the rule of a sync (`SSO_TOKEN_MARGIN`): a token in its last minute
/// is offline, because a sync would log in first.
#[test]
fn a_token_in_its_last_minute_is_offline() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h);

    // 120 s left: online, and less than 1 hour shows as 1 hour.
    advance(&mut h, TOKEN_SECONDS - 120);
    assert_eq!(
        h.text_of(&dot(id)).as_deref(),
        Some("online, expires in 1 hour")
    );
    assert_eq!(menu_items(&mut h, id)[0], "Sync");

    // 30 s left.
    advance(&mut h, 90);
    assert_eq!(h.text_of(&dot(id)).as_deref(), Some("offline"));
    assert_eq!(menu_items(&mut h, id)[0], "Log in and sync");
}

#[test]
fn the_menu_label_follows_the_login() {
    let mut h = AppHarness::new();
    let id = offline_my_org(&mut h);

    assert_eq!(h.text_of(&dot(id)).as_deref(), Some("offline"));
    assert_eq!(
        menu_items(&mut h, id),
        [
            "Log in and sync",
            "Log out",
            "Set region for all sessions…",
            "Edit",
            "Delete"
        ]
    );

    h.fake.set_sso_accounts(two_accounts());
    h.tap_integration_menu_item(id, "Log in and sync");
    h.settle(|ui| ui.workspace().sessions_of(id).len() == 4);

    assert_eq!(
        menu_items(&mut h, id),
        [
            "Sync",
            "Log out",
            "Set region for all sessions…",
            "Edit",
            "Delete"
        ]
    );
}

#[test]
fn edit_changes_the_alias() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h);

    h.tap_integration_menu_item(id, "Edit");
    assert!(h.has("dlg-integration"));
    assert!(h.has_text("Edit AWS SSO integration"), "the title");
    assert_eq!(h.text_of("fld-alias").as_deref(), Some("my-org"));
    assert_eq!(
        h.text_of("fld-portal-url").as_deref(),
        Some("https://my-org.awsapps.com/start")
    );
    assert!(h.shows("sel-portal-region-value-trigger", "eu-west-1"));
    assert_eq!(h.text_of("btn-integration-submit").as_deref(), Some("Save"));

    clear(&mut h, "fld-alias");
    h.type_text("work");
    h.tap("btn-integration-submit");
    h.settle_with(|h| !h.has("dlg-integration"));

    assert_eq!(h.text_of(&nav(id)).as_deref(), Some("work"));
    assert_eq!(h.leapp.workspace().integration(id).unwrap().alias, "work");
    // A change of the alias only keeps the login.
    assert_eq!(
        h.text_of(&dot(id)).as_deref(),
        Some("online, expires in 8 hours")
    );
}

#[test]
fn an_edit_error_shows_under_the_field() {
    let mut h = AppHarness::new();
    let id = offline_my_org(&mut h);

    h.tap_integration_menu_item(id, "Edit");
    clear(&mut h, "fld-portal-url");
    h.type_text("nope");
    h.tap("btn-integration-submit");
    h.settle_with(|h| h.has("err-portal-url"));

    let error = h.text_of("err-portal-url").unwrap();
    assert!(error.contains("must start with https://"), "{error}");
    assert!(h.has("dlg-integration"), "the dialog stays open");
    assert_eq!(
        h.leapp.workspace().integration(id).unwrap().portal_url,
        "https://my-org.awsapps.com/start"
    );
}

/// The edit form opens on the saved session region: an edit of the alias keeps it.
#[test]
fn an_edit_keeps_the_session_region() {
    let mut h = AppHarness::new();
    let id = offline_my_org(&mut h);
    h.leapp
        .update_integration(
            id,
            leapp_core::IntegrationUpdate {
                alias: "my-org".into(),
                portal_url: "https://my-org.awsapps.com/start".into(),
                portal_region: "eu-west-1".into(),
                session_region: Some("eu-central-1".into()),
            },
        )
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle(|ui| {
        ui.workspace()
            .integration(id)
            .is_some_and(|i| i.session_region.is_some())
    });

    h.tap_integration_menu_item(id, "Edit");
    clear(&mut h, "fld-alias");
    h.type_text("work");
    h.tap("btn-integration-submit");
    h.settle_with(|h| !h.has("dlg-integration"));

    let ws = h.leapp.workspace();
    let integration = ws.integration(id).unwrap();
    assert_eq!(integration.alias, "work");
    assert_eq!(integration.session_region.as_deref(), Some("eu-central-1"));
}

#[test]
fn delete_asks_and_removes() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h);

    h.tap_integration_menu_item(id, "Delete");
    assert_eq!(
        h.text_of("dlg-delete-integration").as_deref(),
        Some("Delete integration my-org? Its 4 sessions will also be deleted.")
    );
    assert!(h.is_disabled("btn-delete-integration-yes"));
    h.tap("btn-delete-integration-yes");
    h.frames(3);
    assert!(
        h.has("dlg-delete-integration"),
        "an early answer is ignored"
    );

    h.wait_for_arming();
    assert!(!h.is_disabled("btn-delete-integration-yes"));
    h.tap("btn-delete-integration-yes");
    h.settle_with(|h| !h.has(&nav(id)));

    assert!(!h.has("dlg-delete-integration"));
    assert!(h.row_keys().is_empty());
    assert!(h.leapp.workspace().integrations.is_empty());
    assert_eq!(h.fake.count("Logout"), 1);
}

#[test]
fn delete_no_keeps_the_integration() {
    let mut h = AppHarness::new();
    let id = offline_my_org(&mut h);

    h.tap_integration_menu_item(id, "Delete");
    // No sessions: only the first sentence.
    assert_eq!(
        h.text_of("dlg-delete-integration").as_deref(),
        Some("Delete integration my-org?")
    );
    h.wait_for_arming();
    h.tap("btn-delete-integration-no");
    h.frames(30);

    assert!(!h.has("dlg-delete-integration"));
    assert!(h.has(&nav(id)));
    assert!(h.leapp.workspace().integration(id).is_some());
}

/// The count has the SSO sessions and the chained sessions below them: the delete deletes all.
#[test]
fn the_delete_count_has_the_chained_sessions() {
    let mut h = AppHarness::new();
    h.fake.set_sso_accounts(vec![FakeAccount::new(
        "111111111111",
        "prod",
        "prod@example.com",
        &["Admin"],
    )]);
    let id = offline_my_org(&mut h);
    h.tap_integration_menu_item(id, "Log in and sync");
    h.settle(|ui| ui.workspace().sessions_of(id).len() == 1);

    h.tap_integration_menu_item(id, "Delete");
    assert_eq!(
        h.text_of("dlg-delete-integration").as_deref(),
        Some("Delete integration my-org? Its 1 session will also be deleted.")
    );
    h.wait_for_arming();
    h.tap("btn-delete-integration-no");
    h.frames(30);

    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
    h.leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "deploy".into(),
            parent_session_id: sid,
            role_arn: "arn:aws:iam::111111111111:role/deploy".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "deploy".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.row_keys().len() == 2);

    h.tap_integration_menu_item(id, "Delete");
    assert_eq!(
        h.text_of("dlg-delete-integration").as_deref(),
        Some("Delete integration my-org? Its 2 sessions will also be deleted.")
    );
    h.wait_for_arming();
    h.tap("btn-delete-integration-yes");
    h.settle_with(|h| !h.has(&nav(id)));
    assert!(h.leapp.workspace().sessions.is_empty());
}

/// The logout also stops the chained session below the SSO session (owner decision 2026-12-01).
#[test]
fn log_out_stops_its_sessions() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h);
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
    let cid = h
        .leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "deploy".into(),
            parent_session_id: sid,
            role_arn: "arn:aws:iam::111111111111:role/deploy".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "deploy".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    let status = format!("status-{sid}");
    let chained_status = format!("status-{cid}");
    h.settle_with(|h| h.has(&chained_status));
    h.tap(&status);
    h.settle_with(|h| h.text_of(&status).as_deref() == Some("active"));
    h.tap(&chained_status);
    h.settle_with(|h| h.text_of(&chained_status).as_deref() == Some("active"));

    h.tap_integration_menu_item(id, "Log out");
    h.settle_with(|h| {
        h.text_of(&status).as_deref() == Some("inactive")
            && h.text_of(&chained_status).as_deref() == Some("inactive")
    });

    assert_eq!(h.text_of(&dot(id)).as_deref(), Some("offline"));
    assert_eq!(h.fake.count("Logout"), 1);
}

#[test]
fn a_click_on_an_integration_filters_the_table() {
    let (mut h, user) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "default")).unwrap());
    let a = synced_my_org(&mut h);
    let b = synced_integration(&mut h, "other-org");
    h.settle_with(|h| h.row_keys().len() == 9);

    h.tap(&nav(a));
    assert_eq!(
        sorted(h.row_keys()),
        rows_of(h.rt.state.workspace().sessions_of(a))
    );

    h.tap(&nav(b));
    assert_eq!(
        sorted(h.row_keys()),
        rows_of(h.rt.state.workspace().sessions_of(b))
    );

    h.tap("nav-all-sessions");
    assert_eq!(h.row_keys().len(), 9);
    assert!(h.has(&format!("row-{user}")));
}

/// A chained session with the name `name` below `parent`.
fn chained(name: &str, parent: leapp_core::SessionId) -> NewIamRoleChained {
    NewIamRoleChained {
        name: name.into(),
        parent_session_id: parent,
        role_arn: format!("arn:aws:iam::111111111111:role/{name}"),
        role_session_name: None,
        external_id: None,
        profile_name: name.into(),
        region: "eu-west-1".into(),
    }
}

/// The filter of an integration also shows the chained sessions below its SSO sessions, at
/// each depth (owner decision 2026-12-01). The chain below an IAM User stays hidden.
#[test]
fn the_integration_filter_shows_the_chained_sessions_below_its_sso_sessions() {
    let (mut h, user) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "default")).unwrap());
    let a = synced_my_org(&mut h);
    let b = synced_integration(&mut h, "other-org");
    let parent = h.rt.state.workspace().sessions_of(a)[0];
    let child = h
        .leapp
        .create_iam_role_chained(chained("child", parent))
        .unwrap();
    let grand_child = h
        .leapp
        .create_iam_role_chained(chained("grand-child", child))
        .unwrap();
    let user_child = h
        .leapp
        .create_iam_role_chained(chained("user-child", user))
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.row_keys().len() == 12);

    h.tap(&nav(a));
    let mut expected = h.rt.state.workspace().sessions_of(a);
    expected.extend([child, grand_child]);
    assert_eq!(sorted(h.row_keys()), rows_of(expected));

    h.tap(&nav(b));
    assert_eq!(
        sorted(h.row_keys()),
        rows_of(h.rt.state.workspace().sessions_of(b))
    );

    h.tap("nav-all-sessions");
    assert_eq!(h.row_keys().len(), 12);
    for id in [user, child, grand_child, user_child] {
        assert!(h.has(&format!("row-{id}")));
    }
}

#[test]
fn a_delete_of_the_filtered_integration_clears_the_filter() {
    let (mut h, user) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "default")).unwrap());
    let id = synced_my_org(&mut h);
    h.tap(&nav(id));
    assert_eq!(h.row_keys().len(), 4);

    h.tap_integration_menu_item(id, "Delete");
    h.wait_for_arming();
    h.tap("btn-delete-integration-yes");
    h.settle_with(|h| !h.has(&nav(id)));

    assert_eq!(h.row_keys(), [format!("row-{user}")]);
}

#[test]
fn the_empty_state_offers_an_integration() {
    let mut h = AppHarness::new();
    assert_eq!(
        h.text_of("btn-empty-add-integration").as_deref(),
        Some("Add AWS SSO integration")
    );

    h.tap("btn-empty-add-integration");

    assert!(h.has("dlg-integration"));
    assert_eq!(h.text_of("btn-integration-submit").as_deref(), Some("Add"));
}

#[test]
fn the_plus_beside_integrations_opens_the_dialog() {
    let mut h = AppHarness::new();
    h.tap("btn-add-integration");

    assert!(h.has("dlg-integration"));
    assert_eq!(h.text_of("btn-integration-submit").as_deref(), Some("Add"));
}

#[test]
fn the_parent_select_names_the_sso_role() {
    let mut h = AppHarness::new();
    synced_my_org(&mut h);
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");

    h.open_chained_form();
    h.tap("sel-parent-value-trigger");
    h.frames(10);

    assert_eq!(
        h.text_of(&format!("sel-parent-option-{sid}")).as_deref(),
        Some("prod (Admin)")
    );
}
