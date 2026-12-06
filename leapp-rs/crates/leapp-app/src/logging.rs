//! The log file of the app: `<dir>/leapp-rs.log.<date>`, a new file each day, the last seven days
//! kept. The default filter is `info,aws_smithy_runtime=error` (the AWS SDK warns about its HTTP
//! client at start-up, and that line is noise); the environment variable `LEAPP_RS_LOG` replaces it (any
//! `tracing_subscriber::EnvFilter` text, for example `debug` or `leapp_core=debug`).
//!
//! Never write a secret to a log line (a key, a token, a device code, an MFA code, a section of
//! the credentials file). Session ids and names, profile names and error texts are fine.

use std::fmt;
use std::path::Path;
use std::sync::Mutex;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;

/// The name of the log files, before the date.
const FILE_PREFIX: &str = "leapp-rs.log";
/// How many daily files stay.
const KEEP_FILES: usize = 7;
/// The environment variable that sets the level.
const LEVEL_VARIABLE: &str = "LEAPP_RS_LOG";

/// The filter when `LEAPP_RS_LOG` is missing or bad.
const DEFAULT_FILTER: &str = "info,aws_smithy_runtime=error";

/// A UTC time with whole seconds.
struct Seconds;

impl FormatTime for Seconds {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        write!(
            w,
            "{}",
            jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ")
        )
    }
}

/// Sets the global `tracing` subscriber to write into `dir` (made if it is missing). Keep the
/// returned guard until the app ends: it writes the last lines when it drops. It fails if a
/// subscriber exists already, so call it one time, and only for a real run (not in a test, except
/// the one test of the log file).
pub fn init_logging(dir: &Path) -> Result<WorkerGuard, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make the log folder: {e}"))?;
    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix(FILE_PREFIX)
        .max_log_files(KEEP_FILES)
        .build(dir)
        .map_err(|e| format!("cannot open the log file: {e}"))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    // A bad `LEAPP_RS_LOG` text falls back to the default: the app must start.
    let filter =
        EnvFilter::try_from_env(LEVEL_VARIABLE).unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .with_timer(Seconds)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|e| format!("a log subscriber exists already: {e}"))?;
    Ok(guard)
}

/// The guard of a real run. Rune ends the process with `_exit` after the quit: no destructor
/// runs, so a guard on the stack of `main` would never write the last lines. `flush` drops this
/// one instead.
static KEPT: Mutex<Option<WorkerGuard>> = Mutex::new(None);

/// Keeps `guard` until [`flush`]. A real run calls it right after `init_logging`.
pub fn keep(guard: WorkerGuard) {
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(guard);
}

/// Writes the lines that wait, and stops the writer thread. Does nothing if no guard was kept (a
/// test, a headless run). Later log lines are lost, so call it as the last step of the quit.
pub fn flush() {
    drop(KEPT.lock().unwrap_or_else(|e| e.into_inner()).take());
}
