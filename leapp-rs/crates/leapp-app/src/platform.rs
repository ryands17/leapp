//! The OS seams of the app: the window, the menu bar icon and the notifications. The real ones are in `mac`; the
//! recording ones serve tests and headless runs, so they never touch a real window or tray.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::notify::{Notifier, RecordingNotifier};
use crate::tray::TrayMenu;

#[cfg(target_os = "macos")]
pub mod mac;

/// Shows and hides the main window.
pub trait WindowControl: Send + Sync {
    /// Shows the window, makes the Dock icon visible and focuses the window.
    fn show(&self);
    /// Hides the window and the Dock icon.
    fn hide(&self);
    fn is_visible(&self) -> bool;
}

/// The menu bar icon.
pub trait TrayHost: Send + Sync {
    /// Creates the icon. It runs once, on the UI thread, with the event loop running.
    fn start(&self) {}
    /// Replaces the menu (and the filled or outline icon). Call it on the UI thread.
    fn set_menu(&self, menu: &TrayMenu);
}

/// The OS seams that `Ui` uses.
#[derive(Clone)]
pub struct Platform {
    pub window: Arc<dyn WindowControl>,
    pub tray: Arc<dyn TrayHost>,
    pub notifier: Arc<dyn Notifier>,
}

/// The recording fakes behind a [`Platform::recording`].
pub struct Recorders {
    pub window: Arc<RecordingWindow>,
    pub tray: Arc<RecordingTray>,
    pub notifier: Arc<RecordingNotifier>,
}

impl Platform {
    /// A platform whose window, tray and notifier only record what they were asked.
    pub fn recording() -> (Platform, Recorders) {
        let window = Arc::new(RecordingWindow::default());
        let tray = Arc::new(RecordingTray::default());
        let notifier = Arc::new(RecordingNotifier::default());
        let platform = Platform {
            window: window.clone(),
            tray: tray.clone(),
            notifier: notifier.clone(),
        };
        (
            platform,
            Recorders {
                window,
                tray,
                notifier,
            },
        )
    }
}

/// A window that is only a flag. It starts visible.
pub struct RecordingWindow {
    visible: AtomicBool,
}

impl Default for RecordingWindow {
    fn default() -> Self {
        RecordingWindow {
            visible: AtomicBool::new(true),
        }
    }
}

impl RecordingWindow {
    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::SeqCst)
    }
}

impl WindowControl for RecordingWindow {
    fn show(&self) {
        self.visible.store(true, Ordering::SeqCst);
    }

    fn hide(&self) {
        self.visible.store(false, Ordering::SeqCst);
    }

    fn is_visible(&self) -> bool {
        self.visible()
    }
}

/// A tray that keeps the last menu it got.
#[derive(Default)]
pub struct RecordingTray {
    menu: Mutex<Option<TrayMenu>>,
}

impl RecordingTray {
    pub fn last_menu(&self) -> Option<TrayMenu> {
        self.menu.lock().unwrap().clone()
    }
}

impl TrayHost for RecordingTray {
    fn set_menu(&self, menu: &TrayMenu) {
        *self.menu.lock().unwrap() = Some(menu.clone());
    }
}
