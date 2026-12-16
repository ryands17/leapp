//! The OS seams of the app: the window, the menu bar icon and the notifications. The real ones are in `mac`; the
//! recording ones serve tests and headless runs, so they never touch a real window or tray.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// The app started without a window and stays so (a login launch): keeps the Dock icon off.
    fn start_closed(&self);
    fn is_visible(&self) -> bool;
}

/// The menu bar icon.
pub trait TrayHost: Send + Sync {
    /// Creates the icon. It runs once, on the UI thread, with the event loop running.
    fn start(&self) {}
    /// Replaces the menu (and the filled or outline icon). Call it on the UI thread.
    fn set_menu(&self, menu: &TrayMenu);
}

/// What the system says about the login item of the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LoginStatus {
    /// Not registered (or the system does not know the app).
    #[default]
    Off,
    /// Registered: the system starts the app at login.
    On,
    /// Registered, but the user must allow it in System Settings, Login Items.
    NeedsApproval,
}

/// The login item of the app: whether macOS starts it at login. The system holds the value, so a
/// change in System Settings shows in the app; `workspace.json` does not store it.
///
/// Both calls can block (ServiceManagement), so the UI calls them only off the UI thread. The
/// error text is for the user.
pub trait LoginItem: Send + Sync {
    /// The status now, read from the system each time.
    fn status(&self) -> Result<LoginStatus, String>;
    /// Turns the login item on or off, and returns the status after.
    fn set_enabled(&self, on: bool) -> Result<LoginStatus, String>;
}

/// The OS seams that `Ui` uses.
#[derive(Clone)]
pub struct Platform {
    pub window: Arc<dyn WindowControl>,
    pub tray: Arc<dyn TrayHost>,
    pub notifier: Arc<dyn Notifier>,
    pub login_item: Arc<dyn LoginItem>,
}

/// The recording fakes behind a [`Platform::recording`].
pub struct Recorders {
    pub window: Arc<RecordingWindow>,
    pub tray: Arc<RecordingTray>,
    pub notifier: Arc<RecordingNotifier>,
    pub login_item: Arc<RecordingLoginItem>,
}

impl Platform {
    /// A platform whose window, tray and notifier only record what they were asked.
    pub fn recording() -> (Platform, Recorders) {
        let window = Arc::new(RecordingWindow::default());
        let tray = Arc::new(RecordingTray::default());
        let notifier = Arc::new(RecordingNotifier::default());
        let login_item = Arc::new(RecordingLoginItem::default());
        let platform = Platform {
            window: window.clone(),
            tray: tray.clone(),
            notifier: notifier.clone(),
            login_item: login_item.clone(),
        };
        (
            platform,
            Recorders {
                window,
                tray,
                notifier,
                login_item,
            },
        )
    }
}

/// A window that is only a flag, and a count of the `show` calls. It starts visible, as the
/// window of a headless run does.
pub struct RecordingWindow {
    visible: AtomicBool,
    shows: AtomicUsize,
    /// Runs inside each `hide` call, so a test can look at other state at that moment.
    on_hide: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Default for RecordingWindow {
    fn default() -> Self {
        RecordingWindow {
            visible: AtomicBool::new(true),
            shows: AtomicUsize::new(0),
            on_hide: Mutex::new(None),
        }
    }
}

impl RecordingWindow {
    /// Runs `hook` inside each later `hide` call, before the window turns invisible. A test
    /// reads state in it (for example the credentials file) to learn what happened before the
    /// hide.
    pub fn on_hide(&self, hook: impl Fn() + Send + Sync + 'static) {
        *self.on_hide.lock().unwrap() = Some(Box::new(hook));
    }

    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::SeqCst)
    }

    /// How many times the app asked to show the window.
    pub fn shows(&self) -> usize {
        self.shows.load(Ordering::SeqCst)
    }

    /// Makes this window like the one of a real run before AppKit finishes launching: not made
    /// yet. It is no `show` call.
    pub fn start_windowless(&self) {
        self.visible.store(false, Ordering::SeqCst);
    }
}

impl WindowControl for RecordingWindow {
    fn show(&self) {
        self.shows.fetch_add(1, Ordering::SeqCst);
        self.visible.store(true, Ordering::SeqCst);
    }

    fn hide(&self) {
        if let Some(hook) = self.on_hide.lock().unwrap().as_ref() {
            hook();
        }
        self.visible.store(false, Ordering::SeqCst);
    }

    fn start_closed(&self) {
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

/// A login item that is only a flag. A test can make the next `set_enabled` fail, ask for
/// approval, or wait.
#[derive(Default)]
pub struct RecordingLoginItem {
    state: Mutex<LoginState>,
}

#[derive(Default)]
struct LoginState {
    status: LoginStatus,
    fail_next: Option<String>,
    needs_approval_next: bool,
    hold_next: Option<std::sync::mpsc::Receiver<()>>,
}

impl RecordingLoginItem {
    /// The status, as the system would report it.
    pub fn status_now(&self) -> LoginStatus {
        self.state.lock().unwrap().status
    }

    /// True if the flag is on.
    pub fn enabled_now(&self) -> bool {
        self.status_now() == LoginStatus::On
    }

    /// Sets the flag as if the user did it in System Settings.
    pub fn set_now(&self, on: bool) {
        self.state.lock().unwrap().status = if on {
            LoginStatus::On
        } else {
            LoginStatus::Off
        };
    }

    /// The next `set_enabled` fails with `message` and leaves the flag as it is.
    pub fn fail_next_set(&self, message: &str) {
        self.state.lock().unwrap().fail_next = Some(message.to_string());
    }

    /// The next `set_enabled(true)` leaves the status at `NeedsApproval`.
    pub fn needs_approval_next(&self) {
        self.state.lock().unwrap().needs_approval_next = true;
    }

    /// The next `set_enabled` waits until the returned sender sends (or drops), for at most
    /// 3 s. It runs off the UI thread, so the UI must go on while it waits.
    pub fn hold_next_set(&self) -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.state.lock().unwrap().hold_next = Some(rx);
        tx
    }
}

impl LoginItem for RecordingLoginItem {
    fn status(&self) -> Result<LoginStatus, String> {
        Ok(self.status_now())
    }

    fn set_enabled(&self, on: bool) -> Result<LoginStatus, String> {
        let hold = self.state.lock().unwrap().hold_next.take();
        if let Some(rx) = hold {
            // A timeout (or a drop of the sender) ends the wait. The 3 s keep a test that calls
            // this on the UI thread from hanging.
            let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
        }
        let mut state = self.state.lock().unwrap();
        if let Some(message) = state.fail_next.take() {
            return Err(message);
        }
        state.status = if !on {
            LoginStatus::Off
        } else if std::mem::take(&mut state.needs_approval_next) {
            LoginStatus::NeedsApproval
        } else {
            LoginStatus::On
        };
        Ok(state.status)
    }
}
