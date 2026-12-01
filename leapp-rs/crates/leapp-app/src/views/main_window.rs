//! The main window: a sidebar on the left; a toolbar and the session table on the right
//! (spec 14.1).

use leapp_core::{Column, Session, SessionFilter, SessionKind, SessionStatus, Workspace};
use rune::{Color, El, Icon, ScrollSpec, col, el, hairline, icon, oklch, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Spinner, TextInput};

use super::row_menu::MENU_BUTTON_WIDTH;
use super::sidebar::SIDEBAR_WIDTH;

use crate::Ui;

const TOOLBAR_HEIGHT: f32 = 52.0;
const SEARCH_WIDTH: f32 = 240.0;
const ROW_HEIGHT: f32 = 56.0;
const ROLE_WIDTH: f32 = 150.0;
const PROVIDER_WIDTH: f32 = 150.0;
const PROFILE_WIDTH: f32 = 160.0;
const REGION_WIDTH: f32 = 120.0;
const STATUS_WIDTH: f32 = 40.0;
/// The Session column grows with the window but never gets narrower than this.
const SESSION_MIN_WIDTH: f32 = 160.0;
const TABLE_PADDING_X: f32 = 16.0;

/// The narrowest window that shows every table column at its width.
pub(crate) const MIN_WINDOW_WIDTH: f32 = SIDEBAR_WIDTH
    + 2.0 * TABLE_PADDING_X
    + SESSION_MIN_WIDTH
    + ROLE_WIDTH
    + PROVIDER_WIDTH
    + PROFILE_WIDTH
    + REGION_WIDTH
    + MENU_BUTTON_WIDTH
    + STATUS_WIDTH;

/// The (+) of the toolbar: a circle with a plus in it.
static PLUS_CIRCLE: Icon = Icon {
    name: "leapp-plus-circle",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6.5" stroke="currentColor"/><path d="M8 5V11M5 8H11" stroke="currentColor" stroke-linecap="round"/>"#,
};

/// The ⟳ of the toolbar: two arrows in a circle.
static SYNC: Icon = Icon {
    name: "leapp-sync",
    view: 16.0,
    body: r#"<path d="M13.5 8A5.5 5.5 0 0 1 3.6 11.3M2.5 8A5.5 5.5 0 0 1 12.4 4.7" stroke="currentColor" stroke-linecap="round"/><path d="M12.6 2V4.9H9.7M3.4 14V11.1H6.3" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// The pin beside the name of a pinned session: a pushpin.
static PIN: Icon = Icon {
    name: "leapp-pin",
    view: 16.0,
    body: r#"<path d="M9.5 2L14 6.5L12 7L10.5 9.5L10.5 12L4 5.5L6.5 5.5L9 4Z" stroke="currentColor" stroke-linejoin="round"/><path d="M6.5 9.5L2.5 13.5" stroke="currentColor" stroke-linecap="round"/>"#,
};

/// Leapp's IAM User chip colour.
fn orange() -> Color {
    oklch(0.75, 0.17, 60.0)
}

/// Leapp's region chip colour.
fn grey() -> Color {
    oklch(0.55, 0.0, 0.0)
}

/// The main window. Row menus go to `layer`.
pub(crate) fn view(s: &Ui, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut main = col()
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .fill(k.c.bg_base)
        .child(toolbar(s, k, layer))
        .child(hairline(k.c.border_muted));
    let shown = sorted(&s.filter, &s.ws);
    main = if s.ws.sessions.is_empty() {
        main.child(empty_state(k))
    } else if shown.is_empty() {
        main.child(filter_empty(k))
    } else {
        main.child(table(s, &shown, k, layer))
    };
    if let Some(message) = &s.error {
        main = main.child(error_toast(message, k));
    }
    if let Some(bar) = super::status_bar::view(s, k) {
        main = main.child(bar);
    }
    row()
        .w_full()
        .h_full()
        .fill(k.c.page)
        .child(super::sidebar::view(s, k, layer, TOOLBAR_HEIGHT))
        .child(main)
}

fn toolbar(s: &Ui, k: &Kit, layer: &mut Vec<El>) -> El {
    let create = IconButton::new(&PLUS_CIRCLE)
        .variant(IconButtonVariant::Ghost)
        .label("Add session")
        .on_press(super::type_chooser::open)
        .build(k)
        .key("btn-create");
    let settings = IconButton::new(&super::settings_dialog::GEAR)
        .variant(IconButtonVariant::Ghost)
        .label("Settings")
        .on_press(super::settings_dialog::open)
        .build(k)
        .key("btn-settings");
    // Syncs the online integrations (F45-D14). Disabled while no integration is online.
    let sync = IconButton::new(&SYNC)
        .variant(IconButtonVariant::Ghost)
        .label("Sync integrations")
        .disabled(!s.can_sync_all())
        .on_press(|s: &mut Ui| s.sync_all())
        .build(k)
        .key("btn-sync-all");
    // Esc clears the search text; with no text it goes on to the rest of the window.
    let search = TextInput::new(s.search())
        .placeholder("Search sessions…")
        .label("Search sessions")
        .width(Some(SEARCH_WIDTH))
        .on_edit(|s: &mut Ui| s.search_mut())
        .on_change(|s: &mut Ui, _tx: &mut rune::Tx| s.search_edited())
        .on_key(|s: &mut Ui, ev: &rune::KeyEvent, _tx: &mut rune::Tx| {
            let clears = ev.key == rune::Key::Escape && !s.search().text.is_empty();
            if clears {
                s.clear_search();
            }
            clears
        })
        .build(k)
        .key("fld-search");
    row()
        .w_full()
        .h(TOOLBAR_HEIGHT)
        .px(16.0)
        .gap(4.0)
        .center_y()
        .child(create)
        .child(sync)
        .child(search)
        .child(super::filter_menu::build(s, k, layer))
        .child(el().grow(1.0))
        .child(settings)
}

fn empty_state(k: &Kit) -> El {
    col()
        .key("empty-state")
        .grow(1.0)
        .w_full()
        .center()
        .gap(12.0)
        .child(
            text("No sessions yet")
                .font(k.ty.ui_medium)
                .color(k.c.text_muted),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Add session")
                        .on_press(super::type_chooser::open)
                        .build(k)
                        .key("btn-empty-add-session"),
                )
                .child(
                    Button::new("Add AWS SSO integration")
                        .variant(ButtonVariant::Outline)
                        .on_press(super::integration_dialog::open)
                        .build(k)
                        .key("btn-empty-add-integration"),
                ),
        )
}

