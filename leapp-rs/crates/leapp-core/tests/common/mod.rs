#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use fake_aws::{FakeAccount, FakeAws};
use leapp_core::{
    Clock, Config, DeviceCode, Error, IntegrationId, Leapp, MemoryStore, NewIamUser,
    NewIntegration, Prompter, RecordingOpener, Result, SecretStore, Sleeper, SyncProgress,
};
use tempfile::TempDir;

/// The answer of the prompter to the next device-code question.
#[derive(Clone, Copy, Debug)]
pub enum DeviceAnswer {
    /// Waits until core drops the question (the login ends).
    Wait,
    /// Returns at once: the user cancelled.
    Cancel,
    /// Waits until the test calls `ScriptedPrompter::cancel`, then returns: the user cancelled.
    CancelLater,
}

#[derive(Default)]
pub struct ScriptedPrompter {
    answer: AtomicBool,
    asked: Mutex<Vec<String>>,
    mfa_answers: Mutex<VecDeque<Option<String>>>,
    mfa_asked: Mutex<Vec<String>>,
    device_answers: Mutex<VecDeque<DeviceAnswer>>,
    device_codes: Mutex<Vec<DeviceCode>>,
    /// Number of device-code questions that ended (returned or dropped).
    device_closed: Arc<AtomicUsize>,
    /// Ends a `DeviceAnswer::CancelLater` question.
    cancel: tokio::sync::Notify,
}

impl ScriptedPrompter {
    pub fn answer(&self, yes: bool) {
        self.answer.store(yes, Ordering::SeqCst);
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// Queues the answers to the next MFA questions. `None` is a cancel. An empty queue cancels.
    pub fn mfa_answers(&self, answers: Vec<Option<&str>>) {
        let mut queue = self.mfa_answers.lock().unwrap();
        queue.extend(answers.into_iter().map(|a| a.map(str::to_string)));
    }

    /// The session names of the MFA questions so far.
    pub fn mfa_asked(&self) -> Vec<String> {
        self.mfa_asked.lock().unwrap().clone()
    }

    /// Queues the answers to the next device-code questions. An empty queue waits.
    pub fn device_answers(&self, answers: Vec<DeviceAnswer>) {
        self.device_answers.lock().unwrap().extend(answers);
    }

    /// The device codes that the questions so far showed.
    pub fn device_codes(&self) -> Vec<DeviceCode> {
        self.device_codes.lock().unwrap().clone()
    }

    /// Number of device-code questions that ended: by a cancel, or because core dropped them.
    pub fn device_closed(&self) -> usize {
        self.device_closed.load(Ordering::SeqCst)
    }

    /// The user cancels the `DeviceAnswer::CancelLater` question. If no question waits yet,
    /// the next one returns at once.
    pub fn cancel(&self) {
        self.cancel.notify_one();
    }
}

/// Counts the end of a device-code question when it drops.
struct ClosedGuard(Arc<AtomicUsize>);

impl Drop for ClosedGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl Prompter for ScriptedPrompter {
    async fn confirm_profile_overwrite(&self, profile: &str) -> bool {
        self.asked.lock().unwrap().push(profile.to_string());
        self.answer.load(Ordering::SeqCst)
    }

    async fn ask_mfa_code(&self, session_name: &str) -> Option<String> {
        self.mfa_asked
            .lock()
            .unwrap()
            .push(session_name.to_string());
        self.mfa_answers.lock().unwrap().pop_front().flatten()
    }

    async fn show_device_code(&self, code: &DeviceCode) {
        self.device_codes.lock().unwrap().push(code.clone());
        let _closed = ClosedGuard(self.device_closed.clone());
        let answer = self
            .device_answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(DeviceAnswer::Wait);
        match answer {
            DeviceAnswer::Cancel => {}
            DeviceAnswer::Wait => std::future::pending::<()>().await,
            DeviceAnswer::CancelLater => self.cancel.notified().await,
        }
    }
}

/// A `Sleeper` that does not wait. It records each wait and, with a `ManualClock`, moves the
/// clock by the wait. After `hold`, each wait stays until `release`.
pub struct RecordingSleeper {
    slept: Mutex<Vec<Duration>>,
    clock: Option<Arc<ManualClock>>,
    /// `true` while the waits are held.
    held: tokio::sync::watch::Sender<bool>,
    /// Number of waits that are held now.
    waiting: AtomicUsize,
}

impl RecordingSleeper {
    fn new(clock: Option<Arc<ManualClock>>) -> RecordingSleeper {
        RecordingSleeper {
            slept: Mutex::new(Vec::new()),
            clock,
            held: tokio::sync::watch::Sender::new(false),
            waiting: AtomicUsize::new(0),
        }
    }

