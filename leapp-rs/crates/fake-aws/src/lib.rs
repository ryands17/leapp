//! A fake AWS server for tests: STS, SSO-OIDC and the SSO portal.
//!
//! The pinned `aws-sdk-sts` uses the Query protocol: a form-encoded body with
//! `Action=<name>`. This server answers `GetSessionToken`, `AssumeRole` and `GetCallerIdentity`
//! in that protocol.
//!
//! The SSO-OIDC and SSO clients use REST-JSON: the method and the path name the operation. This
//! server answers `RegisterClient`, `StartDeviceAuthorization` and `CreateToken` (SSO-OIDC), and
//! `ListAccounts`, `ListAccountRoles`, `GetRoleCredentials` and `Logout` (SSO portal).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// One request that the server received.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub action: String,
    pub params: BTreeMap<String, String>,
    /// From the `Credential=` part of the SigV4 `Authorization` header.
    pub access_key_id: Option<String>,
    /// From the `x-amz-security-token` header (temporary credentials only).
    pub session_token: Option<String>,
    /// From the `x-amz-sso_bearer_token` header (SSO portal operations only).
    pub bearer_token: Option<String>,
    /// The time when the request arrived.
    pub at: Instant,
}

/// One account of the fake SSO portal, with the names of its roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeAccount {
    pub id: String,
    pub name: String,
    pub email: String,
    pub roles: Vec<String>,
}

impl FakeAccount {
    pub fn new(id: &str, name: &str, email: &str, roles: &[&str]) -> FakeAccount {
        FakeAccount {
            id: id.to_owned(),
            name: name.to_owned(),
            email: email.to_owned(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        }
    }
}

struct Failure {
    status: u16,
    code: String,
    message: String,
}

#[derive(Default)]
struct Inner {
    requests: Vec<Recorded>,
    failures: HashMap<String, VecDeque<Failure>>,
    delays: HashMap<String, VecDeque<Duration>>,
    issued: usize,
    /// Number of `AssumeRole` answers with keys so far.
    assumed: usize,
    account: Option<String>,
    /// Base URL of the server, for the verification URI.
    url: String,
    sso: Sso,
}

/// The state of the fake SSO-OIDC and SSO portal.
#[derive(Default)]
struct Sso {
    accounts: Vec<FakeAccount>,
    page_size: Option<usize>,
    device_interval: Option<i32>,
    device_expires_in: Option<i32>,
    token_expires_in: Option<i32>,
    /// Number of `RegisterClient`, `StartDeviceAuthorization`, `CreateToken` and
    /// `GetRoleCredentials` answers so far.
    clients: usize,
    devices: usize,
    tokens: usize,
    credentials: usize,
    /// The access tokens that work now: issued, and not revoked or logged out.
    valid_tokens: HashSet<String>,
}

type Shared = Arc<Mutex<Inner>>;

/// A local HTTP server that acts as AWS STS. It stops when dropped.
pub struct FakeAws {
    url: String,
    inner: Shared,
    task: tokio::task::JoinHandle<()>,
}

impl FakeAws {
    /// Start the server on `127.0.0.1` with a free port.
    pub async fn start() -> FakeAws {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake AWS port");
        let url = format!("http://{}", listener.local_addr().expect("local address"));
        let inner = Shared::default();
        inner.lock().unwrap().url = url.clone();
        let app = Router::new().fallback(handle).with_state(inner.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        FakeAws { url, inner, task }
    }

    /// Base URL, for example `http://127.0.0.1:41234`.
    pub fn url(&self) -> String {
        self.url.clone()
    }

    /// All requests so far, oldest first.
    pub fn requests(&self) -> Vec<Recorded> {
        self.inner.lock().unwrap().requests.clone()
    }

    /// Number of requests so far for `action`.
    pub fn count(&self, action: &str) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.requests.iter().filter(|r| r.action == action).count()
    }

