//! The session region of an integration (spec F5, design 4.1): the `Region for new sessions`
//! field of the integration dialog, and `Set region for all sessions…` in the integration menu.

mod common;

use common::{AppHarness, sso_session};
use fake_aws::FakeAccount;
use leapp_app::Msg;
use leapp_core::regions::DEFAULT_REGION;
use leapp_core::{IntegrationId, IntegrationUpdate, NewIntegration, SessionId};

const SET_REGION_ITEM: &str = "Set region for all sessions…";
const HELP: &str = "New sessions from a sync get this region. To change existing sessions, use Set region for \
     all sessions.";
const NONE_LABEL: &str = "None (use default region)";

/// One account with three roles: 3 SSO rows after a sync.
fn three_roles() -> Vec<FakeAccount> {
    vec![FakeAccount::new(
        "111111111111",
        "prod",
        "prod@example.com",
        &["Admin", "ReadOnly", "Deploy"],
    )]
}

/// Creates the integration `my-org` through core with `session_region`, then logs in and syncs
/// it from its menu, and waits for its 3 rows.
fn synced_my_org(h: &mut AppHarness, session_region: Option<&str>) -> IntegrationId {
    h.fake.set_sso_accounts(three_roles());
    let id = h
        .leapp
        .create_integration(NewIntegration {
            alias: "my-org".into(),
            portal_url: "https://my-org.awsapps.com/start".into(),
            portal_region: "eu-west-1".into(),
            session_region: session_region.map(str::to_string),
        })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    h.settle_with(|h| h.has(&format!("nav-integration-{id}")));
    h.tap_integration_menu_item(id, "Log in and sync");
    h.settle(|ui| ui.workspace().sessions_of(id).len() == 3 && ui.pending_question_count() == 0);
    id
}

/// The region chip of each row of `id`, by session.
fn row_regions(h: &AppHarness, id: IntegrationId) -> Vec<(SessionId, String)> {
    let mut sessions = h.leapp.workspace().sessions_of(id);
    sessions.sort();
    sessions
        .into_iter()
        .map(|s| {
            (
                s,
                h.text_of(&format!("cell-region-{s}")).unwrap_or_default(),
            )
        })
        .collect()
}

/// The `session_region` of `id` in core.
fn session_region(h: &AppHarness, id: IntegrationId) -> Option<String> {
    h.leapp
        .workspace()
        .integration(id)
        .unwrap()
        .session_region
        .clone()
}

/// Opens the list of the region select `key` and chooses `region`.
fn choose_region(h: &mut AppHarness, key: &str, region: &str) {
    h.tap(&format!("{key}-value-trigger"));
    h.type_text(region);
    h.frames(10);
    h.tap(&format!("{key}-option-{region}"));
}

/// Changes the region of session `sid` by hand, through core, and shows it.
fn change_by_hand(h: &mut AppHarness, sid: SessionId, region: &str) {
    let leapp = h.leapp.clone();
    let region_owned = region.to_string();
    h.block_on(async move { leapp.change_region(sid, &region_owned).await })
        .unwrap();
    h.bridge.send(Msg::Refreshed);
    let cell = format!("cell-region-{sid}");
    let want = region.to_uppercase();
    h.settle_with(|h| h.text_of(&cell).as_deref() == Some(want.as_str()));
}

/// Sets the `session_region` of `id` through core, and keeps the other values.
fn set_session_region(h: &AppHarness, id: IntegrationId, region: Option<&str>) {
    let i = h.leapp.workspace().integration(id).unwrap().clone();
    h.leapp
        .update_integration(
            id,
            IntegrationUpdate {
                alias: i.alias,
                portal_url: i.portal_url,
                portal_region: i.portal_region,
                session_region: region.map(str::to_string),
            },
        )
        .unwrap();
}

#[test]
fn set_region_from_the_integration_menu() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, None);
    let sid = sso_session(&h.rt.state, "111111111111", "Deploy");
    change_by_hand(&mut h, sid, "us-west-2");

    h.tap_integration_menu_item(id, SET_REGION_ITEM);
    assert!(h.has("dlg-set-region-all"));
    assert_eq!(
        h.text_of("txt-set-region-all").as_deref(),
        Some(
            "This changes the region of all 3 sessions of my-org, also sessions you changed by \
             hand."
        )
    );
    assert!(
        h.shows("sel-set-region-all-value-trigger", DEFAULT_REGION),
        "with no session region, the dialog opens on the default region"
    );
    assert_eq!(
        h.text_of("btn-set-region-all-save").as_deref(),
        Some("Set region")
    );

    choose_region(&mut h, "sel-set-region-all", "eu-central-1");
    h.tap("btn-set-region-all-save");
    h.settle_with(|h| !h.has("dlg-set-region-all"));
    h.settle_with(|h| row_regions(h, id).iter().all(|(_, r)| r == "EU-CENTRAL-1"));

    assert_eq!(row_regions(&h, id).len(), 3);
    assert_eq!(session_region(&h, id).as_deref(), Some("eu-central-1"));
    assert_eq!(h.rt.state.error(), None);
}