    /// The waits so far, oldest first.
    pub fn slept(&self) -> Vec<Duration> {
        self.slept.lock().unwrap().clone()
    }

    /// From now on, each wait stays until `release`.
    pub fn hold(&self) {
        self.held.send_replace(true);
    }

    /// Ends the held waits; later waits do not stay.
    pub fn release(&self) {
        self.held.send_replace(false);
    }

    /// Waits until a wait of the sleeper is held. Panics after 5 s.
    pub async fn wait_held(&self) {
        let start = std::time::Instant::now();
        while self.waiting.load(Ordering::SeqCst) == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no wait of the sleeper was held"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

#[async_trait]
impl Sleeper for RecordingSleeper {
    async fn sleep(&self, d: Duration) {
        self.slept.lock().unwrap().push(d);
        let mut held = self.held.subscribe();
        if *held.borrow_and_update() {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            let _ = held.wait_for(|h| !*h).await;
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
        if let Some(clock) = &self.clock {
            clock.advance(jiff::SignedDuration::try_from(d).unwrap());
        }
        tokio::task::yield_now().await;
    }
}

/// Two accounts of the fake SSO portal, each with two roles.
pub fn two_accounts() -> Vec<FakeAccount> {
    vec![
        FakeAccount::new(
            "111111111111",
            "prod",
            "prod@example.com",
            &["Admin", "ReadOnly"],
        ),
        FakeAccount::new(
            "222222222222",
            "dev",
            "dev@example.com",
            &["Admin", "Deploy"],
        ),
    ]
}

/// A progress callback that does nothing.
pub fn no_progress(_: SyncProgress) {}

/// A `MemoryStore` that can fail a chosen `set` and hold `get`, `set` or `delete` calls until a gate
/// opens.
#[derive(Default)]
pub struct FlakyStore {
    pub inner: Arc<MemoryStore>,
    /// Number of `set` calls that still succeed before one fails. `None`: no failure.
    sets_before_failure: Mutex<Option<usize>>,
    gates: Mutex<Vec<(String, Gate)>>,
    /// Gates that hold only the next `get` of a matching key.
    once_gates: Mutex<Vec<(String, Gate)>>,
    delete_gates: Mutex<Vec<(String, Gate)>>,
    set_gates: Mutex<Vec<(String, Gate)>>,
    /// The next `get` of this key panics.
    panic_on_get: Mutex<Option<String>>,
    /// Each `get` of this key fails with `Error::Secret`.
    failing_get: Mutex<Option<String>>,
}

impl FlakyStore {
    /// The `(n+1)`-th `set` from now fails with `Error::Secret`. Later sets work again.
    pub fn fail_set_after(&self, n: usize) {
        *self.sets_before_failure.lock().unwrap() = Some(n);
    }

    /// The next `get` of `key` panics, one time.
    pub fn panic_on_next_get(&self, key: &str) {
        *self.panic_on_get.lock().unwrap() = Some(key.to_string());
    }

    /// Each `get` of `key` fails with `Error::Secret`, as a locked keychain does.
    pub fn fail_get(&self, key: &str) {
        *self.failing_get.lock().unwrap() = Some(key.to_string());
    }

    /// A `get` of a key that starts with `key_prefix` waits until the gate opens.
    pub fn block_get(&self, key_prefix: &str) -> Gate {
        let gate = Gate::default();
        self.gates
            .lock()
            .unwrap()
            .push((key_prefix.to_string(), gate.clone()));
        gate
    }

    /// Only the next `get` of a key that starts with `key_prefix` waits until the gate opens.
    /// Later gets of it do not wait.
    pub fn block_next_get(&self, key_prefix: &str) -> Gate {
        let gate = Gate::default();
        self.once_gates
            .lock()
            .unwrap()
            .push((key_prefix.to_string(), gate.clone()));
        gate
    }

    /// A `set` of a key that starts with `key_prefix` waits until the gate opens.
    pub fn block_set(&self, key_prefix: &str) -> Gate {
        let gate = Gate::default();
        self.set_gates
            .lock()
            .unwrap()
            .push((key_prefix.to_string(), gate.clone()));
        gate
    }

    /// A `delete` of a key that starts with `key_prefix` waits until the gate opens.
    pub fn block_delete(&self, key_prefix: &str) -> Gate {
        let gate = Gate::default();
        self.delete_gates
            .lock()
            .unwrap()
            .push((key_prefix.to_string(), gate.clone()));
        gate
    }
}

/// Waits at every gate in `gates` whose prefix starts `key`.
fn pass_gates(gates: &Mutex<Vec<(String, Gate)>>, key: &str) {
    let matching: Vec<Gate> = gates
        .lock()
        .unwrap()
        .iter()
        .filter(|(prefix, _)| key.starts_with(prefix.as_str()))
        .map(|(_, g)| g.clone())
        .collect();
    for gate in matching {
        gate.pass();
    }
}

impl SecretStore for FlakyStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        pass_gates(&self.gates, key);
        let once = {
            let mut once = self.once_gates.lock().unwrap();
            let at = once
                .iter()
                .position(|(prefix, _)| key.starts_with(prefix.as_str()));
            at.map(|i| once.remove(i).1)
        };
        if let Some(gate) = once {
            gate.pass();
        }
        let armed = {
            let mut armed = self.panic_on_get.lock().unwrap();
            armed.take_if(|k| *k == key).is_some()
        };
        if armed {
            panic!("the test store panics on a get");
        }
        if self.failing_get.lock().unwrap().as_deref() == Some(key) {
            return Err(Error::Secret("the test store refused the read".into()));
        }
        self.inner.get(key)
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        pass_gates(&self.set_gates, key);
        {
            let mut left = self.sets_before_failure.lock().unwrap();
            match *left {
                Some(0) => {
                    *left = None;
                    return Err(Error::Secret("the test store refused the write".into()));
                }
                Some(n) => *left = Some(n - 1),
                None => {}
            }
        }
        self.inner.set(key, value)
    }

    fn delete(&self, key: &str) -> Result<()> {
        pass_gates(&self.delete_gates, key);
        self.inner.delete(key)
    }
}

/// Holds the `get`, `set` or `delete` calls of a `FlakyStore` until `open`.
#[derive(Clone, Default)]
pub struct Gate(Arc<(Mutex<GateState>, Condvar)>);

#[derive(Default)]
struct GateState {
    open: bool,
    waiting: usize,
}

impl Gate {
    pub fn open(&self) {
        let (state, cv) = &*self.0;
        state.lock().unwrap().open = true;
        cv.notify_all();
    }

