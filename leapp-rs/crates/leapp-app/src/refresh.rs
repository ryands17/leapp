//! The background refresh loop (spec 10.4, F1-R7: core has no timer, so the app calls
//! `Leapp::refresh_tick` every `REFRESH_TICK`).

use std::sync::Arc;
use std::time::Duration;

use leapp_core::{Leapp, RefreshReport};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::notify::{Notifier, notification_for};
use crate::{Bridge, Msg};

/// Calls `leapp.refresh_tick()` on `rt` every `every`, the first time at once. Each failed
/// session gives one [`Msg::Failed`]; a report that is not empty also gives [`Msg::Refreshed`].
/// A tick gives at most one note to `notifier`, built from the whole report. It is posted from
/// the tick's own task: `rune-notify` posts from any thread (the UNUserNotificationCenter is
/// thread safe and the post needs no UI state), and a note then does not wait for a UI frame.
///
/// Each tick runs in its own task, and that task also handles the report (the note, the
/// messages). A panic in the refresh, in the notifier or in the report handling ends only that
/// tick, and the next tick runs. Abort the returned handle to stop the loop (`on_quit` does it).
/// A tick in flight then runs to its end, under the `closing` rules of core.
pub fn spawn_refresh_loop(
    leapp: Arc<Leapp>,
    rt: &tokio::runtime::Handle,
    bridge: Bridge,
    every: Duration,
    notifier: Arc<dyn Notifier>,
) -> JoinHandle<()> {
    let ticks = rt.clone();
    rt.spawn(async move {
        let mut interval = tokio::time::interval(every);
        // A tick can wait long for an MFA code. Do not run the missed ticks in a burst after it.
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let (leapp, bridge, notifier) = (leapp.clone(), bridge.clone(), notifier.clone());
            let tick = ticks.spawn(async move {
                let report = leapp.refresh_tick().await;
                send_report(&bridge, notifier.as_ref(), &report);
            });
            match tick.await {
                Ok(()) => {}
                // This line adds no panic payload: it could hold any value. Rust's default
                // panic hook still prints the panic message to stderr.
                Err(e) if e.is_panic() => {
                    tracing::error!("a refresh tick panicked; the next tick runs");
                }
                // The runtime shuts down.
                Err(_) => return,
            }
        }
    })
}

fn send_report(bridge: &Bridge, notifier: &dyn Notifier, report: &RefreshReport) {
    // The UI messages go first: a panic in the note or the post must not hide the new state.
    for message in failure_messages(report) {
        bridge.send(Msg::Failed(message));
    }
    if !report.is_empty() {
        bridge.send(Msg::Refreshed);
    }
    if let Some(note) = notification_for(report) {
        notifier.post(&note);
    }
}

/// One message per failed session, in report order. The toast shows one message at a time, so
/// two errors of one session (the refresh, then the release of its profile) go in one message.
fn failure_messages(report: &RefreshReport) -> Vec<String> {
    let mut sessions: Vec<(leapp_core::SessionId, &str, Vec<String>)> = Vec::new();
    for f in &report.failures {
        let error = f.error.to_string();
        match sessions.iter_mut().find(|(id, ..)| *id == f.session_id) {
            Some((.., errors)) => errors.push(error),
            None => sessions.push((f.session_id, &f.session_name, vec![error])),
        }
    }
    sessions
        .into_iter()
        .map(|(_, name, errors)| format!("Refresh of {name} failed: {}", errors.join("; ")))
        .collect()
}
