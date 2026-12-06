//! The Settings dialog: the default region (General tab) and the named profiles (Profiles tab).

mod common;

use common::{AppHarness, iam_user};
use leapp_app::Msg;
use leapp_app::tray::TrayAction;
use leapp_core::{SessionId, SessionStatus, Workspace};
use rune::{Key, KeyEvent, Mods};
use uuid::Uuid;

/// The ID of the profile `name` in `ws`.
fn profile_id(ws: &Workspace, name: &str) -> Uuid {
    ws.profiles
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no profile {name:?}"))
        .id
}

/// True if the element `key`, or an element inside it, shows exactly `text`.
fn shows(h: &AppHarness, key: &str, text: &str) -> bool {
    let elements = h.rt.elements();
    let Some(el) = elements
        .iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
    else {
        return false;
    };
    let prefix = format!("{}/", el.path);
    elements
        .iter()
        .filter(|e| !e.exiting && (e.path == el.path || e.path.starts_with(&prefix)))
        .any(|e| e.text.as_deref() == Some(text))
}

/// Selects all the text of the focused field (Cmd+A).
fn select_all(h: &mut AppHarness) {
    h.rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    h.frames(1);
}

/// Opens the Settings dialog on its Profiles tab.
fn open_profiles(h: &mut AppHarness) {
    h.tap("btn-settings");
    assert!(h.has("dlg-settings"), "the settings dialog is open");
    h.tap("tab-profiles");
    // The dialog changes its height with the tab; wait until it stops moving.
    h.frames(30);
}

/// Types `name` in the new profile field and taps the add button.
fn add_profile(h: &mut AppHarness, name: &str) {
    h.tap("fld-new-profile");
    h.type_text(name);
    h.tap("btn-profile-add");
}

/// A harness with the profile `dev` and the IAM User session `app` on it.
fn with_session_on_dev() -> (AppHarness, SessionId) {
    AppHarness::with_setup(|l| {
        l.create_profile("dev").unwrap();
        l.create_iam_user(iam_user("app", "dev")).unwrap()
    })
}

#[test]
fn the_default_region_is_set_in_settings() {
    let mut h = AppHarness::new();
    h.tap("btn-settings");
    h.tap("tab-general");
    assert!(
        shows(&h, "sel-default-region-value-trigger", "us-east-1"),
        "the select shows the saved default region"
    );

    h.tap("sel-default-region-value-trigger");
    h.type_text("eu-west-1");
    h.frames(10);
    h.tap("sel-default-region-option-eu-west-1");

    assert_eq!(h.leapp.workspace().settings.default_region, "eu-west-1");
    assert!(shows(&h, "sel-default-region-value-trigger", "eu-west-1"));

    h.tap("btn-settings-close");
    assert!(!h.has("dlg-settings"), "the dialog is closed");
    h.open_iam_user_form();
    assert_eq!(h.rt.state.create_form().region(), "eu-west-1");
    assert!(shows(&h, "sel-region-value-trigger", "eu-west-1"));
}

#[test]
fn a_profile_is_added() {
    let mut h = AppHarness::new();
    open_profiles(&mut h);
    add_profile(&mut h, "dev");

    let id = profile_id(&h.leapp.workspace(), "dev");
    assert_eq!(
        h.text_of(&format!("profile-row-{id}")).as_deref(),
        Some("dev")
    );
    assert!(!h.has("err-new-profile"));

    add_profile(&mut h, "default");
    assert_eq!(
        h.text_of("err-new-profile").as_deref(),
        Some("\"default\" is not a valid profile name")
    );
    assert_eq!(h.leapp.workspace().profiles.len(), 2, "no profile is added");
}

