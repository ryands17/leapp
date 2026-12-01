//! The sidebar of the main window (spec 14.1, 14.2): "All Sessions", then the AWS SSO
//! integrations, each with its online dot and its `⋯` menu. A tap on an item sets the filter of
//! the table.

use leapp_core::{Integration, Nav, Segment, SessionFilter};
use rune::{Color, El, Icon, col, el, oklch, row, text};
use rune_kit::{IconButton, IconButtonVariant, Kit};

use crate::Ui;

pub(crate) const SIDEBAR_WIDTH: f32 = 220.0;

/// The `⊕` beside `Integrations`: a circle with a plus in it.
static PLUS_CIRCLE: Icon = Icon {
    name: "leapp-sidebar-plus-circle",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6.5" stroke="currentColor"/><path d="M8 5V11M5 8H11" stroke="currentColor" stroke-linecap="round"/>"#,
};

/// The dot of an online integration.
fn green() -> Color {
    oklch(0.7, 0.17, 145.0)
}

/// The sidebar. Its integration menus go to `layer`.
pub(crate) fn view(s: &Ui, k: &Kit, layer: &mut Vec<El>, top: f32) -> El {
    let nav = s.filter().nav(&s.ws);
    let all_sessions = nav_item(k, nav == Some(Nav::All))
        .key("nav-all-sessions")
        .role("button")
        .label("All Sessions")
        .px(10.0)
        .on_press(|s: &mut Ui| s.set_filter(SessionFilter::default()))
        .child(text("All Sessions").font(k.ty.ui).color(k.c.text_base));
    let pinned = nav_item(k, nav == Some(Nav::Pinned))
        .key("nav-pinned")
        .role("button")
        .label("Pinned")
        .px(10.0)
        .on_press(|s: &mut Ui| s.set_filter(SessionFilter::only_pinned()))
        .child(text("Pinned").font(k.ty.ui).color(k.c.text_base));
    let add = IconButton::new(&PLUS_CIRCLE)
        .variant(IconButtonVariant::Ghost)
        .label("Add AWS SSO integration")
        .on_press(super::integration_dialog::open)
        .build(k)
        .key("btn-add-integration");
    let header = row()
        .h(32.0)
        .pl(10.0)
        .pt(16.0)
        .center_y()
        .child(
            text("Integrations")
                .key("nav-integrations")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        )
        .child(el().grow(1.0))
        .child(add);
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
        .child(pinned);
    if !s.ws.segments.is_empty() {
        sidebar = sidebar.child(
            row().h(32.0).pl(10.0).pt(16.0).center_y().child(
                text("Segments")
                    .key("nav-segments")
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            ),
        );
        for (i, segment) in s.ws.segments.iter().enumerate() {
            sidebar = sidebar.child(segment_item(
                s,
                i,
                segment,
                nav == Some(Nav::Segment(i)),
                k,
                layer,
            ));
        }
    }
    sidebar = sidebar.child(header);
    for integration in &s.ws.integrations {
        let selected = nav == Some(Nav::Integration(integration.id));
        sidebar = sidebar.child(integration_item(s, integration, selected, k, layer));
    }
    sidebar
}

/// A row of the sidebar. The selected one has the `layer_02` fill.
fn nav_item(k: &Kit, selected: bool) -> El {
    let item = row().h(32.0).center_y().radius(k.radius.md);
    if selected {
        item.fill(k.c.layer_02)
    } else {
        item
    }
}

/// Whether the integration is online now, and the label of its dot (spec 14.2):
/// `online, expires in N hours` (N rounded down, at least 1; `1 hour` for 1), else `offline`.
/// Online has the rule of a sync (`Integration::is_online`).
fn dot_state(s: &Ui, integration: &Integration) -> (bool, String) {
    let now = s.leapp.now();
    let hours = integration
        .access_token_expiration
        .filter(|_| integration.is_online(now))
        .map(|e| e.duration_since(now).as_secs() / 3600);
    let label = match hours {
        None => "offline".to_string(),
        Some(..=1) => "online, expires in 1 hour".to_string(),
        Some(n) => format!("online, expires in {n} hours"),
    };
    (hours.is_some(), label)
}

/// One integration: its dot, keyed `dot-integration-<id>`; its alias, keyed
/// `nav-integration-<id>`, which sets the filter; and its `⋯` menu.
fn integration_item(
    s: &Ui,
    integration: &Integration,
    selected: bool,
    k: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let id = integration.id;
    let (online, label) = dot_state(s, integration);
    let dot = el()
        .key(format!("dot-integration-{id}"))
        .role("status")
        .label(label)
        .size(8.0, 8.0)
        .radius(4.0)
        .fill(if online { green() } else { k.c.layer_03 });
    let alias = row()
        .key(format!("nav-integration-{id}"))
        .role("button")
        .label(integration.alias.as_str())
        .on_press(move |s: &mut Ui| s.set_filter(SessionFilter::only_integration(id)))
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .child(
            text(integration.alias.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .truncate(),
        );
    nav_item(k, selected)
        .pl(10.0)
        .gap(8.0)
        .child(dot)
        .child(alias)
        .child(super::integration_menu::build(s, integration, k, layer))
}

/// One segment: its name, keyed `nav-segment-<index>`, which sets the filter to the segment's;
/// and its `⋯` menu.
fn segment_item(
    s: &Ui,
    index: usize,
    segment: &Segment,
    selected: bool,
    k: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let filter = segment.filter.clone();
    let name = row()
        .key(format!("nav-segment-{index}"))
        .role("button")
        .label(segment.name.as_str())
        .on_press(move |s: &mut Ui| s.set_filter(filter.clone()))
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .child(
            text(segment.name.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .truncate(),
        );
    nav_item(k, selected)
        .pl(10.0)
        .child(name)
        .child(super::segment_dialog::menu(s, index, k, layer))
}
