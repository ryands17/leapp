//! The device-code login of an AWS SSO integration (spec 11.4, design option A): no refresh
//! token, each login registers a new client.

use std::sync::Arc;
use std::time::Duration;

use aws_sdk_ssooidc::config::retry::RetryConfig;
use aws_sdk_ssooidc::config::timeout::TimeoutConfig;
use aws_sdk_ssooidc::config::{BehaviorVersion, Region};
use jiff::{SignedDuration, Timestamp};

use super::{SSO_TIMEOUT, bump_login_generation, login_generation, token_is_usable, token_key};
use crate::config::DeviceCode;
use crate::error::{Error, Result, aws_message};
use crate::model::IntegrationId;
use crate::sessions::Interaction;
use crate::{Leapp, State, store};

const CLIENT_NAME: &str = "leapp-rs";
const CLIENT_TYPE: &str = "public";
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// The wait between two `CreateToken` calls if AWS gives no interval.
const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);
/// A `SlowDownException` adds this to the wait for the rest of the login.
const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);

/// The login of one integration: one login at a time (F45-D12). A request that waited while a
/// login ran gets the result of that login.
#[derive(Default)]
pub(crate) struct LoginSlot {
    /// Bumped by each login when it starts.
    attempt: u64,
    /// How the last login failed. `None` while it runs or after a success.
    last_failure: Option<LoginFailure>,
}

/// A login failure that the requests which waited for that login also get. Each failure of a
/// login has a value here, so a waiting request never opens a second login (F45-D12).
#[derive(Clone, Debug)]
enum LoginFailure {
    Cancelled,
    TimedOut,
    Aws(String),
    Changed,
    Closing,
    NotFound(IntegrationId),
    Secret(String),
    Io(std::io::ErrorKind, String),
    /// Any other error, as its text. Error text holds no secret.
    Other(String),
}

impl LoginFailure {
    /// The failure of `error`, for the requests that waited for the login.
    fn of(error: &Error) -> LoginFailure {
        match error {
            Error::SsoLoginCancelled => LoginFailure::Cancelled,
            Error::SsoLoginTimeout => LoginFailure::TimedOut,
            Error::Aws(m) => LoginFailure::Aws(m.clone()),
            Error::IntegrationChanged => LoginFailure::Changed,
            Error::Closing => LoginFailure::Closing,
            Error::IntegrationNotFound(id) => LoginFailure::NotFound(*id),
            Error::Secret(m) => LoginFailure::Secret(m.clone()),
            Error::Io(e) => LoginFailure::Io(e.kind(), e.to_string()),
            other => LoginFailure::Other(other.to_string()),
        }
    }

    fn to_error(&self) -> Error {
        match self {
            LoginFailure::Cancelled => Error::SsoLoginCancelled,
            LoginFailure::TimedOut => Error::SsoLoginTimeout,
            LoginFailure::Aws(m) | LoginFailure::Other(m) => Error::Aws(m.clone()),
            LoginFailure::Changed => Error::IntegrationChanged,
            LoginFailure::Closing => Error::Closing,
            LoginFailure::NotFound(id) => Error::IntegrationNotFound(*id),
            LoginFailure::Secret(m) => Error::Secret(m.clone()),
            LoginFailure::Io(kind, m) => Error::Io(std::io::Error::new(*kind, m.clone())),
        }
    }
}

/// The access token of a login, and when it ends. It is a secret: no `Debug`.
struct Token {
    access_token: String,
    expires_in: i32,
}

impl Leapp {
    /// The access token of the integration: the one in the secret store while it has more than
    /// `SSO_TOKEN_MARGIN` left, else a new one from a login.
    ///
    /// One login at a time for each integration (F45-D12). A request notes the `attempt` of the
    /// slot before it waits for it. If, after the wait, the attempt moved and there is no valid
    /// token, the request returns the failure of that login and does not start a second login.
    pub(crate) async fn sso_token(
        &self,
        id: IntegrationId,
        interaction: Interaction,
    ) -> Result<String> {
        if let Some(token) = self.valid_sso_token(id)? {
            return Ok(token);
        }
        // A refresh never logs in, and does not wait for a login that another request runs.
        if interaction == Interaction::Never {
            return Err(Error::SsoLoginNeeded(id));
        }
        let slot = self.login_slot(id);
        // `None`: a login runs now, so the attempt moves before this request gets the slot.
        let noted = slot.try_lock().ok().map(|s| s.attempt);
        let mut slot = slot.lock().await;
        if let Some(token) = self.valid_sso_token(id)? {
            return Ok(token);
        }
        if noted != Some(slot.attempt)
            && let Some(failure) = &slot.last_failure
        {
            return Err(failure.to_error());
        }
        // Set before the login: if the caller drops this future, no waiting request gets an old
        // failure.
        slot.attempt += 1;
        slot.last_failure = None;
        let result = self.login(id).await;
        if let Err(e) = &result {
            slot.last_failure = Some(LoginFailure::of(e));
        }
        result
    }