#[test]
fn the_dialog_opens_on_the_session_region() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, Some("eu-west-2"));

    h.tap_integration_menu_item(id, SET_REGION_ITEM);

    assert!(h.shows("sel-set-region-all-value-trigger", "eu-west-2"));
}

#[test]
fn cancel_changes_nothing() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, None);
    let before = row_regions(&h, id);

    h.tap_integration_menu_item(id, SET_REGION_ITEM);
    choose_region(&mut h, "sel-set-region-all", "eu-central-1");
    h.tap("btn-set-region-all-cancel");
    h.frames(30);

    assert!(!h.has("dlg-set-region-all"));
    assert_eq!(row_regions(&h, id), before);
    assert!(before.iter().all(|(_, r)| r == "US-EAST-1"), "{before:?}");
    let ws = h.leapp.workspace();
    for sid in ws.sessions_of(id) {
        assert_eq!(ws.session(sid).unwrap().region, DEFAULT_REGION);
    }
    assert_eq!(session_region(&h, id), None);
}

/// A failed save shows its error in the toast and closes the dialog.
#[test]
fn an_error_goes_to_the_toast() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, None);

    h.tap_integration_menu_item(id, SET_REGION_ITEM);
    // The integration goes away while the dialog is open.
    let leapp = h.leapp.clone();
    h.block_on(async move { leapp.delete_integration(id).await })
        .unwrap();
    choose_region(&mut h, "sel-set-region-all", "eu-central-1");
    h.tap("btn-set-region-all-save");
    h.settle_with(|h| !h.has("dlg-set-region-all"));

    let error =
        h.rt.state
            .error()
            .expect("an error in the toast")
            .to_string();
    assert!(error.contains(&id.to_string()), "{error}");
    assert!(h.has("toast-error"));
}

#[test]
fn the_field_has_its_help_and_a_none_option() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, None);

    h.tap_integration_menu_item(id, "Edit");
    assert_eq!(h.text_of("txt-session-region-help").as_deref(), Some(HELP));
    assert!(
        h.shows("sel-session-region-value-trigger", NONE_LABEL),
        "an integration with no session region opens on None"
    );
    h.tap("sel-session-region-value-trigger");
    h.frames(10);

    assert_eq!(
        h.text_of("sel-session-region-option-none").as_deref(),
        Some(NONE_LABEL)
    );
}

#[test]
fn edit_opens_on_the_session_region() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, Some("eu-west-2"));

    h.tap_integration_menu_item(id, "Edit");

    assert!(h.shows("sel-session-region-value-trigger", "eu-west-2"));
}

#[test]
fn saving_the_field_changes_no_row() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, None);
    let before = row_regions(&h, id);

    h.tap_integration_menu_item(id, "Edit");
    choose_region(&mut h, "sel-session-region", "eu-west-2");
    h.tap("btn-integration-submit");
    h.settle_with(|h| !h.has("dlg-integration"));

    assert_eq!(session_region(&h, id).as_deref(), Some("eu-west-2"));
    assert_eq!(row_regions(&h, id), before);

    h.tap_integration_menu_item(id, "Edit");
    // The list opens on `eu-west-2`; the search finds the none option by its text.
    choose_region(&mut h, "sel-session-region", "none");
    h.tap("btn-integration-submit");
    h.settle_with(|h| !h.has("dlg-integration"));

    assert_eq!(session_region(&h, id), None);
    assert_eq!(row_regions(&h, id), before);
}

/// The save takes the value that the dialog shows, not a later value in core.
#[test]
fn the_edit_saves_the_value_of_the_field() {
    let mut h = AppHarness::new();
    let id = synced_my_org(&mut h, None);

    h.tap_integration_menu_item(id, "Edit");
    set_session_region(&h, id, Some("eu-west-2"));
    h.tap("btn-integration-submit");
    h.settle_with(|h| !h.has("dlg-integration"));

    assert_eq!(session_region(&h, id), None);
}

#[test]
fn an_add_saves_the_session_region() {
    let mut h = AppHarness::new();
    h.tap("btn-empty-add-integration");
    h.tap("fld-alias");
    h.type_text("my-org");
    h.tap("fld-portal-url");
    h.type_text("https://my-org.awsapps.com/start");
    choose_region(&mut h, "sel-session-region", "ap-south-1");
    h.tap("btn-integration-submit");
    h.settle_with(|h| !h.has("dlg-integration"));

    let ws = h.leapp.workspace();
    assert_eq!(ws.integrations.len(), 1);
    assert_eq!(
        ws.integrations[0].session_region.as_deref(),
        Some("ap-south-1")
    );
}

#[test]
fn the_labels_tell_the_regions_apart() {
    let mut h = AppHarness::new();
    h.tap("btn-empty-add-integration");

    assert!(h.has_text("Portal region (IAM Identity Center region)"));
    assert!(h.has_text("Region for new sessions (optional)"));
    assert!(
        h.shows("sel-session-region-value-trigger", NONE_LABEL),
        "a new integration has no session region"
    );
}