/// The sessions that the filter lets through: active sessions first, then the others. Each
/// group in name order.
pub(crate) fn sorted<'a>(filter: &SessionFilter, ws: &'a Workspace) -> Vec<&'a Session> {
    let mut sessions = filter.shown(ws);
    sessions.sort_by(|a, b| {
        let not_active = |s: &Session| s.status != SessionStatus::Active;
        (not_active(a), &a.name).cmp(&(not_active(b), &b.name))
    });
    sessions
}

/// The table body when the filter hides every session.
fn filter_empty(k: &Kit) -> El {
    col()
        .grow(1.0)
        .w_full()
        .center()
        .gap(12.0)
        .child(
            text("No sessions match the filter")
                .key("filter-empty")
                .font(k.ty.ui_medium)
                .color(k.c.text_muted),
        )
        .child(
            Button::new("Clear filter")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut Ui| s.set_filter(SessionFilter::default()))
                .build(k)
                .key("btn-clear-filter"),
        )
}

fn table(s: &Ui, shown: &[&Session], k: &Kit, layer: &mut Vec<El>) -> El {
    let ws = &s.ws;
    let columns = &ws.settings.visible_columns;
    let mut header = row().w_full().h(44.0).px(TABLE_PADDING_X).center_y();
    for column in Column::ALL.into_iter().filter(|c| columns.contains(c)) {
        header = header.child(match column {
            Column::Session => header_cell("hdr-session", "Session", k)
                .grow(1.0)
                .min_w(SESSION_MIN_WIDTH),
            Column::Role => header_cell("hdr-role", "Role", k).w(ROLE_WIDTH),
            Column::Provider => header_cell("hdr-provider", "Provider", k).w(PROVIDER_WIDTH),
            Column::NamedProfile => header_cell("hdr-profile", "Named Profile", k).w(PROFILE_WIDTH),
            Column::Region => header_cell("hdr-region", "Region", k).w(REGION_WIDTH),
        });
    }
    let header = header
        .child(el().w(MENU_BUTTON_WIDTH))
        .child(el().w(STATUS_WIDTH));
    let mut rows = col().w_full();
    for session in shown {
        let menu = super::row_menu::build(s, session, k, layer);
        rows = rows.child(session_row(
            ws,
            session,
            s.selected() == Some(session.id),
            menu,
            k,
        ));
    }
    col()
        .key("table")
        .role("grid")
        .focusable(true)
        .on_key(|s: &mut Ui, ev: &rune::KeyEvent, tx: &mut rune::Tx| {
            // Only the table itself: a control inside it (the `⋯` button) keeps its keys.
            if tx.focused() != Some("table") || ev.mods != rune::Mods::default() {
                return false;
            }
            match ev.key {
                rune::Key::Down => {
                    s.move_selection(true);
                    true
                }
                rune::Key::Up => {
                    s.move_selection(false);
                    true
                }
                rune::Key::Enter => {
                    s.toggle_selected();
                    true
                }
                _ => false,
            }
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(header)
        .child(hairline(k.c.border_muted))
        .child(
            rows.scroll(ScrollSpec {
                stick_bottom: false,
            })
            .grow(1.0)
            .min_h(0.0),
        )
}

fn header_cell(key: &str, title: &str, k: &Kit) -> El {
    text(title.to_string())
        .key(key)
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .truncate()
}

/// One row. `menu` is the row's `⋯` button.
fn session_row(ws: &Workspace, s: &Session, selected: bool, menu: El, k: &Kit) -> El {
    let id = s.id;
    let profile = ws.profile_name(s.profile_id).unwrap_or_default();
    let name = text(s.name.clone())
        .key(format!("cell-name-{id}"))
        .font(k.ty.ui)
        .color(k.c.text_base)
        .truncate();
    let pin = ws.is_pinned(id).then(|| {
        icon(&PIN, 14.0)
            .key(format!("pin-{id}"))
            .label("Pinned")
            .color(k.c.text_muted)
    });
    let provider = chip(
        format!("cell-provider-{id}"),
        provider_label(&s.kind),
        provider_color(&s.kind),
        10.0,
        k,
    );
    let region = chip(
        format!("cell-region-{id}"),
        &s.region.to_uppercase(),
        grey(),
        k.radius.sm,
        k,
    );
    let mut line = row()
        .key(format!("row-{id}"))
        .role("row")
        .focus_selected(selected)
        .fill(if selected {
            k.c.layer_02
        } else {
            Color::TRANSPARENT
        })
        .on_press_tx(move |s: &mut Ui, tx: &mut rune::Tx| {
            s.select(id);
            tx.focus("table", false);
        })
        .on_double_press(move |s: &mut Ui| s.toggle(id))
        .on_secondary_press(move |s: &mut Ui, p, _| s.open_menu(id, Some(p)))
        .w_full()
        .h(ROW_HEIGHT)
        .px(TABLE_PADDING_X)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted);
    let columns = &ws.settings.visible_columns;
    for column in Column::ALL.into_iter().filter(|c| columns.contains(c)) {
        line = line.child(match column {
            Column::Session => row()
                .grow(1.0)
                .min_w(SESSION_MIN_WIDTH)
                .center_y()
                .gap(6.0)
                .child(name.clone())
                .children(pin.clone()),
            Column::Role => row().w(ROLE_WIDTH).children(s.role_name().map(|role| {
                text(role.to_string())
                    .key(format!("cell-role-{id}"))
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .truncate()
            })),
            Column::Provider => row().w(PROVIDER_WIDTH).child(provider.clone()),
            Column::NamedProfile => row().w(PROFILE_WIDTH).child(
                text(profile.to_string())
                    .key(format!("cell-profile-{id}"))
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .truncate(),
            ),
            Column::Region => row().w(REGION_WIDTH).child(region.clone()),
        });
    }
    line.child(row().w(MENU_BUTTON_WIDTH).center().child(menu))
        .child(
            row()
                .w(STATUS_WIDTH)
                .justify_end()
                .child(status(id, s.status, k)),
        )
}

fn provider_label(kind: &SessionKind) -> &'static str {
    match kind {
        SessionKind::IamUser { .. } => "IAM User",
        SessionKind::IamRoleChained { .. } => "IAM Role Chained",
        SessionKind::SsoRole { .. } => "AWS Single Sign-On",
    }
}