    /// The login slot of the integration.
    fn login_slot(&self, id: IntegrationId) -> Arc<tokio::sync::Mutex<LoginSlot>> {
        self.logins.lock().unwrap().entry(id).or_default().clone()
    }

    /// The access token in the secret store, if the workspace says that it has more than
    /// `SSO_TOKEN_MARGIN` left.
    fn valid_sso_token(&self, id: IntegrationId) -> Result<Option<String>> {
        let expiration = {
            let state = self.state.lock().unwrap();
            state
                .ws
                .integration(id)
                .ok_or(Error::IntegrationNotFound(id))?
                .access_token_expiration
        };
        // The keychain is read without the `state` lock.
        if token_is_usable(expiration, self.config.clock.now()) {
            self.config.secrets.get(&token_key(id))
        } else {
            Ok(None)
        }
    }

    /// Logs in to the integration with the device code (spec 11.4 steps 2 to 4):
    /// `RegisterClient`, `StartDeviceAuthorization`, the browser, then `CreateToken` until the
    /// user confirms the code. The device-code question runs while the poll runs; a cancel ends
    /// the login with `Error::SsoLoginCancelled`, and the end of the login drops the question
    /// (F45-D8). The new token goes in the secret store, its end in the workspace.
    ///
    /// A `RegisterClient` or `StartDeviceAuthorization` error gives `Error::Aws` with the message
    /// of AWS. Call it only through `sso_token`, which makes sure that one login runs at a time.
    async fn login(&self, id: IntegrationId) -> Result<String> {
        let (alias, portal_url, portal_region, generation) = {
            let state = self.state.lock().unwrap();
            if state.closing {
                return Err(Error::Closing);
            }
            let integration = state
                .ws
                .integration(id)
                .ok_or(Error::IntegrationNotFound(id))?;
            (
                integration.alias.clone(),
                integration.portal_url.clone(),
                integration.portal_region.clone(),
                login_generation(&state, id),
            )
        };
        let client = self.oidc_client(&portal_region);
        let registered = client
            .register_client()
            .client_name(CLIENT_NAME)
            .client_type(CLIENT_TYPE)
            .send()
            .await
            .map_err(|e| Error::Aws(aws_message(&e)))?;
        let client_id = registered.client_id().ok_or_else(|| missing("client ID"))?;
        let client_secret = registered
            .client_secret()
            .ok_or_else(|| missing("client secret"))?;
        let device = client
            .start_device_authorization()
            .client_id(client_id)
            .client_secret(client_secret)
            .start_url(&portal_url)
            .send()
            .await
            .map_err(|e| Error::Aws(aws_message(&e)))?;
        let device_code = device.device_code().ok_or_else(|| missing("device code"))?;
        let code = DeviceCode {
            integration_alias: alias,
            user_code: device
                .user_code()
                .ok_or_else(|| missing("user code"))?
                .to_string(),
            verification_uri_complete: device
                .verification_uri_complete()
                .or(device.verification_uri())
                .ok_or_else(|| missing("verification URL"))?
                .to_string(),
        };
        // The dialog shows the code and can open the URL again, so a failed open does not end
        // the login.
        crate::warn_dropped(
            "open the browser for the SSO login",
            self.config.opener.open_url(&code.verification_uri_complete),
        );

        let poll = self.poll_token(
            &client,
            client_id,
            client_secret,
            device_code,
            device.interval(),
            device.expires_in(),
        );
        let token = tokio::select! {
            biased;
            () = self.config.prompter.show_device_code(&code) => {
                return Err(Error::SsoLoginCancelled);
            }
            token = poll => token?,
        };
        let expiration = self
            .config
            .clock
            .now()
            .checked_add(SignedDuration::from_secs(token.expires_in.into()))
            .map_err(|_| Error::Aws("AWS returned an invalid token lifetime".into()))?;
        self.save_sso_token(id, &token.access_token, expiration, generation)?;
        Ok(token.access_token)
    }