#[test]
fn a_profile_is_renamed() {
    let (mut h, sid) = with_session_on_dev();
    let id = profile_id(&h.leapp.workspace(), "dev");
    open_profiles(&mut h);

    h.tap(&format!("btn-profile-rename-{id}"));
    let field = format!("fld-profile-rename-{id}");
    assert!(h.has(&field), "the rename field is open");
    // Type over the current name.
    h.tap(&field);
    select_all(&mut h);
    h.type_text("stage");
    h.tap(&format!("btn-profile-rename-save-{id}"));
    h.settle_with(|h| h.has(&format!("profile-name-{id}")));

    assert_eq!(h.leapp.workspace().profile_name(id), Some("stage"));
    assert_eq!(
        h.text_of(&format!("profile-name-{id}")).as_deref(),
        Some("stage")
    );
    assert_eq!(
        h.text_of(&format!("cell-profile-{sid}")).as_deref(),
        Some("stage")
    );
}

#[test]
fn a_rename_to_a_name_in_use_shows_the_error_under_the_field() {
    let (mut h, _) = AppHarness::with_setup(|l| {
        l.create_profile("dev").unwrap();
        l.create_profile("stage").unwrap();
    });
    let id = profile_id(&h.leapp.workspace(), "dev");
    open_profiles(&mut h);

    h.tap(&format!("btn-profile-rename-{id}"));
    let field = format!("fld-profile-rename-{id}");
    h.tap(&field);
    select_all(&mut h);
    h.type_text("stage");
    h.tap(&format!("btn-profile-rename-save-{id}"));
    let err = format!("err-profile-rename-{id}");
    h.settle_with(|h| h.has(&err));

    assert_eq!(h.text_of(&err).as_deref(), Some("Profile already exists"));
    assert!(h.has(&field), "the field stays open");
    assert_eq!(h.leapp.workspace().profile_name(id), Some("dev"));
}

#[test]
fn delete_asks_and_moves_the_sessions() {
    let (mut h, sid) = with_session_on_dev();
    let id = profile_id(&h.leapp.workspace(), "dev");
    open_profiles(&mut h);

    h.tap(&format!("btn-profile-delete-{id}"));
    assert_eq!(
        h.text_of("dlg-delete-profile").as_deref(),
        Some("Delete profile dev? 1 session that uses it will move to the default profile.")
    );
    assert!(h.is_disabled("btn-delete-profile-yes"));
    h.tap("btn-delete-profile-yes");
    assert!(
        h.has("dlg-delete-profile"),
        "an answer before arming is ignored"
    );

    h.wait_for_arming();
    assert!(!h.is_disabled("btn-delete-profile-yes"));
    h.tap("btn-delete-profile-yes");
    let row = format!("profile-row-{id}");
    h.settle_with(|h| !h.has(&row));

    assert!(!h.has("dlg-delete-profile"));
    assert!(h.leapp.workspace().profile_name(id).is_none());
    assert_eq!(
        h.text_of(&format!("cell-profile-{sid}")).as_deref(),
        Some("default")
    );
}

#[test]
fn delete_of_an_unused_profile_asks_without_the_second_sentence() {
    let (mut h, ()) = AppHarness::with_setup(|l| {
        l.create_profile("dev").unwrap();
    });
    let id = profile_id(&h.leapp.workspace(), "dev");
    open_profiles(&mut h);

    h.tap(&format!("btn-profile-delete-{id}"));
    assert_eq!(
        h.text_of("dlg-delete-profile").as_deref(),
        Some("Delete profile dev?")
    );
    h.wait_for_arming();
    h.tap("btn-delete-profile-no");
    assert!(!h.has("dlg-delete-profile"));
    assert!(h.has(&format!("profile-row-{id}")), "no answers no delete");
    assert_eq!(h.leapp.workspace().profile_name(id), Some("dev"));
}

#[test]
fn the_default_profile_has_no_rename_or_delete() {
    let (mut h, ()) = AppHarness::with_setup(|l| {
        l.create_profile("dev").unwrap();
    });
    let ws = h.leapp.workspace();
    let default = profile_id(&ws, "default");
    let dev = profile_id(&ws, "dev");
    open_profiles(&mut h);

    assert!(h.has(&format!("profile-row-{default}")));
    assert!(!h.has(&format!("btn-profile-rename-{default}")));
    assert!(!h.has(&format!("btn-profile-delete-{default}")));
    assert!(h.has(&format!("btn-profile-rename-{dev}")));
    assert!(h.has(&format!("btn-profile-delete-{dev}")));
}

