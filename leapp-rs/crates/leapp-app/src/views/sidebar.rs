//! The sidebar of the main window (spec 14.1, 14.2): "All Sessions", then the AWS SSO
//! integrations, each with its `⋯` menu.

use leapp_core::Integration;
use rune::{El, col, row, text};
use rune_kit::{IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement};

use super::row_menu::ELLIPSIS;
use crate::Ui;

pub(crate) const SIDEBAR_WIDTH: f32 = 220.0;

/// The sidebar. Its integration menus go to `layer`.
pub(crate) fn view(s: &Ui, k: &Kit, layer: &mut Vec<El>, top: f32) -> El {
    let all_sessions = row()
        .key("nav-all-sessions")
        .role("button")
        .label("All Sessions")
        .h(32.0)
        .px(10.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .child(text("All Sessions").font(k.ty.ui).color(k.c.text_base));
    let header = row().h(32.0).px(10.0).pt(16.0).center_y().child(
        text("Integrations")
            .key("nav-integrations")
            .font(k.ty.ui)
            .color(k.c.text_muted),
    );
    let mut sidebar = col()
        .key("sidebar")
        .w(SIDEBAR_WIDTH)
        .h_full()
        .pt(top)
        .px(10.0)
        .gap(4.0)
        .fill(k.c.layer_01)
        .border_sides([0.0, 1.0, 0.0, 0.0], k.c.border_muted)
        .child(all_sessions)
        .child(header);
    for integration in &s.ws.integrations {
        sidebar = sidebar.child(integration_item(s, integration, k, layer));
    }
    sidebar
}

/// One integration: its alias, keyed `nav-integration-<id>`, and its `⋯` button, keyed
/// `integration-menu-<id>`, which opens the menu keyed `imenu-<id>`.
fn integration_item(s: &Ui, integration: &Integration, k: &Kit, layer: &mut Vec<El>) -> El {
    let id = integration.id;
    let alias = row()
        .key(format!("nav-integration-{id}"))
        .role("button")
        .label(integration.alias.as_str())
        .grow(1.0)
        .min_w(0.0)
        .child(
            text(integration.alias.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .truncate(),
        );
    let button = IconButton::new(&ELLIPSIS)
        .variant(IconButtonVariant::Ghost)
        .label("Integration actions")
        .on_press(move |s: &mut Ui| s.open_integration_menu(id))
        .build(k)
        .key(format!("integration-menu-{id}"));
    let open = s.integration_menu() == Some(id);
    let mut menu = Menu::new(format!("imenu-{id}"))
        .trigger(button)
        .open(open)
        .placement(Placement::BottomStart)
        .on_close(|s: &mut Ui| s.close_integration_menu());
    if open {
        // "Log in and sync" while offline; "Sync" while the token is valid (spec 14.2).
        let label = if integration.is_online(s.leapp.now()) {
            "Sync"
        } else {
            "Log in and sync"
        };
        menu = menu.item(MenuItem::new(label).on_select(move |s: &mut Ui| {
            s.close_integration_menu();
            s.sync_integration(id);
        }));
    }
    row()
        .h(32.0)
        .pl(10.0)
        .center_y()
        .gap(4.0)
        .child(alias)
        .child(menu.build(k, layer))
}
