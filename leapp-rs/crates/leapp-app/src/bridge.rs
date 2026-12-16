//! Messages from background tasks to the UI thread.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use leapp_core::{DeviceCode, Error, IntegrationId, Prompter, SyncReport};
use rune::Waker;
use tokio::sync::oneshot;

/// A message for the UI. `poll` reads it on the next frame.
#[derive(Debug)]
pub enum Msg {
    /// A click on the menu bar icon's menu.
    Tray(crate::tray::TrayAction),
    /// AppKit finished launching a run that began without a window. `poll` opens the window,
    /// unless the system started the app as a login item: then the window stays closed and the
    /// app stays in the menu bar until the user opens it.
    Launched { at_login: bool },
    /// A read or change of the login item ended (it runs off the UI thread). The error text is
    /// for the user.
    LoginItemDone(Result<crate::platform::LoginStatus, String>),
    /// The workspace changed. Read it again.
    Refreshed,
    /// An operation failed. The text is for the user.
    Failed(String),
    /// Core asks if it can overwrite the user's named profile. Send the answer on `reply`.
    ConfirmOverwrite {
        profile: String,
        reply: oneshot::Sender<bool>,
    },
    /// The start of session `id` that the UI asked for ended. `error` is for the user.
    StartDone {
        id: leapp_core::SessionId,
        error: Option<String>,
    },
    /// The create or save of the session form ended. `poll` closes the form, or shows the error
    /// in it.
    FormDone(Result<(), leapp_core::Error>),
    /// The rename of a named profile that the Settings dialog sent with `token` ended.
    RenameDone {
        token: u64,
        result: Result<(), leapp_core::Error>,
    },
    /// The change of region or named profile that a change dialog sent with `token` ended.
    ChangeDone {
        token: u64,
        result: Result<(), leapp_core::Error>,
    },
    /// The create of the IAM Role Chained form that it sent with `token` ended.
    ChainedDone {
        token: u64,
        result: Result<(), leapp_core::Error>,
    },
    /// Core asks for the MFA code of the session named `session`. Send the code, or `None` to
    /// cancel, on `reply`.
    AskMfa {
        session: String,
        reply: oneshot::Sender<Option<String>>,
    },
    /// Core shows the device code of an AWS SSO login. The question has the number `token`. The
    /// user cancels with a send on `reply`; a drop of `reply` also ends the question.
    DeviceCode {
        token: u64,
        code: DeviceCode,
        reply: oneshot::Sender<()>,
    },
    /// The login of the device-code question `token` ended. `poll` removes the question.
    DeviceCodeClosed { token: u64 },
    /// The create or edit of the integration form that it sent with `token` ended.
    IntegrationDone {
        token: u64,
        result: Result<(), Error>,
    },
    /// The "Set region for all sessions…" save that its dialog sent with `token` ended.
    SetRegionDone {
        token: u64,
        result: Result<(), Error>,
    },
    /// The sync of the integration `alias` got the roles of `done` of its `total` accounts.
    SyncProgress {
        alias: String,
        done: usize,
        total: usize,
    },
    /// A sync of the integrations `ids` ended: one tap of a sync (the toolbar or the
    /// integration menu). `results` has the result of each synced integration, with its
    /// alias, in sync order. An integration of `ids` with no result was not synced (it went
    /// offline before its turn).
    SyncDone {
        ids: Vec<IntegrationId>,
        results: Vec<(String, Result<SyncReport, Error>)>,
    },
}

/// A channel from any thread to the UI thread. Clones share the same channel and waker.
#[derive(Clone)]
pub struct Bridge {
    tx: Sender<Msg>,
    rx: Arc<Mutex<Receiver<Msg>>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl Bridge {
    pub fn new() -> Bridge {
        let (tx, rx) = mpsc::channel();
        Bridge {
            tx,
            rx: Arc::new(Mutex::new(rx)),
            waker: Arc::new(Mutex::new(None)),
        }
    }

    /// Queues `m` and wakes the UI thread, if a waker is set.
    pub fn send(&self, m: Msg) {
        // The receiver lives in every clone, so this send cannot fail while `self` exists.
        let _ = self.tx.send(m);
        let waker = self.waker.lock().unwrap().clone();
        if let Some(wake) = waker {
            wake();
        }
    }

    /// Sets the function that wakes the UI thread, then calls it one time. Messages sent before
    /// this call had no waker, so this wake makes `poll` read them.
    pub(crate) fn set_waker(&self, waker: Waker) {
        *self.waker.lock().unwrap() = Some(waker.clone());
        // Call it outside the lock.
        waker();
    }

    /// All queued messages, oldest first.
    pub(crate) fn drain(&self) -> Vec<Msg> {
        self.rx.lock().unwrap().try_iter().collect()
    }
}

impl Default for Bridge {
    fn default() -> Self {
        Bridge::new()
    }
}

/// A [`Prompter`] that asks the user through the UI.
pub struct UiPrompter {
    bridge: Bridge,
    /// The number of the next device-code question.
    next_token: AtomicU64,
}

impl UiPrompter {
    pub fn new(bridge: Bridge) -> Self {
        UiPrompter {
            bridge,
            next_token: AtomicU64::new(0),
        }
    }
}

/// Sends [`Msg::DeviceCodeClosed`] when it drops: when the question ends for any cause (a
/// cancel, or core drops the question because the login ended).
struct CloseOnDrop {
    bridge: Bridge,
    token: u64,
}

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.bridge
            .send(Msg::DeviceCodeClosed { token: self.token });
    }
}

#[async_trait]
impl Prompter for UiPrompter {
    /// Sends [`Msg::ConfirmOverwrite`] and waits for the answer. No answer (the UI dropped the
    /// question) means no.
    async fn confirm_profile_overwrite(&self, profile: &str) -> bool {
        let (reply, answer) = oneshot::channel();
        self.bridge.send(Msg::ConfirmOverwrite {
            profile: profile.to_string(),
            reply,
        });
        answer.await.unwrap_or(false)
    }

    /// Sends [`Msg::AskMfa`] and waits for the code. No answer (the UI dropped the question)
    /// means cancel.
    async fn ask_mfa_code(&self, session_name: &str) -> Option<String> {
        let (reply, answer) = oneshot::channel();
        self.bridge.send(Msg::AskMfa {
            session: session_name.to_string(),
            reply,
        });
        answer.await.ok().flatten()
    }

    /// Sends [`Msg::DeviceCode`] and waits until the user cancels or the UI drops the question.
    /// When this future ends or core drops it, the guard sends [`Msg::DeviceCodeClosed`], so the
    /// dialog closes (F45-D8).
    async fn show_device_code(&self, code: &DeviceCode) {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        let _close = CloseOnDrop {
            bridge: self.bridge.clone(),
            token,
        };
        self.bridge.send(Msg::DeviceCode {
            token,
            code: code.clone(),
            reply,
        });
        // A cancel sends `()`; a dropped reply gives an error. Both end the question.
        let _ = answer.await;
    }
}