    /// Waits until a call waits at this gate. Panics after 5 s.
    pub fn wait_blocked(&self) {
        let (state, cv) = &*self.0;
        let guard = state.lock().unwrap();
        let (guard, _) = cv
            .wait_timeout_while(guard, std::time::Duration::from_secs(5), |s| s.waiting == 0)
            .unwrap();
        assert!(guard.waiting > 0, "no call came to the gate");
    }

    /// Whether a call waits at this gate now. It does not wait.
    pub fn has_waiters(&self) -> bool {
        self.0.0.lock().unwrap().waiting > 0
    }

    fn pass(&self) {
        let (state, cv) = &*self.0;
        let mut guard = state.lock().unwrap();
        guard.waiting += 1;
        cv.notify_all();
        let mut guard = cv.wait_while(guard, |s| !s.open).unwrap();
        guard.waiting -= 1;
    }
}

pub struct Harness {
    pub home: TempDir,
    /// The keys and values the `Leapp` stored. With `with_store`, the inner store of the
    /// `FlakyStore`.
    pub secrets: Arc<MemoryStore>,
    /// The store that the `Leapp` uses.
    store: Arc<dyn SecretStore>,
    pub prompter: Arc<ScriptedPrompter>,
    /// The opener of the `Leapp`: it records the URLs and opens nothing.
    pub opener: Arc<RecordingOpener>,
    pub sleeper: Arc<RecordingSleeper>,
    pub fake: FakeAws,
    pub leapp: Leapp,
}

impl Harness {
    pub async fn new() -> Harness {
        let secrets = Arc::new(MemoryStore::default());
        Self::build(secrets.clone(), secrets, |_| None, None).await
    }

    /// Like `new`, with a `FlakyStore` as the secret store.
    pub async fn with_store(store: Arc<FlakyStore>) -> Harness {
        Self::build(store.inner.clone(), store, |_| None, None).await
    }

    /// Like `new`, with a clock chosen from the temp home folder. The clock is the only hook that
    /// runs between the file write and the last workspace save of `start`.
    pub async fn with_clock(make: impl FnOnce(&Path) -> Arc<dyn Clock>) -> Harness {
        let secrets = Arc::new(MemoryStore::default());
        Self::build(secrets.clone(), secrets, |home| Some(make(home)), None).await
    }

    /// With `manual`, the sleeper moves that clock by each wait.
    async fn build(
        secrets: Arc<MemoryStore>,
        store: Arc<dyn SecretStore>,
        clock: impl FnOnce(&Path) -> Option<Arc<dyn Clock>>,
        manual: Option<Arc<ManualClock>>,
    ) -> Harness {
        let home = TempDir::new().unwrap();
        let fake = FakeAws::start().await;
        let prompter = Arc::new(ScriptedPrompter {
            answer: AtomicBool::new(true),
            ..ScriptedPrompter::default()
        });
        let opener = Arc::new(RecordingOpener::default());
        let sleeper = Arc::new(RecordingSleeper::new(manual));
        let mut config = Self::config(&home, &store, &prompter, &opener, &sleeper, &fake);
        if let Some(clock) = clock(home.path()) {
            config.clock = clock;
        }
        let leapp = Leapp::open(config).unwrap();
        Harness {
            home,
            secrets,
            store,
            prompter,
            opener,
            sleeper,
            fake,
            leapp,
        }
    }

