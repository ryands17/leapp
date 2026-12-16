//! The menu of the menu bar icon: a plain model that the real tray draws and tests read.

use std::collections::HashSet;

use leapp_core::{Session, SessionFilter, SessionId, SessionStatus, Workspace};

/// What a click on a menu item asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayAction {
    /// Show the main window.
    Open,
    /// Show the main window with the Settings dialog.
    Settings,
    /// Clean up and quit the app.
    Quit,
    /// Start or stop the session.
    Session(SessionId),
}

/// One item of the tray menu.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayItem {
    Action {
        id: String,
        label: String,
        action: TrayAction,
        enabled: bool,
    },
    Separator,
    Submenu {
        id: String,
        label: String,
        items: Vec<TrayItem>,
    },
}

/// The whole tray menu.
#[derive(Clone, Debug, PartialEq)]
pub struct TrayMenu {
    pub items: Vec<TrayItem>,
    /// True when the icon is the filled one.
    pub active: bool,
}

fn action(id: &str, label: &str, action: TrayAction) -> TrayItem {
    TrayItem::Action {
        id: id.to_string(),
        label: label.to_string(),
        action,
        enabled: true,
    }
}

fn session_item(ws: &Workspace, s: &Session) -> TrayItem {
    let dot = if s.status == SessionStatus::Active {
        '●'
    } else {
        '○'
    };
    let profile = ws.profile_name(s.profile_id).unwrap_or_default();
    TrayItem::Action {
        id: format!("tray-session-{}", s.id),
        label: format!("{dot} {} ({profile})", s.name),
        action: TrayAction::Session(s.id),
        enabled: s.status != SessionStatus::Pending,
    }
}

fn by_name(mut sessions: Vec<&Session>) -> Vec<&Session> {
    sessions.sort_by_cached_key(|s| s.name.to_lowercase());
    sessions
}

fn items_of(ws: &Workspace, sessions: Vec<&Session>) -> Vec<TrayItem> {
    by_name(sessions)
        .into_iter()
        .map(|s| session_item(ws, s))
        .collect()
}

/// Adds `group` and a separator after it. An empty group adds nothing.
fn push_group(items: &mut Vec<TrayItem>, group: Vec<TrayItem>) {
    if !group.is_empty() {
        items.extend(group);
        items.push(TrayItem::Separator);
    }
}

/// The tray menu for the workspace `ws` (design 4.1).
pub fn build_menu(ws: &Workspace) -> TrayMenu {
    let mut items = Vec::new();
    let active = ws
        .sessions
        .iter()
        .filter(|s| s.status == SessionStatus::Active)
        .collect();
    push_group(&mut items, items_of(ws, active));
    let pinned = ws
        .sessions
        .iter()
        .filter(|s| s.status != SessionStatus::Active && ws.pinned.contains(&s.id))
        .collect();
    push_group(&mut items, items_of(ws, pinned));

    // The sessions of an integration are the ones its sidebar filter shows (the SSO sessions
    // and the chained sessions below them); the rest have no integration.
    let mut integrations: Vec<_> = ws.integrations.iter().collect();
    integrations.sort_by_cached_key(|i| i.alias.to_lowercase());
    let mut in_integration = HashSet::new();
    let mut all: Vec<TrayItem> = Vec::new();
    for integration in integrations {
        let shown = SessionFilter::only_integration(integration.id).shown(ws);
        in_integration.extend(shown.iter().map(|s| s.id));
        all.push(TrayItem::Submenu {
            id: format!("tray-integration-{}", integration.id),
            label: integration.alias.clone(),
            items: items_of(ws, shown),
        });
    }
    let rest = ws
        .sessions
        .iter()
        .filter(|s| !in_integration.contains(&s.id))
        .collect();
    all.extend(items_of(ws, rest));
    push_group(
        &mut items,
        if all.is_empty() {
            Vec::new()
        } else {
            vec![TrayItem::Submenu {
                id: "tray-all".to_string(),
                label: "All Sessions".to_string(),
                items: all,
            }]
        },
    );

    items.push(action("tray-open", "Open Leapp RS", TrayAction::Open));
    items.push(action("tray-settings", "Settings…", TrayAction::Settings));
    items.push(action("tray-quit", "Quit Leapp RS", TrayAction::Quit));
    TrayMenu {
        items,
        active: ws
            .sessions
            .iter()
            .any(|s| s.status == SessionStatus::Active),
    }
}
