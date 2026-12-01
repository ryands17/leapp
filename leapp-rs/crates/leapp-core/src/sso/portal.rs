//! The calls to the AWS SSO portal: accounts, roles and role credentials. Each call sends the
//! access token; no call puts it in an error.

use aws_sdk_sso::config::retry::RetryConfig;
use aws_sdk_sso::config::timeout::TimeoutConfig;
use aws_sdk_sso::config::{BehaviorVersion, Region};
use aws_sdk_sso::operation::get_role_credentials::GetRoleCredentialsError;
use aws_sdk_sso::operation::list_account_roles::ListAccountRolesError;
use aws_sdk_sso::operation::list_accounts::ListAccountsError;
use jiff::Timestamp;

use super::throttle::Throttle;
use super::{SSO_PAGE_SIZE, SSO_RETRY_BACKOFF, SSO_TIMEOUT};
use crate::Leapp;
use crate::error::{Error, Result, aws_message};

/// An account of the portal.
pub(crate) struct PortalAccount {
    pub id: String,
    pub name: String,
    pub email: String,
}

/// The temporary credentials of a role. They are secrets: no `Debug`.
pub(crate) struct RoleKeys {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    pub expiration: Timestamp,
}

impl Leapp {
    /// An SSO portal client in the portal region, with one try and a timeout (F45-D20).
    pub(crate) fn portal_client(&self, region: &str) -> aws_sdk_sso::Client {
        let mut config = aws_sdk_sso::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(region.to_string()))
            .timeout_config(
                TimeoutConfig::builder()
                    .operation_timeout(SSO_TIMEOUT)
                    .build(),
            )
            .retry_config(RetryConfig::standard().with_max_attempts(1));
        if let Some(url) = &self.config.endpoints.sso {
            config = config.endpoint_url(url);
        }
        aws_sdk_sso::Client::from_conf(config.build())
    }
}

/// The result of a portal list call that AWS answered.
pub(crate) enum Listed<T> {
    Items(T),
    /// AWS refused the access token (`UnauthorizedException`, HTTP 401). The error holds the
    /// message of AWS. A new login can fix this (spec 4.1, F45-D9).
    Unauthorized(Error),
}

/// All accounts of the portal, page by page (`SSO_PAGE_SIZE`). An `UnauthorizedException`
/// gives `Listed::Unauthorized`; each other error is `Err`.
pub(crate) async fn list_accounts(
    client: &aws_sdk_sso::Client,
    token: &str,
) -> Result<Listed<Vec<PortalAccount>>> {
    let mut accounts = Vec::new();
    let mut next_token = None;
    loop {
        let sent = client
            .list_accounts()
            .access_token(token)
            .max_results(SSO_PAGE_SIZE)
            .set_next_token(next_token)
            .send()
            .await;
        let page = match sent {
            Ok(page) => page,
            Err(e) => {
                let error = Error::Aws(aws_message(&e));
                let unauthorized = e
                    .as_service_error()
                    .is_some_and(ListAccountsError::is_unauthorized_exception);
                return if unauthorized {
                    Ok(Listed::Unauthorized(error))
                } else {
                    Err(error)
                };
            }
        };
        for a in page.account_list() {
            let Some(id) = a.account_id() else { continue };
            accounts.push(PortalAccount {
                id: id.to_string(),
                name: a.account_name().unwrap_or(id).to_string(),
                email: a.email_address().unwrap_or_default().to_string(),
            });
        }
        next_token = next_page(page.next_token());
        if next_token.is_none() {
            return Ok(Listed::Items(accounts));
        }
    }
}

/// The names of all roles of `account_id`, page by page (`SSO_PAGE_SIZE`). Each call, each page
/// and each retry, first passes `throttle`. A `TooManyRequestsException` is retried after each
/// wait of `SSO_RETRY_BACKOFF`; the throttle error after the last wait is returned. Other errors
/// are not retried (F45-D2). An `UnauthorizedException` gives `Listed::Unauthorized`.
pub(crate) async fn list_roles(
    client: &aws_sdk_sso::Client,
    token: &str,
    account_id: &str,
    throttle: &Throttle,
) -> Result<Listed<Vec<String>>> {
    let mut roles = Vec::new();
    let mut next_token = None;
    loop {
        let mut backoff = SSO_RETRY_BACKOFF.iter();
        let page = loop {
            throttle.acquire().await;
            let sent = client
                .list_account_roles()
                .access_token(token)
                .account_id(account_id)
                .max_results(SSO_PAGE_SIZE)
                .set_next_token(next_token.clone())
                .send()
                .await;
            match sent {
                Ok(page) => break page,
                Err(e) => {
                    if e.as_service_error()
                        .is_some_and(ListAccountRolesError::is_unauthorized_exception)
                    {
                        return Ok(Listed::Unauthorized(Error::Aws(aws_message(&e))));
                    }
                    let throttled = e
                        .as_service_error()
                        .is_some_and(ListAccountRolesError::is_too_many_requests_exception);
                    match backoff.next() {
                        Some(&wait) if throttled => tokio::time::sleep(wait).await,
                        _ => return Err(Error::Aws(aws_message(&e))),
                    }
                }
            }
        };
        roles.extend(
            page.role_list()
                .iter()
                .filter_map(|r| r.role_name())
                .map(str::to_string),
        );
        next_token = next_page(page.next_token());
        if next_token.is_none() {
            return Ok(Listed::Items(roles));
        }
    }
}

/// The result of a `GetRoleCredentials` call that AWS answered.
pub(crate) enum RoleCall {
    Keys(RoleKeys),
    /// AWS refused the access token (`UnauthorizedException`, HTTP 401). The error holds the
    /// message of AWS. A new login can fix this (F45-D9).
    Unauthorized(Error),
}

/// The temporary credentials of `role_name` in `account_id` (`GetRoleCredentials`). An
/// `UnauthorizedException` gives `RoleCall::Unauthorized`; each other error is `Err`.
pub(crate) async fn role_credentials(
    client: &aws_sdk_sso::Client,
    token: &str,
    account_id: &str,
    role_name: &str,
) -> Result<RoleCall> {
    let sent = client
        .get_role_credentials()
        .access_token(token)
        .account_id(account_id)
        .role_name(role_name)
        .send()
        .await;
    let output = match sent {
        Ok(output) => output,
        Err(e) => {
            let error = Error::Aws(aws_message(&e));
            let unauthorized = e
                .as_service_error()
                .is_some_and(GetRoleCredentialsError::is_unauthorized_exception);
            return if unauthorized {
                Ok(RoleCall::Unauthorized(error))
            } else {
                Err(error)
            };
        }
    };
    let no_credentials = || Error::Aws("AWS returned no credentials".into());
    let keys = output.role_credentials().ok_or_else(no_credentials)?;
    let part = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .ok_or_else(no_credentials)
    };
    Ok(RoleCall::Keys(RoleKeys {
        access_key_id: part(keys.access_key_id())?,
        secret_access_key: part(keys.secret_access_key())?,
        session_token: part(keys.session_token())?,
        expiration: Timestamp::from_millisecond(keys.expiration())
            .map_err(|_| Error::Aws("AWS returned an invalid expiration time".into()))?,
    }))
}

/// The token of the next page, if there is one.
fn next_page(token: Option<&str>) -> Option<String> {
    token.filter(|t| !t.is_empty()).map(str::to_string)
}
