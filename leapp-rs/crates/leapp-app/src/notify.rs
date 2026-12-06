//! The text of the notification that one refresh tick gives (F8: one note per tick at most).

use std::sync::Mutex;

use leapp_core::{RefreshReport, SessionId, StopReason};

/// The most session names that a note lists.
const MAX_NAMES: usize = 5;

/// One notification: a title and a body. Nothing in it is secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub body: String,
}

/// Posts notifications. The real one is `platform::mac::MacNotifier`.
pub trait Notifier: Send + Sync {
    fn post(&self, note: &Note);
}

/// A notifier that keeps each note it got.
#[derive(Default)]
pub struct RecordingNotifier {
    notes: Mutex<Vec<Note>>,
}

impl RecordingNotifier {
    pub fn notes(&self) -> Vec<Note> {
        self.notes.lock().unwrap().clone()
    }
}

impl Notifier for RecordingNotifier {
    fn post(&self, note: &Note) {
        self.notes.lock().unwrap().push(note.clone());
    }
}

/// The note for one refresh report, or `None` when the report holds nothing to tell. A session
/// that stopped for a login that was already told (`already_reported`) is left out.
pub fn notification_for(report: &RefreshReport) -> Option<Note> {
    // One entry per session: the first failure of a session is the reason it stopped.
    let mut stopped: Vec<(SessionId, &str, &StopReason)> = Vec::new();
    for f in &report.failures {
        let told = matches!(
            f.reason,
            StopReason::SsoLoginExpired {
                already_reported: true,
                ..
            }
        );
        if !told && !stopped.iter().any(|(id, ..)| *id == f.session_id) {
            stopped.push((f.session_id, &f.session_name, &f.reason));
        }
    }
    let aliases: Vec<&str> = report
        .logins_expired
        .iter()
        .map(|l| l.alias.as_str())
        .collect();

    let (title, mut body) = match stopped.as_slice() {
        [] => match aliases.as_slice() {
            [] => return None,
            [alias] => {
                return Some(Note {
                    title: format!("{alias}: SSO login expired"),
                    body: format!("Sessions of {alias} stop at their next refresh."),
                });
            }
            // Core lists one login per integration; the note names them all.
            _ => {
                return Some(Note {
                    title: format!("{} SSO logins expired", aliases.len()),
                    body: aliases.join(", "),
                });
            }
        },
        [(_, name, reason)] => {
            let body = match reason {
                StopReason::Other(_) => format!("{reason}."),
                _ => format!("{reason}. Start it again to log in."),
            };
            (format!("{name} stopped"), body)
        }
        many => {
            let names: Vec<&str> = many.iter().take(MAX_NAMES).map(|(_, n, _)| *n).collect();
            let mut body = names.join(", ");
            if many.len() > MAX_NAMES {
                body.push_str(&format!(" and {} more", many.len() - MAX_NAMES));
            }
            (format!("{} sessions stopped", many.len()), body)
        }
    };
    if !aliases.is_empty() {
        body.push_str(&format!("\nSSO login expired: {}", aliases.join(", ")));
    }
    Some(Note { title, body })
}