#[test]
fn a_late_result_of_an_old_rename_does_not_change_a_new_rename() {
    let (mut h, ()) = AppHarness::with_setup(|l| {
        l.create_profile("dev").unwrap();
    });
    let id = profile_id(&h.leapp.workspace(), "dev");
    let field = format!("fld-profile-rename-{id}");
    open_profiles(&mut h);

    // Rename 1 waits for a worker. The user closes the dialog while it runs.
    h.tap(&format!("btn-profile-rename-{id}"));
    h.tap(&field);
    select_all(&mut h);
    h.type_text("stage");
    let workers = h.hold_workers();
    h.tap(&format!("btn-profile-rename-save-{id}"));
    h.tap("btn-settings-close");
    assert!(!h.has("dlg-settings"));

    // The user opens the dialog again and starts rename 2 of the same profile.
    open_profiles(&mut h);
    h.tap(&format!("btn-profile-rename-{id}"));
    assert!(h.has(&field), "rename 2 is open");
    h.tap(&field);
    select_all(&mut h);
    h.type_text("qa");

    // Rename 1 ends. Its result and a key press of the user arrive in the same frame.
    workers.open();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while h.leapp.workspace().profile_name(id) != Some("stage") {
        assert!(std::time::Instant::now() < deadline, "rename 1 did not end");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Give the task that sends the result the time to send it.
    std::thread::sleep(std::time::Duration::from_millis(200));
    h.rt.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Mods::default(),
    });
    h.frames(3);

    assert!(h.has(&field), "rename 2 stays open");
    assert_eq!(h.text_of(&field).as_deref(), Some("qax"), "the typed name");
    assert!(
        !h.is_disabled(&format!("btn-profile-rename-save-{id}")),
        "rename 2 is not saving"
    );
    assert!(!h.has("toast-error"), "rename 1 had no error");
}

#[test]
fn a_rename_that_must_wait_keeps_the_typed_name() {
    let (mut h, sid) = with_session_on_dev();
    let id = profile_id(&h.leapp.workspace(), "dev");
    // The start of the session waits in the secret store: the session is Pending.
    let gate = h.store.hold_sets();
    h.tap(&format!("status-{sid}"));
    h.settle(|ui| ui.workspace().session(sid).unwrap().status == SessionStatus::Pending);

    open_profiles(&mut h);
    h.tap(&format!("btn-profile-rename-{id}"));
    let field = format!("fld-profile-rename-{id}");
    h.tap(&field);
    select_all(&mut h);
    h.type_text("stage");
    h.tap(&format!("btn-profile-rename-save-{id}"));
    let err = format!("err-profile-rename-{id}");
    h.settle_with(|h| h.has(&err) || h.has("toast-error"));
    gate.open();

    assert!(h.has(&field), "the field stays open");
    assert_eq!(
        h.text_of(&field).as_deref(),
        Some("stage"),
        "the typed name"
    );
    assert_eq!(
        h.text_of(&err).as_deref(),
        Some("Another session with the same named profile is starting"),
        "the error shows under the field"
    );
    assert!(!h.is_disabled(&format!("btn-profile-rename-save-{id}")));
    assert_eq!(h.leapp.workspace().profile_name(id), Some("dev"));
}

// ---- F8 Task 5: theme, start at login, About ----

use leapp_core::ColorTheme;
use rune_kit::Kit;

/// Runs frames until the color change of a new theme has ended.
fn settle_theme(h: &mut AppHarness) {
    h.frames(60);
}

/// True if some element is filled with the page color of the kit `dark`.
fn page_fill(h: &AppHarness, dark: bool) -> bool {
    let page = Kit::neutral(dark).c.page;
    h.rt.elements().iter().any(|e| e.fill == page)
}