    /// The next call of `action` gets an AWS error. Later calls work again.
    pub fn fail_next(&self, action: &str, status: u16, code: &str, message: &str) {
        let failure = Failure {
            status,
            code: code.to_owned(),
            message: message.to_owned(),
        };
        let mut inner = self.inner.lock().unwrap();
        inner
            .failures
            .entry(action.to_owned())
            .or_default()
            .push_back(failure);
    }

    /// The account number that `GetCallerIdentity` answers. Default `123456789012`.
    pub fn account(&self) -> String {
        account_of(&self.inner.lock().unwrap())
    }

    /// Change the account number that `GetCallerIdentity` answers.
    pub fn set_account(&self, account: &str) {
        self.inner.lock().unwrap().account = Some(account.to_owned());
    }

    /// The next call of `action` waits for `delay` before it gets its answer.
    pub fn delay_next(&self, action: &str, delay: Duration) {
        let mut inner = self.inner.lock().unwrap();
        inner
            .delays
            .entry(action.to_owned())
            .or_default()
            .push_back(delay);
    }

    /// Set the accounts and roles of the SSO portal. Default: no accounts.
    pub fn set_sso_accounts(&self, accounts: Vec<FakeAccount>) {
        self.inner.lock().unwrap().sso.accounts = accounts;
    }

    /// Set the most items in one page of `ListAccounts` and `ListAccountRoles`. A smaller
    /// `max_result` of the request wins. Default 30.
    pub fn set_sso_page_size(&self, n: usize) {
        self.inner.lock().unwrap().sso.page_size = Some(n);
    }

    /// Set the `interval` that `StartDeviceAuthorization` answers. Default 5.
    pub fn set_device_interval(&self, secs: i32) {
        self.inner.lock().unwrap().sso.device_interval = Some(secs);
    }

    /// Set the `expiresIn` that `StartDeviceAuthorization` answers. Default 600.
    pub fn set_device_expires_in(&self, secs: i32) {
        self.inner.lock().unwrap().sso.device_expires_in = Some(secs);
    }

    /// Set the `expiresIn` that `CreateToken` answers. Default 28800.
    pub fn set_token_expires_in(&self, secs: i32) {
        self.inner.lock().unwrap().sso.token_expires_in = Some(secs);
    }

