//! The real window control and menu bar icon for macOS.
//!
//! The icon is a `tray-icon` `TrayIcon`. It is not `Send`, so it lives in a thread-local of the
//! UI thread: `start` (called from `setup`, with Rune's event loop running) creates it, and
//! `set_menu` (called on the UI thread) updates it. Menu clicks come back on the same thread
//! through muda's event handler, which sends `Msg::Tray` on the bridge.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rune::AppHandle;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::{LoginItem, LoginStatus, TrayHost, WindowControl};
use crate::notify::{Note, Notifier};
use crate::tray::{TrayAction, TrayItem, TrayMenu};
use crate::{Bridge, Msg, Ui};

const FILLED_PNG: &[u8] = include_bytes!("../../assets/tray-filled.png");
const OUTLINE_PNG: &[u8] = include_bytes!("../../assets/tray-outline.png");

/// The main window through Rune's `AppHandle`.
pub struct MacWindow {
    handle: AppHandle<Ui>,
}

impl MacWindow {
    pub fn new(handle: AppHandle<Ui>) -> MacWindow {
        MacWindow { handle }
    }
}

impl WindowControl for MacWindow {
    fn show(&self) {
        self.handle.set_dock_icon(true);
        self.handle.open();
    }

    fn hide(&self) {
        self.handle.hide();
        self.handle.set_dock_icon(false);
    }

    fn start_closed(&self) {
        self.handle.set_dock_icon(false);
    }

    fn is_visible(&self) -> bool {
        self.handle.is_visible()
    }
}

thread_local! {
    /// The status item. Only the UI thread has one.
    static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
}

fn icon(png_bytes: &[u8]) -> Icon {
    let decoder = png::Decoder::new(png_bytes);
    let mut reader = decoder.read_info().expect("the tray PNG is valid");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("the tray PNG decodes");
    buf.truncate(info.buffer_size());
    Icon::from_rgba(buf, info.width, info.height).expect("the tray icon is RGBA")
}

fn add_items(
    items: &[TrayItem],
    add: &mut dyn FnMut(&dyn tray_icon::menu::IsMenuItem),
    actions: &mut HashMap<String, TrayAction>,
) {
    for item in items {
        match item {
            TrayItem::Action {
                id,
                label,
                action,
                enabled,
            } => {
                actions.insert(id.clone(), action.clone());
                add(&MenuItem::with_id(id.as_str(), label, *enabled, None));
            }
            TrayItem::Separator => add(&PredefinedMenuItem::separator()),
            TrayItem::Submenu { id, label, items } => {
                let sub = Submenu::with_id(id.as_str(), label, true);
                add_items(
                    items,
                    &mut |i| {
                        // A failed append only leaves one item out of the menu.
                        let _ = sub.append(i);
                    },
                    actions,
                );
                add(&sub);
            }
        }
    }
}

/// The menu bar icon.
pub struct MacTray {
    bridge: Bridge,
    /// The last menu from `set_menu`. `start` draws it.
    pending: Mutex<Option<TrayMenu>>,
    /// The last menu that `apply` drew. An equal menu is not drawn again: a redraw would close a
    /// menu that the user has open.
    drawn: Mutex<Option<TrayMenu>>,
    /// The action of each item id, read by the click handler.
    actions: Arc<Mutex<HashMap<String, TrayAction>>>,
}

impl MacTray {
    pub fn new(bridge: Bridge) -> MacTray {
        MacTray {
            bridge,
            pending: Mutex::new(None),
            drawn: Mutex::new(None),
            actions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Draws `menu` on the icon of this thread, if there is one.
    fn apply(&self, menu: &TrayMenu) {
        // Before `start` (or off the UI thread) there is no icon, and a native menu must not be
        // made off the main thread.
        if TRAY.with(|t| t.borrow().is_none()) {
            return;
        }
        let native = Menu::new();
        let mut actions = HashMap::new();
        add_items(
            &menu.items,
            &mut |i| {
                // A failed append only leaves one item out of the menu.
                let _ = native.append(i);
            },
            &mut actions,
        );
        *self.actions.lock().unwrap() = actions;
        *self.drawn.lock().unwrap() = Some(menu.clone());
        TRAY.with(|t| {
            if let Some(tray) = t.borrow().as_ref() {
                tray.set_menu(Some(Box::new(native)));
                let png = if menu.active { FILLED_PNG } else { OUTLINE_PNG };
                // A failed icon change keeps the old icon.
                let _ = tray.set_icon_with_as_template(Some(icon(png)), true);
            }
        });
    }
}

impl TrayHost for MacTray {
    fn start(&self) {
        let actions = self.actions.clone();
        let bridge = self.bridge.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = actions.lock().unwrap().get(&event.id.0).cloned();
            if let Some(action) = action {
                bridge.send(Msg::Tray(action));
            }
        }));
        match TrayIconBuilder::new()
            .with_icon(icon(OUTLINE_PNG))
            .with_icon_as_template(true)
            .with_tooltip("Leapp RS")
            .build()
        {
            Ok(tray) => TRAY.with(|t| *t.borrow_mut() = Some(tray)),
            Err(e) => eprintln!("leapp-app: no menu bar icon: {e}"),
        }
        let menu = self.pending.lock().unwrap().clone();
        if let Some(menu) = menu {
            self.apply(&menu);
        }
    }

    fn set_menu(&self, menu: &TrayMenu) {
        *self.pending.lock().unwrap() = Some(menu.clone());
        if self.drawn.lock().unwrap().as_ref() == Some(menu) {
            return;
        }
        self.apply(menu);
    }
}