fn saved_settings(h: &AppHarness) -> serde_json::Value {
    let text = std::fs::read_to_string(h.home.path().join(".leapp-rs/workspace.json")).unwrap();
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["settings"].clone()
}

fn choose_theme(h: &mut AppHarness, name: &str) {
    h.tap("btn-settings");
    h.tap("tab-general");
    h.tap("sel-theme-value-trigger");
    h.tap(&format!("sel-theme-option-{name}"));
}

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

#[test]
fn theme_persists_and_switches_the_kit() {
    let mut h = AppHarness::new();
    h.rt.set_system_dark(false);
    settle_theme(&mut h);
    assert!(page_fill(&h, false) && !page_fill(&h, true));

    choose_theme(&mut h, "dark");
    settle_theme(&mut h);
    assert_eq!(saved_settings(&h)["color_theme"], "dark");
    assert!(page_fill(&h, true), "the dark kit shows");
    assert!(!page_fill(&h, false), "no light page is left");

    let mut h = h.reopen();
    h.rt.set_system_dark(false);
    settle_theme(&mut h);
    assert_eq!(h.leapp.workspace().settings.color_theme, ColorTheme::Dark);
    assert!(page_fill(&h, true), "still dark after a restart");

    // Light wins over a dark system.
    choose_theme(&mut h, "light");
    h.rt.set_system_dark(true);
    settle_theme(&mut h);
    assert!(page_fill(&h, false) && !page_fill(&h, true));
}

#[test]
fn theme_change_keeps_the_other_settings() {
    let mut h = AppHarness::new();
    h.leapp
        .set_column_visible(leapp_core::Column::Role, false)
        .unwrap();
    choose_theme(&mut h, "dark");
    let ws = h.leapp.workspace();
    assert_eq!(ws.settings.color_theme, ColorTheme::Dark);
    assert!(
        !ws.settings
            .visible_columns
            .contains(&leapp_core::Column::Role)
    );
}

#[test]
fn system_theme_follows_the_system() {
    let mut h = AppHarness::new();
    assert_eq!(h.leapp.workspace().settings.color_theme, ColorTheme::System);
    h.rt.set_system_dark(true);
    settle_theme(&mut h);
    assert!(page_fill(&h, true) && !page_fill(&h, false));
    h.rt.set_system_dark(false);
    settle_theme(&mut h);
    assert!(page_fill(&h, false) && !page_fill(&h, true));
}

/// Opens the General tab and waits until the first read of the login item has ended.
fn open_general(h: &mut AppHarness) {
    h.tap("btn-settings");
    h.tap("tab-general");
    h.settle(|ui| !ui.login_item_busy());
}

/// Taps the login box and waits until the request ends.
fn tap_login_box(h: &mut AppHarness) {
    h.tap("chk-start-at-login");
    h.settle(|ui| !ui.login_item_busy());
}

#[test]
fn start_at_login_is_off_by_default_and_toggles() {
    let mut h = AppHarness::new();
    let item = h.recorders.login_item.clone();
    open_general(&mut h);
    assert!(h.has("chk-start-at-login"));
    assert!(!checked(&h, "chk-start-at-login"));
    assert!(!item.enabled_now());

    tap_login_box(&mut h);
    assert!(item.enabled_now());
    assert!(checked(&h, "chk-start-at-login"));
    assert!(!h.has("err-start-at-login"));

    tap_login_box(&mut h);
    assert!(!item.enabled_now());
    assert!(!checked(&h, "chk-start-at-login"));

    item.fail_next_set("not allowed from this build");
    tap_login_box(&mut h);
    assert!(!item.enabled_now());
    assert!(
        !checked(&h, "chk-start-at-login"),
        "the box shows the system state"
    );
    assert!(h.shows("err-start-at-login", "not allowed from this build"));
}

