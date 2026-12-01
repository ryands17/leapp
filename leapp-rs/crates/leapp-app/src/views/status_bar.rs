//! The sync of integrations and the status bar (spec F4, design 4.2). The status bar is one line
//! at the bottom of the main pane. During a sync it shows `Syncing <alias>: N of M accounts`.
//! After the sync it shows `Sync done: X added, Y removed` for [`SYNC_DONE_SECONDS`]. An error
//! goes to the toast as `Sync of <alias> failed: <error>`.

use std::time::Duration;

use leapp_core::{Error, IntegrationId, Leapp, SyncProgress, SyncReport};
use rune::{El, Tx, row, text};
use rune_kit::Kit;

use crate::{Bridge, Msg, Ui};

/// For how long, in seconds of `poll` time, the status bar shows the result of a sync.
pub const SYNC_DONE_SECONDS: f64 = 5.0;

/// The line of the status bar. The bar shows only while it has text.
#[derive(Default)]
pub(crate) struct StatusLine {
    text: Option<String>,
    /// The `poll` time when the result of a sync came. `None` for a progress line.
    done_at: Option<f64>,
}

impl StatusLine {
    /// Shows the progress of the sync of `alias`.
    pub(crate) fn progress(&mut self, alias: &str, done: usize, total: usize) {
        self.text = Some(format!("Syncing {alias}: {done} of {total} accounts"));
        self.done_at = None;
    }

    /// Shows the result `text` of a sync from the `poll` time `t`.
    fn done(&mut self, text: String, t: f64) {
        self.text = Some(text);
        self.done_at = Some(t);
    }

    fn clear(&mut self) {
        self.text = None;
        self.done_at = None;
    }

    /// Removes a result line [`SYNC_DONE_SECONDS`] after it came, at the `poll` time `t`. Asks
    /// for a `poll` when the time ends. True if the line changed.
    pub(crate) fn expire(&mut self, t: f64, tx: &mut Tx) -> bool {
        let Some(at) = self.done_at else {
            return false;
        };
        let left = SYNC_DONE_SECONDS - (t - at);
        if left <= 0.0 {
            self.clear();
            true
        } else {
            tx.wake_after(Duration::from_secs_f64(left));
            false
        }
    }
}

/// The result line of the synced integrations, with their summed counts.
fn done_text(reports: &[SyncReport]) -> String {
    let added: usize = reports.iter().map(|r| r.added).sum();
    let removed: usize = reports.iter().map(|r| r.removed).sum();
    let kept_back: usize = reports.iter().map(|r| r.kept_back).sum();
    let mut line = format!("Sync done: {added} added, {removed} removed");
    if kept_back > 0 {
        line.push_str(&format!(
            " ({kept_back} in use; the next sync removes them)"
        ));
    }
    line
}

/// True if the integration `id` has an access token that a sync can use now.
fn is_online(leapp: &Leapp, id: IntegrationId) -> bool {
    leapp
        .workspace()
        .integration(id)
        .is_some_and(|i| i.is_online(leapp.now()))
}

impl Ui {
    /// Syncs the integration `id` off the render thread; core logs in first if it has no valid
    /// token. Ignored while a sync of `id` runs.
    pub(crate) fn sync_integration(&mut self, id: IntegrationId) {
        if self.syncing.contains(&id) {
            return;
        }
        let Some(alias) = self.ws.integration(id).map(|i| i.alias.clone()) else {
            return;
        };
        self.spawn_syncs(vec![(id, alias)], false);
    }

    /// True if one or more integrations are online: the toolbar can sync them.
    pub(crate) fn can_sync_all(&self) -> bool {
        let now = self.leapp.now();
        self.ws.integrations.iter().any(|i| i.is_online(now))
    }