/// Notifications through `rune-notify` (UNUserNotificationCenter). They are silent. Only a
/// bundled app can post: from `cargo run` there is no bundle, so a post only writes a line to
/// stderr. A click on a notification sends `Msg::Tray(TrayAction::Open)`.
pub struct MacNotifier {
    next_id: AtomicU64,
}

impl MacNotifier {
    pub fn new(bridge: Bridge) -> MacNotifier {
        // At launch, so that a click that started the app arrives too. The handler runs on any
        // thread; the bridge wakes the UI.
        rune_notify::on_click(move |_click| bridge.send(Msg::Tray(TrayAction::Open)));
        MacNotifier {
            next_id: AtomicU64::new(1),
        }
    }
}

impl Notifier for MacNotifier {
    fn post(&self, note: &Note) {
        if !rune_notify::available() {
            // Task 6 moves this to `tracing` at warn.
            eprintln!("leapp-app: notifications need the app bundle; not posted");
            return;
        }
        let id = format!("leapp-rs-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let posted =
            rune_notify::post(&rune_notify::Notification::new(id, &note.title).body(&note.body));
        if !posted {
            eprintln!("leapp-app: the system refused a notification");
        }
    }
}

/// The login item through `SMAppService.mainAppService` (macOS 13 and later). It works only from
/// an app bundle: from `cargo run` the calls fail, and the error text goes to the Settings dialog.
/// The calls can block, so the UI runs them on a worker thread; each runs in its own autorelease
/// pool, as a worker thread has none.
#[derive(Default)]
pub struct MacLoginItem;

impl MacLoginItem {
    pub fn new() -> MacLoginItem {
        MacLoginItem
    }
}

fn read_status() -> Result<LoginStatus, String> {
    use objc2_service_management::{SMAppService, SMAppServiceStatus};
    // SAFETY: `mainAppService` and `status` have no preconditions.
    let status = unsafe { SMAppService::mainAppService().status() };
    match status {
        SMAppServiceStatus::NotRegistered | SMAppServiceStatus::NotFound => Ok(LoginStatus::Off),
        SMAppServiceStatus::Enabled => Ok(LoginStatus::On),
        SMAppServiceStatus::RequiresApproval => Ok(LoginStatus::NeedsApproval),
        _ => Err("macOS gave an unknown login item status".to_string()),
    }
}

fn change(on: bool) -> Result<LoginStatus, String> {
    use objc2_service_management::SMAppService;
    // SAFETY: `mainAppService` has no preconditions.
    let service = unsafe { SMAppService::mainAppService() };
    let now = read_status()?;
    // Register only an app that is not registered; unregister one that is (also one that waits
    // for approval).
    if on && now == LoginStatus::Off {
        // SAFETY: a synchronous call with no preconditions.
        unsafe { service.registerAndReturnError() }
            .map_err(|e| e.localizedDescription().to_string())?;
    } else if !on && now != LoginStatus::Off {
        // SAFETY: as above.
        unsafe { service.unregisterAndReturnError() }
            .map_err(|e| e.localizedDescription().to_string())?;
    }
    read_status()
}

impl LoginItem for MacLoginItem {
    fn status(&self) -> Result<LoginStatus, String> {
        objc2::rc::autoreleasepool(|_| read_status())
    }

    fn set_enabled(&self, on: bool) -> Result<LoginStatus, String> {
        objc2::rc::autoreleasepool(|_| change(on))
    }
}

const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");

/// Whether macOS started the app as a login item. It is valid only while AppKit finishes
/// launching, inside the open-application Apple event.
fn launched_as_login_item() -> bool {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        return false;
    };
    // SAFETY: `eventID` and `paramDescriptorForKeyword:` take and return four-character codes and
    // an optional descriptor, as declared here.
    let (event_id, data): (u32, Option<Retained<NSAppleEventDescriptor>>) = unsafe {
        (
            msg_send![&*event, eventID],
            msg_send![&*event, paramDescriptorForKeyword: PROP_DATA],
        )
    };
    event_id == OPEN_APPLICATION
        && data.is_some_and(|data| data.enumCodeValue() == LAUNCHED_AS_LOGIN_ITEM)
}

/// Asks AppKit for a call when it has finished launching. The call sends `Msg::Launched`, which
/// says if macOS started the app as a login item. The app starts without a window, so `poll`
/// opens it for a normal launch and never makes it for a login launch. Call this before the event
/// loop runs: the Apple event is valid only during that notification.
pub fn observe_login_launch(bridge: Bridge) {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSString};

    let name = NSString::from_str("NSApplicationDidFinishLaunchingNotification");
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        bridge.send(Msg::Launched {
            at_login: launched_as_login_item(),
        });
    });
    // SAFETY: the block is `Send` (a `Bridge` is) and runs on the posting thread, the main one;
    // the center retains it. The observer lives for the whole run, so it is never removed.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(&name),
            None,
            None,
            &block,
        )
    };
    std::mem::forget(observer);
}
