//! The menu of the menu bar icon: a plain model that the real tray draws and tests read.

use leapp_core::{SessionId, Workspace};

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

/// The tray menu for the workspace `ws`.
pub fn build_menu(_ws: &Workspace) -> TrayMenu {
    TrayMenu {
        items: vec![
            action("tray-open", "Open Leapp RS", TrayAction::Open),
            action("tray-settings", "Settings…", TrayAction::Settings),
            action("tray-quit", "Quit Leapp RS", TrayAction::Quit),
        ],
        active: false,
    }
}
