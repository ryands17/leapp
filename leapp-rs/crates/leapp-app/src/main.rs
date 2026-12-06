//! The Leapp RS desktop app.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use leapp_app::{Bridge, Msg, UiPrompter};
use leapp_core::{
    Config, KeychainStore, Leapp, MemoryStore, REFRESH_TICK, SecretStore, SystemOpener,
};
use tempfile::TempDir;

/// Where the app keeps its files and secrets for this run.
struct Env {
    home: PathBuf,
    secrets: Arc<dyn SecretStore>,
    /// Holds the temporary home of a headless run. Drop it only when the run ends.
    _temp: Option<TempDir>,
}

impl Env {
    /// A real run uses the home folder and the keychain. A headless run (`--snap`, `--tree`,
    /// `--script`, `--list-scenes`, ...) uses a temporary home and a `MemoryStore`, so it never
    /// touches `~/.aws` or the keychain.
    fn new(headless: bool) -> Result<Env, String> {
        if headless {
            let temp = tempfile::tempdir().map_err(|e| format!("no temporary home: {e}"))?;
            Ok(Env {
                home: temp.path().to_path_buf(),
                secrets: Arc::new(MemoryStore::default()),
                _temp: Some(temp),
            })
        } else {
            let home = std::env::home_dir().ok_or("no home folder")?;
            Ok(Env {
                home,
                secrets: Arc::new(KeychainStore::new("leapp-rs")),
                _temp: None,
            })
        }
    }
}

fn main() -> ExitCode {
    let result = run();
    // A quit ends the process inside `app.run()`; a failed start returns here.
    let code = match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            tracing::error!(error = %message, "the app failed");
            eprintln!("leapp-app: {message}");
            ExitCode::FAILURE
        }
    };
    leapp_app::logging::flush();
    code
}

fn run() -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?;
    let headless = rune::is_headless();
    let env = Env::new(headless)?;
    // Only a real run writes a log file. A headless run has no subscriber, so it logs nothing (it prints a startup failure to stderr), and tests never log.
    let bridge = Bridge::new();
    let mut config = Config::new(
        env.home.clone(),
        env.secrets.clone(),
        Arc::new(UiPrompter::new(bridge.clone())),
    );
    // Only a run with a window opens the browser. A headless run keeps the recording opener of
    // `Config::new`, so it never opens one.
    if !headless {
        config.opener = Arc::new(SystemOpener);
    }
    let leapp = Arc::new(Leapp::open(config).map_err(|e| format!("cannot open the data: {e}"))?);
    if !headless {
        match leapp_app::logging::init_logging(&leapp.data_dir().join("logs")) {
            // `app.run()` does not return on quit; `on_quit` flushes the log.
            Ok(guard) => leapp_app::logging::keep(guard),
            Err(e) => eprintln!("leapp-app: no log file: {e}"),
        }
        tracing::info!(version = env!("CARGO_PKG_VERSION"), "leapp-rs started");
    }

    // A failed startup does not stop the app: the UI shows the error in its toast.
    if let Err(e) = rt.block_on(leapp.startup()) {
        tracing::error!(error = %e, "startup failed");
        if headless {
            // No subscriber here: the tracing line above is lost.
            eprintln!("leapp-app: startup failed: {e}");
        }
        bridge.send(Msg::Failed(e.to_string()));
    }

    let mut app = rune::App::new(leapp_app::spec())
        .keep_running()
        .on_close(leapp_app::on_close)
        .on_quit(leapp_app::on_quit);
    // A real run starts without a window. When AppKit finishes launching, `Msg::Launched` opens
    // it, except for a login launch (`observe_login_launch`). A headless run keeps its window.
    if !headless {
        app = app.windowless();
    }
    let platform = platform_for(headless, &app, &bridge);
    let refresh_loop = leapp_app::spawn_refresh_loop(
        leapp.clone(),
        rt.handle(),
        bridge.clone(),
        REFRESH_TICK,
        platform.notifier.clone(),
    );
    if !leapp_app::install(
        leapp,
        rt.handle().clone(),
        bridge,
        refresh_loop.abort_handle(),
        platform,
    ) {
        return Err("bug: leapp_app::install ran two times".into());
    }
    // Closing the window hides it and the app stays in the menu bar. Quit (Cmd+Q, the Dock, the
    // tray) runs `on_quit`, which cleans up.
    app.run();
    Ok(())
}

/// The real window and menu bar icon for a run with a window; the recording fakes for a
/// headless run and off macOS.
fn platform_for(
    headless: bool,
    app: &rune::App<leapp_app::Ui>,
    bridge: &Bridge,
) -> leapp_app::platform::Platform {
    #[cfg(target_os = "macos")]
    if !headless {
        use leapp_app::platform::mac::{
            MacLoginItem, MacNotifier, MacTray, MacWindow, observe_login_launch,
        };
        observe_login_launch(bridge.clone());
        return leapp_app::platform::Platform {
            window: Arc::new(MacWindow::new(app.handle())),
            tray: Arc::new(MacTray::new(bridge.clone())),
            notifier: Arc::new(MacNotifier::new(bridge.clone())),
            login_item: Arc::new(MacLoginItem::new()),
        };
    }
    let _ = (headless, app, bridge);
    leapp_app::platform::Platform::recording().0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_run_uses_a_temp_home_and_memory_store() {
        let real = std::env::home_dir().unwrap();
        let env = Env::new(true).unwrap();
        assert_ne!(env.home, real);
        assert!(env.home.is_dir());
        // A `MemoryStore` accepts a write without a keychain.
        env.secrets.set("k", "v").unwrap();
        assert_eq!(env.secrets.get("k").unwrap().as_deref(), Some("v"));
    }
}