    /// Revoke all SSO access tokens issued so far. The portal then answers
    /// `UnauthorizedException` for them. Tokens issued later work.
    pub fn revoke_sso_tokens(&self) {
        self.inner.lock().unwrap().sso.valid_tokens.clear();
    }
}

impl Drop for FakeAws {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn account_of(inner: &Inner) -> String {
    inner
        .account
        .clone()
        .unwrap_or_else(|| "123456789012".to_owned())
}

async fn handle(
    State(inner): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let at = Instant::now();
    match rest_json_action(&method, uri.path()) {
        Some(action) => handle_sso(inner, action, &uri, &headers, &body, at).await,
        None => handle_query(inner, &headers, &body, at).await,
    }
}

/// The REST-JSON operation of a method and a path, else `None` (then it is a Query request).
fn rest_json_action(method: &Method, path: &str) -> Option<&'static str> {
    let action = match (method.as_str(), path) {
        ("POST", "/client/register") => "RegisterClient",
        ("POST", "/device_authorization") => "StartDeviceAuthorization",
        ("POST", "/token") => "CreateToken",
        ("GET", "/assignment/accounts") => "ListAccounts",
        ("GET", "/assignment/roles") => "ListAccountRoles",
        ("GET", "/federation/credentials") => "GetRoleCredentials",
        ("POST", "/logout") => "Logout",
        _ => return None,
    };
    Some(action)
}

/// Answer a Query (STS) request.
async fn handle_query(inner: Shared, headers: &HeaderMap, body: &str, at: Instant) -> Response {
    let params = parse_form(body);
    let action = params.get("Action").cloned().unwrap_or_default();
    let access_key_id = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(access_key_from_authorization);
    let session_token = headers
        .get("x-amz-security-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let (failure, delay, n, account) = {
        let mut inner = inner.lock().unwrap();
        inner.requests.push(Recorded {
            action: action.clone(),
            params: params.clone(),
            access_key_id,
            session_token,
            bearer_token: None,
            at,
        });
        let failure = inner
            .failures
            .get_mut(&action)
            .and_then(VecDeque::pop_front);
        let delay = inner.delays.get_mut(&action).and_then(VecDeque::pop_front);
        let n = match action.as_str() {
            _ if failure.is_some() => 0,
            "GetSessionToken" => {
                inner.issued += 1;
                inner.issued
            }
            "AssumeRole" => {
                inner.assumed += 1;
                inner.assumed
            }
            _ => 0,
        };
        (failure, delay, n, account_of(&inner))
    };

    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    if let Some(f) = failure {
        let status = StatusCode::from_u16(f.status).unwrap_or(StatusCode::BAD_REQUEST);
        let xml = format!(
            "<ErrorResponse><Error><Type>Sender</Type><Code>{}</Code><Message>{}</Message></Error><RequestId>fake-err</RequestId></ErrorResponse>",
            f.code, f.message
        );
        return (status, [(header::CONTENT_TYPE, "text/xml")], xml).into_response();
    }
    if action == "GetCallerIdentity" {
        let xml = format!(
            r#"<GetCallerIdentityResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">
  <GetCallerIdentityResult>
    <Arn>arn:aws:iam::{account}:user/fake</Arn><UserId>AIDAFAKE</UserId><Account>{account}</Account>
  </GetCallerIdentityResult>
  <ResponseMetadata><RequestId>fake-id</RequestId></ResponseMetadata>
</GetCallerIdentityResponse>"#
        );
        return ([(header::CONTENT_TYPE, "text/xml")], xml).into_response();
    }
    if action == "AssumeRole" {
        return assume_role(&params, n);
    }
    if action != "GetSessionToken" {
        let xml = "<ErrorResponse><Error><Type>Sender</Type><Code>InvalidAction</Code><Message>The fake server does not know this action.</Message></Error><RequestId>fake-err</RequestId></ErrorResponse>";
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "text/xml")],
            xml,
        )
            .into_response();
    }

    let expiration = expiration(&params, 43200);
    let xml = format!(
        r#"<GetSessionTokenResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">
  <GetSessionTokenResult><Credentials>
    <AccessKeyId>ASIAFAKE{n:04}</AccessKeyId><SecretAccessKey>fake-secret-{n}</SecretAccessKey>
    <SessionToken>fake-token-{n}</SessionToken><Expiration>{expiration}</Expiration>
  </Credentials></GetSessionTokenResult>
  <ResponseMetadata><RequestId>fake-{n}</RequestId></ResponseMetadata>
</GetSessionTokenResponse>"#
    );
    ([(header::CONTENT_TYPE, "text/xml")], xml).into_response()
}

/// Answer a REST-JSON (SSO-OIDC or SSO portal) request.
async fn handle_sso(
    inner: Shared,
    action: &'static str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &str,
    at: Instant,
) -> Response {
    let mut params = parse_form(uri.query().unwrap_or(""));
    if let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(body) {
        for (key, value) in fields {
            match value {
                Value::String(s) => {
                    params.insert(key, s);
                }
                Value::Number(n) => {
                    params.insert(key, n.to_string());
                }
                _ => {}
            }
        }
    }
    let bearer_token = headers
        .get("x-amz-sso_bearer_token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let (outcome, delay) = {
        let mut inner = inner.lock().unwrap();
        inner.requests.push(Recorded {
            action: action.to_owned(),
            params: params.clone(),
            access_key_id: None,
            session_token: None,
            bearer_token: bearer_token.clone(),
            at,
        });
        let failure = inner.failures.get_mut(action).and_then(VecDeque::pop_front);
        let delay = inner.delays.get_mut(action).and_then(VecDeque::pop_front);
        let outcome = match failure {
            Some(f) => Err(f),
            None => sso_answer(&mut inner, action, &params, bearer_token.as_deref()),
        };
        (outcome, delay)
    };

    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    match outcome {
        Ok(Some(answer)) => (
            [(header::CONTENT_TYPE, "application/json")],
            answer.to_string(),
        )
            .into_response(),
        Ok(None) => StatusCode::OK.into_response(),
        Err(f) => rest_json_error(&f),
    }
}