    /// Calls `CreateToken` after each wait of `interval` seconds (5 s if it is 0 or less) until
    /// AWS gives the token (spec 11.4 step 4):
    /// - `AuthorizationPendingException`: the user did not confirm the code yet; poll again.
    /// - `SlowDownException`: the wait gets 5 s longer for the rest of this login.
    /// - Any other error: `Error::SsoLoginTimeout` (spec 11.4 step 5).
    /// - A wait that ends after `expires_in` seconds from the start: `Error::SsoLoginTimeout`.
    /// - After `shutdown`, no `CreateToken` call: `Error::Closing`.
    async fn poll_token(
        &self,
        client: &aws_sdk_ssooidc::Client,
        client_id: &str,
        client_secret: &str,
        device_code: &str,
        interval: i32,
        expires_in: i32,
    ) -> Result<Token> {
        let mut wait = u64::try_from(interval)
            .ok()
            .filter(|s| *s > 0)
            .map_or(DEFAULT_INTERVAL, Duration::from_secs);
        let deadline = self
            .config
            .clock
            .now()
            .checked_add(SignedDuration::from_secs(expires_in.into()))
            .map_err(|_| Error::Aws("AWS returned an invalid device code lifetime".into()))?;
        loop {
            self.config.sleeper.sleep(wait).await;
            if self.config.clock.now() > deadline {
                return Err(Error::SsoLoginTimeout);
            }
            if self.state.lock().unwrap().closing {
                return Err(Error::Closing);
            }
            let result = client
                .create_token()
                .client_id(client_id)
                .client_secret(client_secret)
                .grant_type(GRANT_TYPE)
                .device_code(device_code)
                .send()
                .await;
            match result {
                Ok(output) => {
                    let access_token = output
                        .access_token()
                        .ok_or_else(|| missing("access token"))?;
                    return Ok(Token {
                        access_token: access_token.to_string(),
                        expires_in: output.expires_in(),
                    });
                }
                Err(e) => match e.as_service_error() {
                    Some(e) if e.is_authorization_pending_exception() => {}
                    Some(e) if e.is_slow_down_exception() => wait += SLOW_DOWN_STEP,
                    _ => return Err(Error::SsoLoginTimeout),
                },
            }
        }
    }

    /// Keeps the access token of a login: writes it to the secret store and saves its end. It
    /// does both only if the integration still exists and its login generation is the one that
    /// the login noted at its start; else it returns `Error::IntegrationChanged` and keeps
    /// nothing.
    ///
    /// After `shutdown`, it writes nothing and returns `Error::Closing`: a `CreateToken` call that
    /// was in flight at `shutdown` can still give a token.
    ///
    /// The check and the keychain write are one step under `token_lock`. The `state` lock is held
    /// only for the short checks, never during the keychain write, which can wait for a macOS
    /// prompt.
    pub(crate) fn save_sso_token(
        &self,
        id: IntegrationId,
        token: &str,
        expiration: Timestamp,
        generation: u64,
    ) -> Result<()> {
        let _token = self.token_lock.lock().unwrap();
        {
            let state = self.state.lock().unwrap();
            if state.closing {
                return Err(Error::Closing);
            }
            check_login(&state, id, generation)?;
        }
        // No lock but `token_lock` is held here.
        self.config.secrets.set(&token_key(id), token)?;
        let mut state = self.state.lock().unwrap();
        // The generation cannot change while `token_lock` is held; a delete of the integration
        // can.
        if let Err(e) = check_login(&state, id, generation) {
            drop(state);
            crate::warn_dropped(
                "delete the SSO token of a login that ended",
                self.config.secrets.delete(&token_key(id)),
            );
            return Err(e);
        }
        let mut next = state.ws.clone();
        let integration = next
            .integrations
            .iter_mut()
            .find(|i| i.id == id)
            .expect("check_login found the integration");
        integration.access_token_expiration = Some(expiration);
        if let Err(e) = store::save(&self.workspace_path, &next) {
            // No token without its expiration in the workspace. The keychain delete runs
            // without the `state` lock.
            drop(state);
            crate::warn_dropped(
                "delete the SSO token after a failed save",
                self.config.secrets.delete(&token_key(id)),
            );
            return Err(e);
        }
        state.ws = next;
        Ok(())
    }

