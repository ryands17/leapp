//! The Leapp RS desktop UI: state, view and the bridge to `leapp-core`.

mod bridge;
pub mod logging;
pub mod notify;
pub mod platform;
mod refresh;
pub mod tray;
mod views;

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use leapp_core::{
    DeviceCode, IntegrationId, Leapp, Nav, NewIamUser, SessionFilter, SessionId, SessionKind,
    SessionStatus, Workspace,
};
use rune::{AppSpec, Cx, El, PointerPress, TextEdit, Tx, Waker};
use rune_kit::{Kit, root};
use tokio::sync::oneshot;

pub use bridge::{Bridge, Msg, UiPrompter};
use platform::Platform;
pub use refresh::spawn_refresh_loop;
use tray::TrayAction;
pub use views::chained_dialog::ChainedForm;
pub use views::create_dialog::{CreateForm, FormMode};

/// A question from core that waits for the user's answer. Dropping it without an answer means
/// no (overwrite) or cancel (MFA and device code).
enum Question {
    /// Can core overwrite the user's named profile?
    Overwrite {
        profile: String,
        reply: oneshot::Sender<bool>,
    },
    /// The MFA code for the session `session` (its name). `None` cancels.
    Mfa {
        session: String,
        reply: oneshot::Sender<Option<String>>,
    },
    /// The device code of an AWS SSO login, with the number `token` of the question. A send on
    /// `reply` cancels the login. Core removes the question when the login ends
    /// ([`Msg::DeviceCodeClosed`]).
    DeviceCode {
        token: u64,
        code: DeviceCode,
        reply: oneshot::Sender<()>,
    },
}

/// The open row menu: of which session, and where a right-click opened it (`None`: under its
/// `⋯` button).
#[derive(Clone, Copy)]
pub(crate) struct RowMenu {
    pub(crate) id: SessionId,
    pub(crate) at: Option<PointerPress>,
}

/// The open question "delete this session?".
pub(crate) struct DeleteAsk {
    pub(crate) id: SessionId,
    pub(crate) name: String,
    /// How many chained sessions below it, at any depth, the delete also deletes.
    pub(crate) chained: usize,
    /// When the confirm was first polled; `None` before that.
    since: Option<f64>,
    /// True [`CONFIRM_ARM_SECONDS`] after `since`: the buttons take answers.
    pub(crate) armed: bool,
}