/// The JSON answer of an SSO operation (`None` for an empty body), or the error of a check.
fn sso_answer(
    inner: &mut Inner,
    action: &str,
    params: &BTreeMap<String, String>,
    bearer_token: Option<&str>,
) -> Result<Option<Value>, Failure> {
    let now = jiff::Timestamp::now().as_second();
    let url = inner.url.clone();
    let sso = &mut inner.sso;
    let is_portal = matches!(
        action,
        "ListAccounts" | "ListAccountRoles" | "GetRoleCredentials" | "Logout"
    );
    if is_portal && !bearer_token.is_some_and(|t| sso.valid_tokens.contains(t)) {
        return Err(Failure {
            status: 401,
            code: "UnauthorizedException".to_owned(),
            message: "Session token not found or invalid".to_owned(),
        });
    }
    let answer = match action {
        "RegisterClient" => {
            sso.clients += 1;
            let n = sso.clients;
            json!({
                "clientId": format!("fake-client-{n}"),
                "clientSecret": format!("fake-client-secret-{n}"),
                "clientIdIssuedAt": now,
                "clientSecretExpiresAt": now + 90 * 86400,
            })
        }
        "StartDeviceAuthorization" => {
            sso.devices += 1;
            let n = sso.devices;
            json!({
                "deviceCode": format!("fake-device-{n}"),
                "userCode": "ABCD-EFGH",
                "verificationUri": format!("{url}/device"),
                "verificationUriComplete": format!("{url}/device?user_code=ABCD-EFGH"),
                "expiresIn": sso.device_expires_in.unwrap_or(600),
                "interval": sso.device_interval.unwrap_or(5),
            })
        }
        "CreateToken" => {
            sso.tokens += 1;
            let token = format!("fake-sso-access-{}", sso.tokens);
            sso.valid_tokens.insert(token.clone());
            json!({
                "accessToken": token,
                "tokenType": "Bearer",
                "expiresIn": sso.token_expires_in.unwrap_or(28800),
            })
        }
        "ListAccounts" => {
            let accounts: Vec<Value> = sso
                .accounts
                .iter()
                .map(|a| json!({"accountId": a.id, "accountName": a.name, "emailAddress": a.email}))
                .collect();
            let (page, next) = page_of(&accounts, params, sso.page_size)?;
            json!({"accountList": page, "nextToken": next})
        }
        "ListAccountRoles" => {
            let account = find_account(&sso.accounts, params)?;
            let roles: Vec<Value> = account
                .roles
                .iter()
                .map(|r| json!({"roleName": r, "accountId": account.id}))
                .collect();
            let (page, next) = page_of(&roles, params, sso.page_size)?;
            json!({"roleList": page, "nextToken": next})
        }
        "GetRoleCredentials" => {
            let account = find_account(&sso.accounts, params)?;
            let role = params.get("role_name").map(String::as_str).unwrap_or("");
            if !account.roles.iter().any(|r| r == role) {
                return Err(not_found());
            }
            sso.credentials += 1;
            let n = sso.credentials;
            json!({"roleCredentials": {
                "accessKeyId": format!("ASIASSO{n:04}"),
                "secretAccessKey": format!("fake-sso-secret-{n}"),
                "sessionToken": format!("fake-sso-token-{n}"),
                "expiration": (now + 3600) * 1000,
            }})
        }
        "Logout" => {
            if let Some(token) = bearer_token {
                sso.valid_tokens.remove(token);
            }
            return Ok(None);
        }
        _ => unreachable!("rest_json_action gives only the actions above"),
    };
    Ok(Some(answer))
}

/// The account that the `account_id` query names, else `ResourceNotFoundException`.
fn find_account<'a>(
    accounts: &'a [FakeAccount],
    params: &BTreeMap<String, String>,
) -> Result<&'a FakeAccount, Failure> {
    let id = params.get("account_id").map(String::as_str).unwrap_or("");
    accounts.iter().find(|a| a.id == id).ok_or_else(not_found)
}

