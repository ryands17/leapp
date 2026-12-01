use std::path::PathBuf;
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

/// Opens a URL in the browser of the user (F45-D7).
pub trait Opener: Send + Sync {
    fn open_url(&self, url: &str) -> Result<()>;
}

/// Records each URL and opens nothing. It is the default of `Config::new`, so that no test and
/// no headless run opens a browser.
#[derive(Default)]
pub struct RecordingOpener {
    urls: Mutex<Vec<String>>,
}

impl RecordingOpener {
    /// The URLs so far, oldest first.
    pub fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

impl Opener for RecordingOpener {
    fn open_url(&self, url: &str) -> Result<()> {
        self.urls.lock().unwrap().push(url.to_string());
        Ok(())
    }
}

/// Opens a URL with the macOS `open` command. It refuses a URL that does not start with
/// `https://`.
pub struct SystemOpener;

impl Opener for SystemOpener {
    fn open_url(&self, url: &str) -> Result<()> {
        if !url.starts_with("https://") {
            return Err(Error::Io(std::io::Error::other(
                "Leapp RS opens only URLs that start with https://",
            )));
        }
        let status = std::process::Command::new("open").arg(url).status()?;
        if !status.success() {
            return Err(Error::Io(std::io::Error::other(format!(
                "the open command failed ({status})"
            ))));
        }
        Ok(())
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