#[test]
fn start_at_login_shows_the_system_state_when_the_dialog_opens() {
    let mut h = AppHarness::new();
    h.recorders.login_item.set_now(true);
    open_general(&mut h);
    assert!(checked(&h, "chk-start-at-login"));
}

#[test]
fn start_at_login_that_needs_approval_says_where_to_allow_it() {
    let mut h = AppHarness::new();
    h.recorders.login_item.needs_approval_next();
    open_general(&mut h);
    tap_login_box(&mut h);
    assert!(h.shows(
        "err-start-at-login",
        "Allow Leapp RS in System Settings \u{2192} Login Items"
    ));
}

#[test]
fn a_tap_on_the_login_box_reads_the_system_again() {
    let mut h = AppHarness::new();
    open_general(&mut h);
    assert!(!checked(&h, "chk-start-at-login"));
    // The user turns it on in System Settings while the dialog is open.
    h.recorders.login_item.set_now(true);
    tap_login_box(&mut h);
    assert!(
        !h.recorders.login_item.enabled_now(),
        "the tap turns the real state off, not on again"
    );
    assert!(!checked(&h, "chk-start-at-login"));
}

#[test]
fn the_login_item_never_blocks_the_ui_thread() {
    let mut h = AppHarness::new();
    open_general(&mut h);
    let release = h.recorders.login_item.hold_next_set();
    h.tap("chk-start-at-login");
    // The change waits in its worker. The UI goes on and shows no error.
    h.frames(10);
    assert!(h.rt.state.login_item_busy());
    assert!(!checked(&h, "chk-start-at-login"));
    assert!(!h.has("err-start-at-login"));
    // A tap while it runs does nothing.
    h.tap("chk-start-at-login");
    release.send(()).unwrap();
    h.settle(|ui| !ui.login_item_busy());
    assert!(checked(&h, "chk-start-at-login"));
    assert!(h.recorders.login_item.enabled_now());
}

#[test]
fn a_login_launch_never_shows_the_window() {
    let mut h = AppHarness::new();
    // A real run starts without a window.
    h.recorders.window.start_windowless();
    h.bridge.send(Msg::Launched { at_login: true });
    h.frames(5);
    assert_eq!(h.recorders.window.shows(), 0, "the window never showed");
    assert!(!h.recorders.window.visible());
    // The menu bar still opens it.
    h.tap_tray(TrayAction::Open);
    assert_eq!(h.recorders.window.shows(), 1);
    assert!(h.recorders.window.visible());
}

#[test]
fn a_normal_launch_opens_the_window_also_with_start_at_login_on() {
    let mut h = AppHarness::new();
    h.recorders.login_item.set_now(true);
    h.recorders.window.start_windowless();
    h.bridge.send(Msg::Launched { at_login: false });
    h.frames(5);
    assert_eq!(h.recorders.window.shows(), 1);
    assert!(
        h.recorders.window.visible(),
        "the setting alone does not keep the window closed"
    );
}

#[test]
fn about_shows_version_and_opens_logs() {
    let mut h = AppHarness::new();
    h.tap("btn-settings");
    h.tap("tab-about");
    assert_eq!(
        h.text_of("txt-version").as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    h.tap("btn-open-logs");
    let logs = h.home.path().join(".leapp-rs/logs");
    assert_eq!(h.opener.dirs(), vec![logs.clone()]);
    assert!(h.opener.urls().is_empty(), "no URL opens");
    assert!(logs.is_dir(), "the folder exists before it is opened");
}

#[test]
fn settings_has_no_proxy_or_f7_fields() {
    let mut h = AppHarness::new();
    h.tap("btn-settings");
    for tab in ["tab-general", "tab-profiles", "tab-about"] {
        h.tap(tab);
        for e in h.rt.elements() {
            let key = e.key.unwrap_or_default().to_lowercase();
            for word in ["proxy", "terminal", "console", "ssm"] {
                assert!(!key.contains(word), "{tab}: key {key:?} has {word:?}");
            }
        }
    }
}