fn not_found() -> Failure {
    Failure {
        status: 404,
        code: "ResourceNotFoundException".to_owned(),
        message: "The account or role does not exist.".to_owned(),
    }
}

/// One page of `items`: it starts at the `next_token` index and holds the smaller of the page
/// size and `max_result` items. The next token is the index of the next item, as text.
fn page_of(
    items: &[Value],
    params: &BTreeMap<String, String>,
    page_size: Option<usize>,
) -> Result<(Vec<Value>, Option<String>), Failure> {
    let invalid = || Failure {
        status: 400,
        code: "InvalidRequestException".to_owned(),
        message: "The next token or the max result is not valid.".to_owned(),
    };
    let start: usize = match params.get("next_token") {
        Some(t) => t.parse().map_err(|_| invalid())?,
        None => 0,
    };
    let mut size = page_size.unwrap_or(30);
    if let Some(max) = params.get("max_result") {
        size = size.min(max.parse().map_err(|_| invalid())?);
    }
    let start = start.min(items.len());
    let end = start.saturating_add(size.max(1)).min(items.len());
    let next = (end < items.len()).then(|| end.to_string());
    Ok((items[start..end].to_vec(), next))
}

/// A REST-JSON error. The SDK reads the code from the `x-amzn-ErrorType` header and the
/// message from `message`.
fn rest_json_error(f: &Failure) -> Response {
    let status = StatusCode::from_u16(f.status).unwrap_or(StatusCode::BAD_REQUEST);
    let body = json!({
        "__type": f.code,
        "message": f.message,
        "error": f.code,
        "error_description": f.message,
    });
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::HeaderName::from_static("x-amzn-errortype"),
                f.code.as_str(),
            ),
        ],
        body.to_string(),
    )
        .into_response()
}

/// The `AssumeRole` answer with the `n`th chained keys.
fn assume_role(params: &BTreeMap<String, String>, n: usize) -> Response {
    let expiration = expiration(params, 3600);
    let role_arn = params.get("RoleArn").map(String::as_str).unwrap_or("");
    let session_name = params
        .get("RoleSessionName")
        .map(String::as_str)
        .unwrap_or("");
    let assumed_arn = format!(
        "{}/{session_name}",
        role_arn.replacen(":role/", ":assumed-role/", 1)
    );
    let xml = format!(
        r#"<AssumeRoleResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/">
  <AssumeRoleResult>
    <Credentials>
      <AccessKeyId>ASIACHAIN{n:04}</AccessKeyId><SecretAccessKey>fake-chained-secret-{n}</SecretAccessKey>
      <SessionToken>fake-chained-token-{n}</SessionToken><Expiration>{expiration}</Expiration>
    </Credentials>
    <AssumedRoleUser><Arn>{assumed_arn}</Arn><AssumedRoleId>AROAFAKE:{session_name}</AssumedRoleId></AssumedRoleUser>
  </AssumeRoleResult>
  <ResponseMetadata><RequestId>fake-chained-{n}</RequestId></ResponseMetadata>
</AssumeRoleResponse>"#
    );
    ([(header::CONTENT_TYPE, "text/xml")], xml).into_response()
}

/// Now plus `DurationSeconds` (else `default_seconds`), in the format of STS.
fn expiration(params: &BTreeMap<String, String>, default_seconds: i64) -> String {
    let seconds: i64 = params
        .get("DurationSeconds")
        .and_then(|s| s.parse().ok())
        .unwrap_or(default_seconds);
    jiff::Timestamp::now()
        .checked_add(jiff::SignedDuration::from_secs(seconds))
        .expect("expiration is in range")
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Read the access key ID from `AWS4-HMAC-SHA256 Credential=<AKID>/...`.
fn access_key_from_authorization(value: &str) -> Option<String> {
    let rest = value.split("Credential=").nth(1)?;
    Some(rest.split('/').next()?.to_owned())
}

fn parse_form(body: &str) -> BTreeMap<String, String> {
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