    /// Like `new`, with a `ManualClock` that starts at the real time. The sleeper moves it.
    pub async fn with_manual_clock() -> (Harness, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock(Mutex::new(jiff::Timestamp::now())));
        let c: Arc<dyn Clock> = clock.clone();
        let secrets = Arc::new(MemoryStore::default());
        let h = Self::build(secrets.clone(), secrets, |_| Some(c), Some(clock.clone())).await;
        (h, clock)
    }

    /// Like `with_store`, with a `ManualClock` that starts at the real time.
    pub async fn with_store_and_manual_clock(
        store: Arc<FlakyStore>,
    ) -> (Harness, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock(Mutex::new(jiff::Timestamp::now())));
        let c: Arc<dyn Clock> = clock.clone();
        let h = Self::build(store.inner.clone(), store, |_| Some(c), Some(clock.clone())).await;
        (h, clock)
    }

    /// Drops the `Leapp` without `shutdown` and opens a new one on the same folders.
    pub fn reopen(self) -> Harness {
        let Harness {
            home,
            secrets,
            store,
            prompter,
            opener,
            sleeper,
            fake,
            leapp,
        } = self;
        drop(leapp);
        let config = Self::config(&home, &store, &prompter, &opener, &sleeper, &fake);
        let leapp = Leapp::open(config).unwrap();
        Harness {
            home,
            secrets,
            store,
            prompter,
            opener,
            sleeper,
            fake,
            leapp,
        }
    }

    fn config(
        home: &TempDir,
        store: &Arc<dyn SecretStore>,
        prompter: &Arc<ScriptedPrompter>,
        opener: &Arc<RecordingOpener>,
        sleeper: &Arc<RecordingSleeper>,
        fake: &FakeAws,
    ) -> Config {
        let mut config = Config::new(home.path().to_path_buf(), store.clone(), prompter.clone());
        config.endpoints.sts = Some(fake.url());
        config.endpoints.sso = Some(fake.url());
        config.endpoints.sso_oidc = Some(fake.url());
        config.opener = opener.clone();
        config.sleeper = sleeper.clone();
        config
    }

    /// Adds the integration `my-org` (portal region `eu-west-1`).
    pub fn my_org(&self) -> IntegrationId {
        self.leapp
            .create_integration(NewIntegration {
                alias: "my-org".into(),
                portal_url: "https://my-org.awsapps.com/start".into(),
                portal_region: "eu-west-1".into(),
                session_region: None,
            })
            .unwrap()
    }

    pub fn credentials_path(&self) -> PathBuf {
        self.home.path().join(".aws").join("credentials")
    }

    pub fn workspace_path(&self) -> PathBuf {
        self.home.path().join(".leapp-rs").join("workspace.json")
    }

    pub fn credentials_text(&self) -> Option<String> {
        std::fs::read_to_string(self.credentials_path()).ok()
    }

    pub fn write_credentials(&self, text: &str) {
        let path = self.credentials_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn workspace_text(&self) -> String {
        std::fs::read_to_string(self.workspace_path()).unwrap()
    }

    pub fn iam_user(&self, name: &str, profile: &str) -> NewIamUser {
        NewIamUser {
            name: name.to_string(),
            access_key_id: format!("AKID-{name}"),
            secret_access_key: format!("SECRET-{name}"),
            profile_name: profile.to_string(),
            region: "eu-west-1".to_string(),
            mfa_device: None,
        }
    }
}

/// Runs `fut` on a new runtime on this thread.
pub fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(fut)
}

/// A clock that only moves when a test says so.
pub struct ManualClock(Mutex<jiff::Timestamp>);

impl ManualClock {
    pub fn advance(&self, by: jiff::SignedDuration) {
        let mut now = self.0.lock().unwrap();
        *now = now.checked_add(by).unwrap();
    }

    pub fn set(&self, to: jiff::Timestamp) {
        *self.0.lock().unwrap() = to;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> jiff::Timestamp {
        *self.0.lock().unwrap()
    }
}

/// A clock that runs a hook on every call. Tests use it to break the disk at a chosen moment.
pub struct HookClock<F: Fn() + Send + Sync>(pub F);

impl<F: Fn() + Send + Sync> Clock for HookClock<F> {
    fn now(&self) -> jiff::Timestamp {
        (self.0)();
        jiff::Timestamp::now()
    }
}

/// Sets the mode of a folder. Unix only; the tests that use it are `#[cfg(unix)]`.
#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}