    /// Syncs the online integrations one after another, off the render thread (F45-D14). An
    /// offline integration is skipped: the toolbar starts no login. An integration whose sync
    /// runs now is also skipped.
    pub(crate) fn sync_all(&mut self) {
        let now = self.leapp.now();
        let online: Vec<(IntegrationId, String)> = self
            .ws
            .integrations
            .iter()
            .filter(|i| i.is_online(now) && !self.syncing.contains(&i.id))
            .map(|i| (i.id, i.alias.clone()))
            .collect();
        if !online.is_empty() {
            self.spawn_syncs(online, true);
        }
    }

    /// Syncs the integrations of `list` one after another. With `online_only`, an integration
    /// that is offline when its turn comes is skipped. Each sync sends [`Msg::SyncProgress`];
    /// at the end, one [`Msg::SyncDone`] gives all results, also if a sync task panics.
    fn spawn_syncs(&mut self, list: Vec<(IntegrationId, String)>, online_only: bool) {
        let ids: Vec<IntegrationId> = list.iter().map(|(id, _)| *id).collect();
        self.syncing.extend(ids.iter().copied());
        let leapp = self.leapp.clone();
        let bridge = self.bridge.clone();
        let rt = self.rt.clone();
        self.rt.spawn(async move {
            // Sends `SyncDone` also if this task panics or stops, so `Ui::syncing` empties.
            let mut done = SyncDoneOnDrop {
                bridge: bridge.clone(),
                ids,
                results: Vec::with_capacity(list.len()),
            };
            for (id, alias) in list {
                if online_only && !is_online(&leapp, id) {
                    continue;
                }
                let task = {
                    let leapp = leapp.clone();
                    let bridge = bridge.clone();
                    let alias = alias.clone();
                    rt.spawn(async move {
                        let on_progress = move |p: SyncProgress| {
                            bridge.send(Msg::SyncProgress {
                                alias: alias.clone(),
                                done: p.done,
                                total: p.total,
                            });
                        };
                        leapp.sync_integration(id, &on_progress).await
                    })
                };
                let result = crate::task_result(task, "sync").await;
                done.results.push((alias, result));
            }
        });
    }

    /// The end of a sync of the integrations `ids`, at the `poll` time `t`. The status bar
    /// shows the summed result of the synced integrations; each error goes in the toast.
    pub(crate) fn sync_done(
        &mut self,
        ids: &[IntegrationId],
        results: Vec<(String, leapp_core::Result<SyncReport>)>,
        t: f64,
    ) {
        for id in ids {
            self.syncing.remove(id);
        }
        let mut reports = Vec::new();
        let mut errors = Vec::new();
        for (alias, result) in results {
            match result {
                Ok(report) => reports.push(report),
                Err(e) => errors.push(failure_message(&alias, &e)),
            }
        }
        if reports.is_empty() {
            // The line tells nothing about this sync.
            self.status.clear();
        } else {
            self.status.done(done_text(&reports), t);
        }
        if !errors.is_empty() {
            // The toast shows one message at a time.
            self.show_error(errors.join("; "));
        }
        self.refresh();
    }
}

/// Sends one [`Msg::SyncDone`] with the results so far when it is dropped: at the end of the
/// sync task, and also if the task panics or the runtime stops it.
struct SyncDoneOnDrop {
    bridge: Bridge,
    ids: Vec<IntegrationId>,
    results: Vec<(String, leapp_core::Result<SyncReport>)>,
}

impl Drop for SyncDoneOnDrop {
    fn drop(&mut self) {
        self.bridge.send(Msg::SyncDone {
            ids: std::mem::take(&mut self.ids),
            results: std::mem::take(&mut self.results),
        });
    }
}

/// The toast message of a failed sync of `alias`.
fn failure_message(alias: &str, error: &Error) -> String {
    format!("Sync of {alias} failed: {error}")
}

/// The status bar, keyed `status-bar`, if its line has text.
pub(crate) fn view(s: &Ui, k: &Kit) -> Option<El> {
    let line = s.status.text.as_ref()?;
    Some(
        row()
            .key("status-bar")
            .role("status")
            .w_full()
            .px(16.0)
            .py(6.0)
            .center_y()
            .fill(k.c.bg_base)
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
            .child(
                text(line.clone())
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted)
                    .truncate(),
            ),
    )
}