/// True if `code`, without the spaces around it, is exactly 6 ASCII digits.
fn is_valid_mfa_code(code: &str) -> bool {
    let code = code.trim();
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

/// An empty, secure field for the MFA code. `TextEdit` wipes its buffers when it drops.
fn empty_mfa_code() -> TextEdit {
    TextEdit::default().secure()
}

/// How long the error toast stays, in seconds.
const TOAST_SECONDS: f64 = 8.0;

/// For how long, in seconds, a question ignores answers after it comes to the front.
/// The second click of a double-click on "Overwrite" must not answer the next question.
pub const CONFIRM_ARM_SECONDS: f64 = 0.5;

/// The state of the UI. The render thread owns it.
pub struct Ui {
    leapp: Arc<Leapp>,
    rt: tokio::runtime::Handle,
    bridge: Bridge,
    /// The window and the menu bar icon.
    platform: Platform,
    ws: Workspace,
    error: Option<String>,
    /// The clock of `poll` when the toast first showed. `None` until the next `poll`.
    error_since: Option<f64>,
    create: CreateForm,
    /// True while the type chooser of "Add session" is open.
    choosing_type: bool,
    /// The IAM Role Chained form.
    chained: ChainedForm,
    /// The add-integration form.
    integration: views::integration_dialog::IntegrationForm,
    /// The integration whose `⋯` menu in the sidebar is open, if any.
    integration_menu: Option<IntegrationId>,
    /// The filter of the table (search, pinned-only, providers, profiles, regions, integrations).
    /// Not saved: after a restart it is empty.
    filter: SessionFilter,
    /// True while the filter menu of the toolbar is open.
    filter_menu_open: bool,
    /// The search field. Its text is `filter.search`: `set_filter` and the edits keep them equal.
    search: TextEdit,
    /// The selected row. `sync_selection` clears it when the session is not in `shown_ids()`.
    selected: Option<SessionId>,
    /// The segment dialogs and menu.
    segment: views::segment_dialog::SegmentState,
    /// The open delete confirm of an integration, if any.
    delete_integration: Option<views::integration_menu::DeleteIntegrationAsk>,
    /// Questions from core, oldest first. A dialog shows the first one.
    questions: VecDeque<Question>,
    /// The clock of `poll` when the first question came to the front. `None` until the next
    /// `poll`.
    question_since: Option<f64>,
    /// True when the first question takes answers: [`CONFIRM_ARM_SECONDS`] after
    /// `question_since`.
    question_armed: bool,
    /// The field of the MFA dialog. Secure. A new MFA question at the front gets a new, empty one.
    mfa_code: TextEdit,
    /// Sessions whose start the UI asked for and that did not end yet. They show `Pending` even
    /// if a workspace read comes before core marks the start.
    starting: HashSet<SessionId>,
    /// The open row menu, if any.
    menu: Option<RowMenu>,
    /// The open delete confirm, if any.
    delete: Option<DeleteAsk>,
    /// The Change region and Change named profile dialogs.
    change: views::change_dialogs::ChangeState,
    /// The Settings dialog.
    settings: views::settings_dialog::SettingsState,
    /// The "Set region for all sessions…" dialog.
    set_region: views::set_region_dialog::SetRegionState,
    /// The integrations that a sync of the UI syncs now, or will sync in this run of the
    /// toolbar. A tap on a sync of one of them starts no second sync.
    syncing: HashSet<IntegrationId>,
    /// The line of the status bar.
    status: views::status_bar::StatusLine,
    /// The background refresh loop. `on_quit` stops it.
    refresh_loop: Option<tokio::task::AbortHandle>,
    /// True after `on_quit` ran the cleanup.
    shut_down: bool,
}

impl Ui {
    pub fn new(
        leapp: Arc<Leapp>,
        rt: tokio::runtime::Handle,
        bridge: Bridge,
        platform: Platform,
    ) -> Ui {
        let ws = leapp.workspace();
        platform.tray.set_menu(&tray::build_menu(&ws));
        Ui {
            leapp,
            rt,
            bridge,
            platform,
            ws,
            error: None,
            error_since: None,
            create: CreateForm::default(),
            choosing_type: false,
            chained: ChainedForm::default(),
            integration: Default::default(),
            integration_menu: None,
            filter: SessionFilter::default(),
            filter_menu_open: false,
            search: TextEdit::default(),
            selected: None,
            segment: Default::default(),
            delete_integration: None,
            questions: VecDeque::new(),
            question_since: None,
            question_armed: false,
            mfa_code: empty_mfa_code(),
            starting: HashSet::new(),
            menu: None,
            delete: None,
            change: Default::default(),
            settings: Default::default(),
            set_region: Default::default(),
            syncing: HashSet::new(),
            status: Default::default(),
            refresh_loop: None,
            shut_down: false,
        }
    }

    /// Gives the UI the refresh loop (from [`spawn_refresh_loop`]), so that `on_close` stops it.
    pub fn set_refresh_loop(&mut self, refresh_loop: tokio::task::AbortHandle) {
        self.refresh_loop = Some(refresh_loop);
    }

    /// The filter of the table.
    pub fn filter(&self) -> &SessionFilter {
        &self.filter
    }

    /// Replaces the filter. The search field shows the new search text.
    pub fn set_filter(&mut self, filter: SessionFilter) {
        if self.search.text != filter.search {
            self.search = TextEdit::new(filter.search.as_str());
        }
        self.filter = filter;
    }

    /// The ids of the rows of the table, top to bottom: the sessions that pass the filter, in
    /// the order of the table.
    pub fn shown_ids(&self) -> Vec<SessionId> {
        views::main_window::sorted(&self.filter, &self.ws)
            .iter()
            .map(|s| s.id)
            .collect()
    }

    /// The selected row, if any.
    pub fn selected(&self) -> Option<SessionId> {
        self.selected
    }

    /// Selects the row of `id`.
    pub(crate) fn select(&mut self, id: SessionId) {
        self.selected = Some(id);
    }

    /// Clears the selection when its session is not in `shown_ids()` (hidden by the filter or
    /// deleted). The one place that clears it. True if it cleared.
    fn sync_selection(&mut self) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        let gone = !self.shown_ids().contains(&id);
        if gone {
            self.selected = None;
        }
        gone
    }

    /// Down selects the next row and Up the previous one; both stop at the ends. With no
    /// selection, Down selects the first row and Up the last.
    pub(crate) fn move_selection(&mut self, down: bool) {
        self.sync_selection();
        let shown = self.shown_ids();
        let at = self
            .selected
            .and_then(|id| shown.iter().position(|&s| s == id));
        let next = match (at, down) {
            (None, true) => 0,
            (None, false) => shown.len().wrapping_sub(1),
            (Some(i), true) => (i + 1).min(shown.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.selected = shown.get(next).copied();
    }

    /// Enter: starts or stops the selected session. Nothing if none is selected.
    pub(crate) fn toggle_selected(&mut self) {
        self.sync_selection();
        if let Some(id) = self.selected {
            self.toggle(id);
        }
    }

    /// The search field.
    pub(crate) fn search(&self) -> &TextEdit {
        &self.search
    }

    pub(crate) fn search_mut(&mut self) -> &mut TextEdit {
        &mut self.search
    }

    /// True while any dialog is open. This is the same list of states that `view` uses to
    /// decide to draw a dialog.
    pub(crate) fn dialog_open(&self) -> bool {
        self.choosing_type
            || self.create.is_open()
            || self.chained.is_open()
            || self.integration.open
            || self.change.is_open()
            || self.set_region.is_open()
            || self.segment.is_open()
            || self.delete_ask().is_some()
            || self.delete_integration_ask().is_some()
            || self.settings.open
            || self.pending_confirm().is_some()
            || self.pending_mfa().is_some()
            || self.pending_device_code().is_some()
    }

    pub(crate) fn filter_menu_open(&self) -> bool {
        self.filter_menu_open
    }

    pub(crate) fn toggle_filter_menu(&mut self) {
        self.filter_menu_open = !self.filter_menu_open;
    }

    pub(crate) fn close_filter_menu(&mut self) {
        self.filter_menu_open = false;
    }

    /// The search text of the field is the search text of the filter.
    pub(crate) fn search_edited(&mut self) {
        self.filter.search = self.search.text.clone();
    }

    /// Esc in the search field clears the search text. The field keeps the focus.
    pub(crate) fn clear_search(&mut self) {
        self.filter.search.clear();
        self.search = TextEdit::default();
        self.search.focused = true;
    }

    /// The workspace as the UI shows it now.
    pub fn workspace(&self) -> &Workspace {
        &self.ws
    }

    /// The error the UI shows now, if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The Create IAM User dialog.
    pub fn create_form(&self) -> &CreateForm {
        &self.create
    }

    /// The IAM Role Chained form.
    pub fn chained_form(&self) -> &ChainedForm {
        &self.chained
    }

    /// Opens the form of the type of session `id` in edit mode, filled from the workspace: the
    /// IAM User form (its key fields stay empty) or the IAM Role Chained form. Ignored while a
    /// save of that form runs, if the session is gone, or for an SSO Role session.
    pub fn open_edit(&mut self, id: SessionId) {
        match self.ws.session(id).map(|s| &s.kind) {
            Some(SessionKind::IamUser { .. }) => views::create_dialog::open_edit(self, id),
            Some(SessionKind::IamRoleChained { .. }) => views::chained_dialog::open_edit(self, id),
            // A sync makes SSO Role sessions; they have no edit form.
            Some(SessionKind::SsoRole { .. }) | None => {}
        }
    }

    /// The profile of the overwrite question that the dialog shows now, if any.
    pub fn pending_confirm(&self) -> Option<&str> {
        match self.questions.front() {
            Some(Question::Overwrite { profile, .. }) => Some(profile),
            _ => None,
        }
    }

    /// The session name of the MFA question that the dialog shows now, if any.
    pub fn pending_mfa(&self) -> Option<&str> {
        match self.questions.front() {
            Some(Question::Mfa { session, .. }) => Some(session),
            _ => None,
        }
    }

    /// The device code that the dialog shows now, if any.
    pub fn pending_device_code(&self) -> Option<&DeviceCode> {
        match self.questions.front() {
            Some(Question::DeviceCode { code, .. }) => Some(code),
            _ => None,
        }
    }

    /// True while a read or change of the login item runs off the UI thread.
    pub fn login_item_busy(&self) -> bool {
        self.settings.login_busy()
    }

    /// How many questions wait for an answer, the open one included.
    pub fn pending_question_count(&self) -> usize {
        self.questions.len()
    }

    /// True when the question in front takes answers.
    pub(crate) fn question_armed(&self) -> bool {
        self.question_armed
    }

    /// True when the MFA dialog can submit its code: armed, and the code is 6 digits.
    pub(crate) fn can_submit_mfa(&self) -> bool {
        self.question_armed && is_valid_mfa_code(&self.mfa_code.text)
    }

    /// Takes the question in front off the line. Later questions stay in line; the next one
    /// starts its own arming delay at the next `poll`.
    fn pop_question(&mut self) -> Option<Question> {
        let q = self.questions.pop_front()?;
        self.question_since = None;
        self.question_armed = false;
        Some(q)
    }

    /// Answers the overwrite question in front. Ignored if the front question is not an
    /// overwrite question, or if it is not armed: an answer in the first
    /// [`CONFIRM_ARM_SECONDS`] after it came to the front is ignored.
    pub(crate) fn answer_confirm(&mut self, yes: bool) {
        if !self.question_armed || self.pending_confirm().is_none() {
            return;
        }
        if let Some(Question::Overwrite { reply, .. }) = self.pop_question() {
            // The task of core can end before the answer: then nobody waits for it.
            let _ = reply.send(yes);
        }
    }

    /// Sends the code of the MFA dialog, trimmed. Ignored unless [`Ui::can_submit_mfa`].
    pub(crate) fn submit_mfa(&mut self) {
        if !self.can_submit_mfa() || self.pending_mfa().is_none() {
            return;
        }
        let code = self.mfa_code.text.trim().to_string();
        self.mfa_code = empty_mfa_code();
        if let Some(Question::Mfa { reply, .. }) = self.pop_question() {
            let _ = reply.send(Some(code));
        }
    }

    /// Cancels the MFA question in front. Ignored until it is armed.
    pub(crate) fn cancel_mfa(&mut self) {
        if !self.question_armed || self.pending_mfa().is_none() {
            return;
        }
        self.mfa_code = empty_mfa_code();
        if let Some(Question::Mfa { reply, .. }) = self.pop_question() {
            let _ = reply.send(None);
        }
    }

    pub(crate) fn mfa_code(&self) -> &TextEdit {
        &self.mfa_code
    }

    pub(crate) fn mfa_code_mut(&mut self) -> &mut TextEdit {
        &mut self.mfa_code
    }

    /// Shows `message` in the error toast. The toast hides after [`TOAST_SECONDS`].
    pub(crate) fn show_error(&mut self, message: String) {
        tracing::warn!(error = %message, "error shown in the toast");
        self.error = Some(message);
        self.error_since = None;
    }

    pub(crate) fn clear_error(&mut self) {
        self.error = None;
        self.error_since = None;
    }

    /// Starts an inactive session or stops an active one. A pending session stays as it is.
    /// A start shows `Pending` at once; core confirms it, or sets `Inactive` if the start fails.
    pub(crate) fn toggle(&mut self, id: SessionId) {
        let Some(status) = self.ws.session(id).map(|s| s.status) else {
            return;
        };
        match status {
            SessionStatus::Pending => {}
            SessionStatus::Inactive => {
                self.starting.insert(id);
                self.mark_starting();
                // The menu shows the session as pending (disabled) until the start ends.
                self.platform.tray.set_menu(&tray::build_menu(&self.ws));
                let leapp = self.leapp.clone();
                let bridge = self.bridge.clone();
                let task = self.rt.spawn(async move { leapp.start(id).await });
                // Always send `StartDone`, also if the task panics: else the row stays Pending.
                self.rt.spawn(async move {
                    let error = task_result(task, "start")
                        .await
                        .err()
                        .map(|e| e.to_string());
                    bridge.send(Msg::StartDone { id, error });
                });
            }
            SessionStatus::Active => {
                let leapp = self.leapp.clone();
                self.run(async move { leapp.stop(id).await });
            }
        }
    }

    /// Runs `f` on the tokio runtime, off the render thread. When it ends, the UI reads the
    /// workspace again; if it fails, the UI also shows the error.
    pub fn run<F>(&self, f: F)
    where
        F: Future<Output = leapp_core::Result<()>> + Send + 'static,
    {
        let bridge = self.bridge.clone();
        self.rt.spawn(async move {
            match f.await {
                Ok(()) => bridge.send(Msg::Refreshed),
                Err(e) => bridge.send(Msg::Failed(e.to_string())),
            }
        });
    }

    /// Shows every session in `starting` as `Pending`.
    fn mark_starting(&mut self) {
        for s in &mut self.ws.sessions {
            if self.starting.contains(&s.id) {
                s.status = SessionStatus::Pending;
            }
        }
    }

    pub(crate) fn row_menu(&self) -> Option<RowMenu> {
        self.menu
    }

    /// Opens the row menu of `id`, at `at` or under its `⋯` button.
    pub(crate) fn open_menu(&mut self, id: SessionId, at: Option<PointerPress>) {
        self.menu = Some(RowMenu { id, at });
    }

    pub(crate) fn close_menu(&mut self) {
        self.menu = None;
    }

    pub(crate) fn delete_ask(&self) -> Option<&DeleteAsk> {
        self.delete.as_ref()
    }

    /// Asks the user if session `id` can be deleted. Ignored if the session is gone.
    pub(crate) fn ask_delete(&mut self, id: SessionId) {
        if let Some(session) = self.ws.session(id) {
            self.delete = Some(DeleteAsk {
                id,
                name: session.name.clone(),
                chained: self.ws.descendants(id).len(),
                since: None,
                armed: false,
            });
        }
    }

    /// Answers the delete confirm. Yes deletes the session off the render thread; an error
    /// shows in the toast.
    /// Ignored until the confirm is armed: a fast double-click cannot delete.
    pub(crate) fn answer_delete(&mut self, yes: bool) {
        if !self.delete.as_ref().is_some_and(|d| d.armed) {
            return;
        }
        let Some(ask) = self.delete.take() else {
            return;
        };
        if yes {
            let leapp = self.leapp.clone();
            let id = ask.id;
            self.run(async move { leapp.delete_session(id).await });
        }
    }

    /// A question needs an answer: show the window if it is hidden (a tray click can start it).
    fn show_window_for_question(&self) {
        if !self.platform.window.is_visible() {
            self.platform.window.show();
        }
    }

    fn refresh(&mut self) {
        self.ws = self.leapp.workspace();
        // Mark the starting sessions first: the menu must show them as pending too.
        self.mark_starting();
        self.platform.tray.set_menu(&tray::build_menu(&self.ws));
        // A deleted integration shows all sessions again.
        if let Some(Nav::Integration(id)) = self.filter.nav(&self.ws)
            && self.ws.integration(id).is_none()
        {
            let search = self.filter.search.clone();
            self.set_filter(SessionFilter {
                search,
                ..SessionFilter::default()
            });
        }
    }
}

pub fn view(s: &Ui, cx: &mut Cx<Ui>) -> El {
    let dark = match s.ws.settings.color_theme {
        leapp_core::ColorTheme::System => cx.system_dark(),
        leapp_core::ColorTheme::Light => false,
        leapp_core::ColorTheme::Dark => true,
    };
    let k = Kit::neutral(dark);
    let mut layer = Vec::new();
    let main = views::main_window::view(s, &k, &mut layer);
    views::type_chooser::build(s, &k, &mut layer);
    views::create_dialog::build(s, &k, &mut layer);
    views::chained_dialog::build(s, &k, &mut layer);
    views::integration_dialog::build(s, &k, &mut layer);
    views::change_dialogs::build(s, &k, &mut layer);
    views::set_region_dialog::build(s, &k, &mut layer);
    views::segment_dialog::build(s, &k, &mut layer);
    views::segment_dialog::build_replace(s, &k, &mut layer);
    views::delete_dialog::build(s, &k, &mut layer);
    views::delete_dialog::build_integration(s, &k, &mut layer);
    views::settings_dialog::build(s, &k, &mut layer);
    views::overwrite_dialog::build(s, &k, &mut layer);
    views::mfa_dialog::build(s, &k, &mut layer);
    views::device_code_dialog::build(s, &k, &mut layer);
    root(main, layer)
}

/// The result of the core `task` of the operation `what` (such as `save`). A task that panics
/// or is cancelled gives the error "the <what> stopped unexpectedly; try again". The caller
/// sends the result to the UI, so that the UI never waits for a task that is gone.
pub(crate) async fn task_result<T>(
    task: tokio::task::JoinHandle<leapp_core::Result<T>>,
    what: &'static str,
) -> leapp_core::Result<T> {
    task.await.unwrap_or_else(|_| {
        Err(leapp_core::Error::Io(std::io::Error::other(format!(
            "the {what} stopped unexpectedly; try again"
        ))))
    })
}

/// Reads all bridge messages. True if the state changed.
pub fn poll(s: &mut Ui, t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    for m in s.bridge.drain() {
        changed = true;
        match m {
            Msg::Tray(action) => match action {
                TrayAction::Open => s.platform.window.show(),
                TrayAction::Settings => {
                    s.platform.window.show();
                    views::settings_dialog::open(s);
                }
                TrayAction::Quit => {
                    on_quit(s, tx);
                    tx.quit();
                }
                TrayAction::Session(id) => {
                    // The menu can be older than core: read the workspace again, so a gone
                    // session is ignored (`toggle` also ignores a pending one).
                    s.refresh();
                    s.toggle(id);
                }
            },
            Msg::Launched { at_login: true } => s.platform.window.start_closed(),
            Msg::Launched { at_login: false } => s.platform.window.show(),
            Msg::LoginItemDone(result) => views::settings_dialog::login_item_done(s, result),
            Msg::Refreshed => s.refresh(),
            Msg::Failed(message) => {
                s.show_error(message);
                s.refresh();
            }
            Msg::ConfirmOverwrite { profile, reply } => {
                s.show_window_for_question();
                s.questions
                    .push_back(Question::Overwrite { profile, reply });
            }
            Msg::AskMfa { session, reply } => {
                s.show_window_for_question();
                s.questions.push_back(Question::Mfa { session, reply });
            }
            Msg::DeviceCode { token, code, reply } => {
                s.show_window_for_question();
                s.questions
                    .push_back(Question::DeviceCode { token, code, reply });
            }
            Msg::DeviceCodeClosed { token } => s.close_device_code(token),
            Msg::IntegrationDone { token, result } => {
                views::integration_dialog::done(s, token, result);
                // The new integration shows in the sidebar.
                s.refresh();
            }
            Msg::SetRegionDone { token, result } => {
                views::set_region_dialog::done(s, token, result);
                // The rows show the new region; a failed restart keeps the change.
                s.refresh();
            }
            Msg::SyncProgress { alias, done, total } => s.status.progress(&alias, done, total),
            Msg::SyncDone { ids, results } => s.sync_done(&ids, results, t),
            Msg::StartDone { id, error } => {
                s.starting.remove(&id);
                if let Some(message) = error {
                    s.show_error(message);
                }
                s.refresh();
            }
            Msg::FormDone(result) => {
                views::create_dialog::done(s, result);
                // An edit can stop or start the session: show its real status.
                s.refresh();
            }
            Msg::ChainedDone { token, result } => {
                views::chained_dialog::done(s, token, result);
                // The new session shows in the table.
                s.refresh();
            }
            Msg::ChangeDone { token, result } => {
                views::change_dialogs::done(s, token, result);
                // The change can stop and start the session; a failed restart keeps the change.
                s.refresh();
            }
            Msg::RenameDone { token, result } => {
                views::settings_dialog::rename_done(s, token, result);
                // The rename can stop and start sessions, and their rows show the new name.
                s.refresh();
            }
        }
    }
    changed |= s.sync_selection();
    if !s.questions.is_empty() && !s.question_armed {
        let since = match s.question_since {
            Some(since) => since,
            None => {
                // The question just came to the front.
                s.question_since = Some(t);
                if s.pending_mfa().is_some() {
                    // A new, empty field that takes the keys at once.
                    s.mfa_code = empty_mfa_code();
                    s.mfa_code.focused = true;
                }
                changed = true;
                t
            }
        };
        let left = CONFIRM_ARM_SECONDS - (t - since);
        if left <= 0.0 {
            s.question_armed = true;
            // The buttons of the dialog become enabled.
            changed = true;
        } else {
            // A `poll` must run when the delay ends, even if nothing else wakes the UI.
            tx.wake_after(Duration::from_secs_f64(left));
        }
    }
    if let Some(ask) = s.delete.as_mut().filter(|d| !d.armed) {
        changed |= arm(&mut ask.since, &mut ask.armed, t, tx);
    }
    if let Some(ask) = s.settings.delete.as_mut().filter(|d| !d.armed) {
        changed |= arm(&mut ask.since, &mut ask.armed, t, tx);
    }
    changed |= s.arm_delete_integration(t, tx);
    changed |= s.arm_replace_segment(t, tx);
    changed |= s.status.expire(t, tx);
    if s.error.is_some() {
        let since = *s.error_since.get_or_insert(t);
        let left = TOAST_SECONDS - (t - since);
        if left <= 0.0 {
            s.clear_error();
            changed = true;
        } else {
            tx.wake_after(Duration::from_secs_f64(left));
        }
    }
    changed
}

/// Arms a confirm [`CONFIRM_ARM_SECONDS`] after `since` (set to `t` at its first poll). Asks
/// for a `poll` when the delay ends. True if the confirm changed.
fn arm(since: &mut Option<f64>, armed: &mut bool, t: f64, tx: &mut Tx) -> bool {
    let first = since.is_none();
    let since = *since.get_or_insert(t);
    let left = CONFIRM_ARM_SECONDS - (t - since);
    if left <= 0.0 {
        *armed = true;
        true
    } else {
        tx.wake_after(Duration::from_secs_f64(left));
        first
    }
}

/// Gives the bridge the waker of the UI thread.
pub fn setup(s: &mut Ui, waker: Waker) {
    s.bridge.set_waker(waker);
    // The icon needs the UI thread with the event loop running. Give it the menu again, as the
    // first one came before the icon.
    s.platform.tray.start();
    s.platform.tray.set_menu(&tray::build_menu(&s.ws));
}

/// What `spec().init` builds the [`Ui`] from.
struct Context {
    leapp: Arc<Leapp>,
    rt: tokio::runtime::Handle,
    bridge: Bridge,
    refresh_loop: tokio::task::AbortHandle,
    platform: Platform,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

/// Sets what `spec().init` builds the [`Ui`] from. Call it one time, before `rune::run`.
/// `refresh_loop` is the loop from [`spawn_refresh_loop`]; `on_close` stops it.
/// Returns false if it was set before (the first values stay).
pub fn install(
    leapp: Arc<Leapp>,
    rt: tokio::runtime::Handle,
    bridge: Bridge,
    refresh_loop: tokio::task::AbortHandle,
    platform: Platform,
) -> bool {
    CONTEXT
        .set(Context {
            leapp,
            rt,
            bridge,
            refresh_loop,
            platform,
        })
        .is_ok()
}

fn init() -> Ui {
    let c = CONTEXT
        .get()
        .expect("call leapp_app::install before rune::run");
    let mut ui = Ui::new(
        c.leapp.clone(),
        c.rt.clone(),
        c.bridge.clone(),
        c.platform.clone(),
    );
    ui.set_refresh_loop(c.refresh_loop.clone());
    ui
}

/// A named change to the first state, for headless snapshots (`--scene NAME`).
type Scene = (&'static str, fn(&mut Ui));

const SCENES: &[Scene] = &[
    ("one-session", one_session),
    ("create-dialog", views::create_dialog::open),
    (
        "create-dialog-region",
        views::create_dialog::open_with_region_list,
    ),
    (
        "create-dialog-profile",
        views::create_dialog::open_with_profile_list,
    ),
    ("settings-profiles", settings_profiles),
    ("settings-about", settings_about),
    ("chained-dialog", chained_dialog),
    ("choose-type", views::type_chooser::open),
    ("integration-dialog", views::integration_dialog::open),
    ("device-code", device_code),
    ("sso-sessions", sso_sessions),
    ("set-region-all", set_region_all),
    ("filter-menu", filter_menu),
    ("search", search),
    ("segments", segments),
];

/// Creates the integration `my-org` through core and shows it in the sidebar. Returns its ID,
/// or `None` if core refuses it (the toast shows why).
fn my_org(s: &mut Ui) -> Option<IntegrationId> {
    let created = s.leapp.create_integration(leapp_core::NewIntegration {
        alias: "my-org".into(),
        portal_url: "https://my-org.awsapps.com/start".into(),
        portal_region: "eu-west-1".into(),
        session_region: None,
    });
    s.refresh();
    match created {
        Ok(id) => Some(id),
        Err(e) => {
            s.show_error(e.to_string());
            None
        }
    }
}

/// The integration `my-org`, online, with 4 SSO Role sessions (2 accounts with 2 roles each) and
/// the result of its sync in the status bar. A sync needs AWS, so the scene puts the integration
/// state and the sessions only in the workspace copy of the UI; core does not know them.
fn sso_sessions(s: &mut Ui) {
    let Some(id) = my_org(s) else {
        return;
    };
    // `sync_done` reads the workspace of core again: call it before the changes below.
    let report = leapp_core::SyncReport {
        added: 4,
        removed: 0,
        kept_back: 0,
    };
    s.sync_done(&[id], vec![("my-org".into(), Ok(report))], 0.0);
    let now = s.leapp.now();
    if let Some(integration) = s.ws.integrations.iter_mut().find(|i| i.id == id) {
        integration.access_token_expiration = now.checked_add(Duration::from_secs(8 * 3600)).ok();
    }
    let profile_id = s.ws.profiles[0].id;
    let region = s.ws.settings.default_region.clone();
    let accounts = [
        ("111111111111", "prod", "Admin"),
        ("111111111111", "prod", "ReadOnly"),
        ("222222222222", "dev", "Admin"),
        ("222222222222", "dev", "Deploy"),
    ];
    for (account_id, account, role) in accounts {
        s.ws.sessions.push(leapp_core::Session {
            id: uuid::Uuid::new_v4(),
            name: account.into(),
            region: region.clone(),
            profile_id,
            status: SessionStatus::Inactive,
            start_time: None,
            session_token_expiration: None,
            kind: SessionKind::SsoRole {
                role_arn: format!("arn:aws:iam::{account_id}/{role}"),
                account_id: account_id.into(),
                role_name: role.into(),
                integration_id: id,
                email: format!("{account}@example.com"),
            },
        });
    }
}

/// The "Set region for all sessions…" dialog of `my-org`, on top of [`sso_sessions`].
fn set_region_all(s: &mut Ui) {
    sso_sessions(s);
    if let Some(id) = s.ws.integrations.first().map(|i| i.id) {
        views::set_region_dialog::open(s, id);
    }
}

/// The integration `my-org` in the sidebar, and the device-code dialog of its login. No login
/// runs: the question has no task behind it, and nothing reads its reply.
fn device_code(s: &mut Ui) {
    if my_org(s).is_none() {
        return;
    }
    let (reply, _answer) = oneshot::channel();
    s.questions.push_back(Question::DeviceCode {
        token: 0,
        code: DeviceCode {
            integration_alias: "my-org".into(),
            user_code: "ABCD-EFGH".into(),
            verification_uri_complete:
                "https://device.sso.eu-west-1.amazonaws.com/?user_code=ABCD-EFGH".into(),
        },
        reply,
    });
}

/// The Settings dialog on the Profiles tab, with two named profiles besides `default`.
fn settings_profiles(s: &mut Ui) {
    for name in ["work", "personal"] {
        if let Err(e) = s.leapp.create_profile(name) {
            s.show_error(e.to_string());
        }
    }
    s.refresh();
    views::settings_dialog::open_profiles(s);
}

/// The Settings dialog on the About tab.
fn settings_about(s: &mut Ui) {
    views::settings_dialog::open_about(s);
}

/// The chained form on top of one IAM User, which it can use as the assumer session.
fn chained_dialog(s: &mut Ui) {
    one_session(s);
    views::chained_dialog::open(s);
}

/// One session and the open filter menu, with one region and one provider ticked.
fn filter_menu(s: &mut Ui) {
    one_session(s);
    s.set_filter(SessionFilter {
        providers: vec![leapp_core::Provider::IamUser],
        regions: vec!["us-east-1".into()],
        ..SessionFilter::default()
    });
    s.filter_menu_open = true;
}

/// One inactive IAM User. Needs no AWS: it only writes the workspace and the secret store.
fn one_session(s: &mut Ui) {
    let created = s.leapp.create_iam_user(NewIamUser {
        name: "My IAM User".into(),
        access_key_id: "AKIAEXAMPLE".into(),
        secret_access_key: "example-secret".into(),
        profile_name: "default".into(),
        region: "us-east-1".into(),
        mfa_device: None,
    });
    if let Err(e) = created {
        s.show_error(e.to_string());
    }
    s.refresh();
}

/// Three inactive IAM Users in two regions, for the scenes of the search and the segments.
fn three_sessions(s: &mut Ui) {
    let users = [
        ("Prod Admin", "us-east-1"),
        ("Prod Reader", "us-east-1"),
        ("Dev Sandbox", "eu-west-1"),
    ];
    for (name, region) in users {
        let created = s.leapp.create_iam_user(NewIamUser {
            name: name.into(),
            access_key_id: "AKIAEXAMPLE".into(),
            secret_access_key: "example-secret".into(),
            profile_name: "default".into(),
            region: region.into(),
            mfa_device: None,
        });
        if let Err(e) = created {
            s.show_error(e.to_string());
        }
    }
    s.refresh();
}

/// Three sessions and the search text `prod`: the row `Dev Sandbox` is hidden.
fn search(s: &mut Ui) {
    three_sessions(s);
    s.set_filter(SessionFilter {
        search: "prod".into(),
        ..SessionFilter::default()
    });
}

/// Three sessions and two saved segments (`US East`, `Pinned only`); the filter of `US East` is
/// the current one, so the sidebar highlights it.
fn segments(s: &mut Ui) {
    three_sessions(s);
    let us_east = SessionFilter {
        regions: vec!["us-east-1".into()],
        ..SessionFilter::default()
    };
    let saved = s
        .leapp
        .save_segment("US East", us_east.clone())
        .and_then(|_| {
            s.leapp
                .save_segment("Pinned only", SessionFilter::only_pinned())
        });
    if let Err(e) = saved {
        s.show_error(e.to_string());
    }
    s.refresh();
    s.set_filter(us_east);
}

/// Runs when the window closes. The app keeps running in the menu bar: it only hides the window
/// and the Dock icon. Sessions and the refresh loop stay.
pub fn on_close(s: &mut Ui, _tx: &mut Tx) {
    s.platform.window.hide();
}

/// Runs when the app quits (Cmd+Q, the Dock quit, the tray Quit). Cleans up the managed
/// profiles. The UI thread waits for the cleanup: it is local file and keychain work.
pub fn on_quit(s: &mut Ui, _tx: &mut Tx) {
    // The tray Quit runs this, then `tx.quit()` makes Rune run it again: clean up one time.
    if s.shut_down {
        return;
    }
    s.shut_down = true;
    // The window goes first: the user sees the app end at once, and the cleanup (the keychain
    // can ask a question) runs without a window that looks frozen.
    s.platform.window.hide();
    tracing::info!("quit: cleaning up the managed profiles");
    // No refresh tick after the quit.
    if let Some(refresh_loop) = s.refresh_loop.take() {
        refresh_loop.abort();
    }
    // Drop the open questions, and the ones still in the bridge: their tasks get no (overwrite)
    // or cancel (MFA and device code) and end, so no start waits for a dialog that is gone. A
    // `Refreshed` or `Failed` message in the bridge is lost too: the app quits now.
    drop(s.bridge.drain());
    s.questions.clear();
    s.question_since = None;
    s.question_armed = false;
    s.mfa_code = empty_mfa_code();
    let leapp = s.leapp.clone();
    match s.rt.block_on(async move { leapp.shutdown().await }) {
        Ok(()) => tracing::info!("quit: cleanup done"),
        Err(e) => tracing::error!(error = %e, "quit: cleanup failed"),
    }
    // Rune ends the process after this function: write the last lines now.
    logging::flush();
}

/// The window-level key handler: it hears a key when nothing has focus, or when the focused
/// control passed it on. Cmd+F focuses the search box, but not while a dialog is open.
pub fn on_key(s: &mut Ui, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    let hit = rune::Chord::new(rune::ChordKey::Char('f'))
        .with(rune::ChordMod::Primary)
        .matches(ev);
    if hit && !s.dialog_open() {
        tx.focus("fld-search", true);
    }
    hit
}

/// The window can not get shorter than this: the toolbar, the header and a few rows.
const MIN_WINDOW_HEIGHT: f32 = 480.0;

pub fn spec() -> AppSpec<Ui> {
    AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        scenes: SCENES,
        min_size: Some((views::main_window::MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)),
        ..AppSpec::new("Leapp RS", (1100.0, 700.0), init, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panicking_task_gives_an_error() {
        let task = tokio::spawn(async { panic!("the core call panics") });
        let err: leapp_core::Error = task_result::<()>(task, "start")
            .await
            .expect_err("an error");
        assert_eq!(err.to_string(), "the start stopped unexpectedly; try again");
    }

    #[tokio::test]
    async fn a_finished_task_keeps_its_result() {
        let task = tokio::spawn(async { Ok(()) });
        assert!(task_result(task, "start").await.is_ok());
        let task = tokio::spawn(async { Err(leapp_core::Error::Closing) });
        assert!(matches!(
            task_result::<()>(task, "save").await,
            Err(leapp_core::Error::Closing)
        ));
    }
}