    /// Forgets the access token `token` of the integration after AWS refused it (F45-D9): it
    /// deletes the token from the secret store and clears `access_token_expiration`, so that the
    /// next `sso_token` logs in and the integration shows as offline until then.
    ///
    /// It does this only if the secret store still holds `token`. If another request logged in
    /// after `token` was read, the new token stays. The check and the delete are one step under
    /// `token_lock`, which `save_sso_token` also holds. The `state` lock is not held during the
    /// keychain calls.
    pub(crate) fn forget_sso_token(&self, id: IntegrationId, token: &str) -> Result<()> {
        let _token = self.token_lock.lock().unwrap();
        let key = token_key(id);
        // No lock but `token_lock` is held here.
        if self.config.secrets.get(&key)?.as_deref() != Some(token) {
            return Ok(());
        }
        self.config.secrets.delete(&key)?;
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        let Some(integration) = next.integrations.iter_mut().find(|i| i.id == id) else {
            return Ok(());
        };
        if integration.access_token_expiration.take().is_none() {
            return Ok(());
        }
        store::save(&self.workspace_path, &next)?;
        state.ws = next;
        Ok(())
    }

    /// Ends the login of the integration (the local part of a logout, F45-D3): it bumps the login
    /// generation, so that a login or sync in flight keeps nothing, deletes the access token from
    /// the secret store and clears `access_token_expiration`.
    ///
    /// Returns the deleted token if it was still valid (its expiration is after now), so that the
    /// caller can send the `Logout` call with it. A token that is expired, missing or that the
    /// secret store cannot read gives `None`: no call is necessary or possible.
    ///
    /// All of this is one step under `token_lock`, which `save_sso_token` also holds: a token
    /// whose write waits now is deleted after that write, never before it. The `state` lock is
    /// not held during the keychain calls.
    pub(crate) fn end_sso_login(&self, id: IntegrationId) -> Result<Option<String>> {
        let _token = self.token_lock.lock().unwrap();
        let expiration = {
            let mut state = self.state.lock().unwrap();
            let expiration = state
                .ws
                .integration(id)
                .ok_or(Error::IntegrationNotFound(id))?
                .access_token_expiration;
            bump_login_generation(&mut state, id);
            expiration
        };
        let key = token_key(id);
        let valid = expiration.is_some_and(|e| self.config.clock.now() < e);
        // No lock but `token_lock` is held here. A token that cannot be read is still deleted.
        let token = if valid {
            self.config.secrets.get(&key).ok().flatten()
        } else {
            None
        };
        self.config.secrets.delete(&key)?;
        let mut state = self.state.lock().unwrap();
        let mut next = state.ws.clone();
        let Some(integration) = next.integrations.iter_mut().find(|i| i.id == id) else {
            return Ok(token);
        };
        if integration.access_token_expiration.take().is_some() {
            store::save(&self.workspace_path, &next)?;
            state.ws = next;
        }
        Ok(token)
    }

    /// An SSO-OIDC client in the portal region, with one try and a timeout (F45-D20).
    fn oidc_client(&self, region: &str) -> aws_sdk_ssooidc::Client {
        let mut config = aws_sdk_ssooidc::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(region.to_string()))
            .timeout_config(
                TimeoutConfig::builder()
                    .operation_timeout(SSO_TIMEOUT)
                    .build(),
            )
            .retry_config(RetryConfig::standard().with_max_attempts(1));
        if let Some(url) = &self.config.endpoints.sso_oidc {
            config = config.endpoint_url(url);
        }
        aws_sdk_ssooidc::Client::from_conf(config.build())
    }
}

/// Whether a login that started at `generation` may still keep its token.
fn check_login(state: &State, id: IntegrationId, generation: u64) -> Result<()> {
    if state.ws.integration(id).is_none() {
        return Err(Error::IntegrationNotFound(id));
    }
    if login_generation(state, id) != generation {
        return Err(Error::IntegrationChanged);
    }
    Ok(())
}

fn missing(what: &str) -> Error {
    Error::Aws(format!("AWS returned no {what}"))
}