/// Leapp's chip colour of each provider: IAM User orange, IAM Role Chained purple, AWS Single
/// Sign-On red.
fn provider_color(kind: &SessionKind) -> Color {
    match kind {
        SessionKind::IamUser { .. } => orange(),
        SessionKind::IamRoleChained { .. } => super::chained_dialog::purple(),
        SessionKind::SsoRole { .. } => oklch(0.6, 0.2, 25.0),
    }
}

/// A small coloured label. The key is on the text, so tests read the text by the key.
fn chip(key: String, label: &str, fill: Color, radius: f32, k: &Kit) -> El {
    row()
        .h(22.0)
        .px(8.0)
        .center_y()
        .radius(radius)
        .fill(fill)
        .child(
            text(label.to_string())
                .key(key)
                .font(k.ty.small_medium)
                .color(k.c.white),
        )
}

/// Grey dot (inactive), spinner (pending) or orange dot (active). The label says the status.
fn status(id: leapp_core::SessionId, status: SessionStatus, k: &Kit) -> El {
    let (label, inner) = match status {
        SessionStatus::Inactive => ("inactive", dot(k.c.layer_03)),
        SessionStatus::Pending => ("pending", Spinner::new().size(12.0).build(k)),
        SessionStatus::Active => ("active", dot(orange())),
    };
    row()
        .key(format!("status-{id}"))
        .role("status")
        .label(label)
        .on_press(move |s: &mut Ui| s.toggle(id))
        .size(12.0, 12.0)
        .center()
        .child(inner)
}

fn dot(fill: Color) -> El {
    el().size(12.0, 12.0).radius(6.0).fill(fill)
}

fn error_toast(message: &str, k: &Kit) -> El {
    row()
        .key("toast-error")
        .role("alert")
        .w_full()
        .px(16.0)
        .py(10.0)
        .center_y()
        .fill(k.c.danger.bg)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.danger.border)
        .child(
            text(message.to_string())
                .font(k.ty.ui)
                .color(k.c.danger.fg)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text("Close")
                .key("toast-error-close")
                .role("button")
                .font(k.ty.ui_medium)
                .color(k.c.danger.fg)
                .on_press(|s: &mut Ui| s.clear_error()),
        )
}
