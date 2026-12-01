//! The column selector of the filter menu (F6 task 5).

mod common;

use common::{AppHarness, iam_user};
use leapp_core::{Column, SessionId};

/// The space between a chip and its text.
const CHIP_PADDING: f32 = 8.0;

fn one() -> (AppHarness, SessionId) {
    let (mut h, id) =
        AppHarness::with_setup(|leapp| leapp.create_iam_user(iam_user("a", "a")).unwrap());
    h.frames(2);
    (h, id)
}

fn toggle(h: &mut AppHarness, column: &str) {
    let key = format!("chk-column-{column}");
    if !h.has(&key) {
        h.tap("btn-filter");
    }
    h.tap(&key);
}

#[test]
fn the_menu_has_a_box_for_each_column_but_session() {
    let (mut h, _) = one();
    h.tap("btn-filter");
    assert_eq!(
        h.keys_with_prefix("chk-column-"),
        vec![
            "chk-column-role",
            "chk-column-provider",
            "chk-column-named_profile",
            "chk-column-region"
        ]
    );
    assert!(h.has_text("Columns"));
}

#[test]
fn hide_the_role_column() {
    let (mut h, id) = one();
    assert!(h.has("hdr-role"));

    toggle(&mut h, "role");
    h.settle(|ui| {
        !ui.workspace()
            .settings
            .visible_columns
            .contains(&Column::Role)
    });
    assert!(!h.has("hdr-role"));
    assert!(h.keys_with_prefix("cell-role-").is_empty());
    assert!(h.has("hdr-provider"));
    assert!(h.has(&format!("cell-provider-{id}")));
    assert!(
        !h.leapp
            .workspace()
            .settings
            .visible_columns
            .contains(&Column::Role)
    );

    let mut h = h.reopen();
    h.frames(2);
    assert!(!h.has("hdr-role"));

    toggle(&mut h, "role");
    h.settle(|ui| {
        ui.workspace()
            .settings
            .visible_columns
            .contains(&Column::Role)
    });
    assert!(h.has("hdr-role"));
}

#[test]
fn hiding_a_column_keeps_the_other_cells_in_line() {
    let (mut h, id) = one();
    toggle(&mut h, "region");
    h.settle(|ui| {
        !ui.workspace()
            .settings
            .visible_columns
            .contains(&Column::Region)
    });
    h.frames(30);
    assert!(!h.has("hdr-region"));
    assert!(!h.has(&format!("cell-region-{id}")));
    assert_eq!(
        h.rect("hdr-provider")[0],
        h.rect(&format!("cell-provider-{id}"))[0] - CHIP_PADDING
    );
    // The Session column takes the freed width: with Region hidden, Provider sits further right.
    let narrow_x = h.rect("hdr-provider")[0];
    toggle(&mut h, "region");
    h.settle(|ui| {
        ui.workspace()
            .settings
            .visible_columns
            .contains(&Column::Region)
    });
    h.frames(30);
    assert!(h.rect("hdr-provider")[0] < narrow_x - 100.0);
    assert!(h.rect("hdr-region")[0] > h.rect("hdr-provider")[0]);
}

#[test]
fn hiding_a_column_keeps_the_default_region_setting() {
    let (mut h, _) = one();
    let mut settings = h.leapp.workspace().settings.clone();
    settings.default_region = "us-west-2".into();
    h.leapp.update_settings(settings).unwrap();
    h.frames(2);
    toggle(&mut h, "role");
    h.settle(|ui| {
        !ui.workspace()
            .settings
            .visible_columns
            .contains(&Column::Role)
    });
    assert_eq!(h.leapp.workspace().settings.default_region, "us-west-2");
}
