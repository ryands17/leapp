use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;

use crate::error::{Error, Result};
use crate::secrets::SecretStore;

#[derive(Clone, Default)]
pub struct Endpoints {
    /// `None` means real AWS.
    pub sts: Option<String>,
    /// The SSO portal (`ListAccounts`, `GetRoleCredentials`, ...). `None` means real AWS.
    pub sso: Option<String>,
    /// SSO-OIDC (`RegisterClient`, `CreateToken`, ...). `None` means real AWS.
    pub sso_oidc: Option<String>,
}

pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }
}

/// The wait between two `CreateToken` calls of a login (F45-D1).
#[async_trait]
pub trait Sleeper: Send + Sync {
    async fn sleep(&self, d: Duration);
}

/// Waits with `tokio::time::sleep`.
pub struct TokioSleeper;

#[async_trait]
impl Sleeper for TokioSleeper {
    async fn sleep(&self, d: Duration) {
        tokio::time::sleep(d).await;
    }
}

/// Opens a URL in the browser of the user (F45-D7), or a folder in the file manager.
pub trait Opener: Send + Sync {
    /// Opens an `https://` URL. It is for URLs that come from outside (AWS SSO), so it must
    /// refuse every other scheme.
    fn open_url(&self, url: &str) -> Result<()>;
    /// Opens the folder `path` in the file manager. It fails if `path` is not a folder.
    fn open_dir(&self, path: &Path) -> Result<()>;
}

/// Records each URL and opens nothing. It is the default of `Config::new`, so that no test and
/// no headless run opens a browser.
#[derive(Default)]
pub struct RecordingOpener {
    urls: Mutex<Vec<String>>,
    dirs: Mutex<Vec<PathBuf>>,
}

impl RecordingOpener {
    /// The URLs so far, oldest first.
    pub fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }

    /// The folders so far, oldest first.
    pub fn dirs(&self) -> Vec<PathBuf> {
        self.dirs.lock().unwrap().clone()
    }
}

impl Opener for RecordingOpener {
    fn open_url(&self, url: &str) -> Result<()> {
        self.urls.lock().unwrap().push(url.to_string());
        Ok(())
    }

    fn open_dir(&self, path: &Path) -> Result<()> {
        self.dirs.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
}

/// Opens a URL or a folder with the macOS `open` command. `open_url` refuses a URL that does
/// not start with `https://`: AWS gives the SSO URL, and `open` would start a local app or
/// script for a `file://` URL.
pub struct SystemOpener;

impl SystemOpener {
    fn run_open(arg: &std::ffi::OsStr) -> Result<()> {
        let status = std::process::Command::new("open").arg(arg).status()?;
        if !status.success() {
            return Err(Error::Io(std::io::Error::other(format!(
                "the open command failed ({status})"
            ))));
        }
        Ok(())
    }
}

impl Opener for SystemOpener {
    fn open_url(&self, url: &str) -> Result<()> {
        if !url.starts_with("https://") {
            return Err(Error::Io(std::io::Error::other(
                "Leapp RS opens only URLs that start with https://",
            )));
        }
        Self::run_open(url.as_ref())
    }

    fn open_dir(&self, path: &Path) -> Result<()> {
        if !path.is_dir() {
            return Err(Error::Io(std::io::Error::other(format!(
                "{} is not a folder",
                path.display()
            ))));
        }
        Self::run_open(path.as_os_str())
    }
}

/// The code that the user must confirm in the browser to log in to an AWS SSO integration. The
/// user code and the URL are shown to the user: they are not secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    pub integration_alias: String,
    pub user_code: String,
    pub verification_uri_complete: String,
}

#[async_trait]
pub trait Prompter: Send + Sync {
    async fn confirm_profile_overwrite(&self, profile: &str) -> bool;

    /// The one-time MFA code for the session. `None` means the user cancelled.
    async fn ask_mfa_code(&self, session_name: &str) -> Option<String>;

    /// Shows the device code of an AWS SSO login (F45-D8). It returns only when the user
    /// cancels. Core drops the future when the login ends; the prompter must then close its
    /// dialog.
    async fn show_device_code(&self, code: &DeviceCode);
}

pub struct Config {
    pub home_dir: PathBuf,
    /// Default: `home_dir/.leapp-rs`.
    pub data_dir: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    pub endpoints: Endpoints,
    pub clock: Arc<dyn Clock>,
    pub prompter: Arc<dyn Prompter>,
    /// Default: a `RecordingOpener`, which opens nothing.
    pub opener: Arc<dyn Opener>,
    /// Default: a `TokioSleeper`.
    pub sleeper: Arc<dyn Sleeper>,
}

impl Config {
    /// Real endpoints, the system clock, a `RecordingOpener` and a `TokioSleeper`.
    pub fn new(
        home_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
        prompter: Arc<dyn Prompter>,
    ) -> Config {
        Config {
            data_dir: home_dir.join(".leapp-rs"),
            home_dir,
            secrets,
            endpoints: Endpoints::default(),
            clock: Arc::new(SystemClock),
            prompter,
            opener: Arc::new(RecordingOpener::default()),
            sleeper: Arc::new(TokioSleeper),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_opener_opens_only_https_urls() {
        // These fail before `open` runs, so no app or script starts.
        for url in [
            "file:///System/Applications/Calculator.app",
            "http://example.com",
            "x-apple.systempreferences:",
        ] {
            assert!(SystemOpener.open_url(url).is_err(), "{url} must be refused");
        }
    }

    #[test]
    fn system_opener_opens_only_folders() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(SystemOpener.open_dir(file.path()).is_err());
        assert!(SystemOpener.open_dir(Path::new("/no/such/folder")).is_err());
    }
}
