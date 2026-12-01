use std::time::Duration;

use fake_aws::{FakeAccount, FakeAws};

fn oidc(fake: &FakeAws) -> aws_sdk_ssooidc::Client {
    let conf = aws_sdk_ssooidc::Config::builder()
        .behavior_version(aws_config::BehaviorVersion::latest())
        .region(aws_sdk_ssooidc::config::Region::new("eu-west-1"))
        .endpoint_url(fake.url())
        // One attempt, as core uses (F45-D20): else the SDK retries a throttle error.
        .retry_config(aws_sdk_ssooidc::config::retry::RetryConfig::standard().with_max_attempts(1))
        .build();
    aws_sdk_ssooidc::Client::from_conf(conf)
}

fn portal(fake: &FakeAws) -> aws_sdk_sso::Client {
    let conf = aws_sdk_sso::Config::builder()
        .behavior_version(aws_config::BehaviorVersion::latest())
        .region(aws_sdk_sso::config::Region::new("eu-west-1"))
        .endpoint_url(fake.url())
        // One attempt, as core uses (F45-D20): else the SDK retries a throttle error.
        .retry_config(aws_sdk_sso::config::retry::RetryConfig::standard().with_max_attempts(1))
        .build();
    aws_sdk_sso::Client::from_conf(conf)
}

const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Run the device flow and give the access token.
async fn log_in(fake: &FakeAws) -> String {
    let oidc = oidc(fake);
    let client = oidc
        .register_client()
        .client_name("leapp-rs")
        .client_type("public")
        .send()
        .await
        .unwrap();
    let device = oidc
        .start_device_authorization()
        .client_id(client.client_id().unwrap())
        .client_secret(client.client_secret().unwrap())
        .start_url("https://example.awsapps.com/start")
        .send()
        .await
        .unwrap();
    let token = oidc
        .create_token()
        .client_id(client.client_id().unwrap())
        .client_secret(client.client_secret().unwrap())
        .grant_type(GRANT)
        .device_code(device.device_code().unwrap())
        .send()
        .await
        .unwrap();
    token.access_token().unwrap().to_owned()
}

fn two_accounts() -> Vec<FakeAccount> {
    vec![
        FakeAccount::new(
            "111111111111",
            "dev",
            "dev@example.com",
            &["Admin", "ReadOnly"],
        ),
        FakeAccount::new(
            "222222222222",
            "prod",
            "prod@example.com",
            &["Admin", "ReadOnly"],
        ),
    ]
}

fn param<'a>(r: &'a fake_aws::Recorded, key: &str) -> Option<&'a str> {
    r.params.get(key).map(String::as_str)
}

#[tokio::test]
async fn the_device_flow_answers_in_order() {
    let fake = FakeAws::start().await;
    let oidc = oidc(&fake);

    let client = oidc
        .register_client()
        .client_name("leapp-rs")
        .client_type("public")
        .send()
        .await
        .unwrap();
    assert_eq!(client.client_id(), Some("fake-client-1"));
    assert_eq!(client.client_secret(), Some("fake-client-secret-1"));
    let now = jiff::Timestamp::now().as_second();
    let left = client.client_secret_expires_at() - now;
    assert!(
        (90 * 86400 - 10..=90 * 86400 + 10).contains(&left),
        "{left}"
    );

    let device = oidc
        .start_device_authorization()
        .client_id("fake-client-1")
        .client_secret("fake-client-secret-1")
        .start_url("https://example.awsapps.com/start")
        .send()
        .await
        .unwrap();
    assert_eq!(device.user_code(), Some("ABCD-EFGH"));
    assert_eq!(device.device_code(), Some("fake-device-1"));
    assert_eq!(device.interval(), 5);
    assert_eq!(device.expires_in(), 600);
    assert_eq!(
        device.verification_uri_complete(),
        Some(format!("{}/device?user_code=ABCD-EFGH", fake.url()).as_str())
    );

    let token = oidc
        .create_token()
        .client_id("fake-client-1")
        .client_secret("fake-client-secret-1")
        .grant_type(GRANT)
        .device_code("fake-device-1")
        .send()
        .await
        .unwrap();
    assert_eq!(token.access_token(), Some("fake-sso-access-1"));
    assert_eq!(token.token_type(), Some("Bearer"));
    assert_eq!(token.expires_in(), 28800);

    let r = fake.requests();
    let actions: Vec<&str> = r.iter().map(|r| r.action.as_str()).collect();
    assert_eq!(
        actions,
        ["RegisterClient", "StartDeviceAuthorization", "CreateToken"]
    );
    assert_eq!(param(&r[0], "clientName"), Some("leapp-rs"));
    assert_eq!(param(&r[0], "clientType"), Some("public"));
    assert_eq!(
        param(&r[1], "startUrl"),
        Some("https://example.awsapps.com/start")
    );
    assert_eq!(param(&r[2], "grantType"), Some(GRANT));
    assert_eq!(param(&r[2], "deviceCode"), Some("fake-device-1"));
}

#[tokio::test]
async fn the_device_settings_change_the_answers() {
    let fake = FakeAws::start().await;
    fake.set_device_interval(1);
    fake.set_device_expires_in(30);
    fake.set_token_expires_in(120);
    let oidc = oidc(&fake);
    let device = oidc
        .start_device_authorization()
        .client_id("c")
        .client_secret("s")
        .start_url("https://example.awsapps.com/start")
        .send()
        .await
        .unwrap();
    assert_eq!(device.interval(), 1);
    assert_eq!(device.expires_in(), 30);
    let token = oidc
        .create_token()
        .client_id("c")
        .client_secret("s")
        .grant_type(GRANT)
        .device_code("fake-device-1")
        .send()
        .await
        .unwrap();
    assert_eq!(token.expires_in(), 120);
}

#[tokio::test]
async fn a_pending_error_is_an_authorization_pending_exception() {
    let fake = FakeAws::start().await;
    let oidc = oidc(&fake);
    let call = || {
        oidc.create_token()
            .client_id("fake-client-1")
            .client_secret("fake-client-secret-1")
            .grant_type(GRANT)
            .device_code("fake-device-1")
            .send()
    };

    fake.fail_next(
        "CreateToken",
        400,
        "AuthorizationPendingException",
        "pending",
    );
    let err = call().await.unwrap_err().into_service_error();
    assert!(err.is_authorization_pending_exception(), "{err:?}");
    let token = call().await.unwrap();
    assert_eq!(token.access_token(), Some("fake-sso-access-1"));

    fake.fail_next("CreateToken", 400, "SlowDownException", "slow down");
    let err = call().await.unwrap_err().into_service_error();
    assert!(err.is_slow_down_exception(), "{err:?}");
    let token = call().await.unwrap();
    assert_eq!(token.access_token(), Some("fake-sso-access-2"));
    assert_eq!(fake.count("CreateToken"), 4);
}

#[tokio::test]
async fn the_portal_pages_accounts_and_roles() {
    let fake = FakeAws::start().await;
    fake.set_sso_accounts(two_accounts());
    fake.set_sso_page_size(1);
    let token = log_in(&fake).await;
    let sso = portal(&fake);

    let mut accounts = Vec::new();
    let mut pages = 0;
    let mut next: Option<String> = None;
    loop {
        let out = sso
            .list_accounts()
            .access_token(&token)
            .max_results(30)
            .set_next_token(next.clone())
            .send()
            .await
            .unwrap();
        pages += 1;
        for a in out.account_list() {
            accounts.push((
                a.account_id().unwrap().to_owned(),
                a.account_name().unwrap().to_owned(),
                a.email_address().unwrap().to_owned(),
            ));
        }
        next = out.next_token().map(str::to_owned);
        if next.is_none() {
            break;
        }
    }
    assert_eq!(pages, 2);
    assert_eq!(
        accounts,
        [
            (
                "111111111111".to_owned(),
                "dev".to_owned(),
                "dev@example.com".to_owned()
            ),
            (
                "222222222222".to_owned(),
                "prod".to_owned(),
                "prod@example.com".to_owned()
            ),
        ]
    );
    let lists: Vec<_> = fake
        .requests()
        .into_iter()
        .filter(|r| r.action == "ListAccounts")
        .collect();
    assert_eq!(lists.len(), 2);
    assert_eq!(param(&lists[0], "max_result"), Some("30"));
    assert_eq!(param(&lists[0], "next_token"), None);
    assert_eq!(param(&lists[1], "next_token"), Some("1"));
    assert_eq!(lists[1].bearer_token.as_deref(), Some(token.as_str()));

    // Without a page size, `max_result` limits the page.
    fake.set_sso_page_size(30);
    let out = sso
        .list_account_roles()
        .access_token(&token)
        .account_id("222222222222")
        .max_results(1)
        .send()
        .await
        .unwrap();
    let roles: Vec<_> = out
        .role_list()
        .iter()
        .map(|r| (r.role_name().unwrap(), r.account_id().unwrap()))
        .collect();
    assert_eq!(roles, [("Admin", "222222222222")]);
    assert_eq!(out.next_token(), Some("1"));
    let out = sso
        .list_account_roles()
        .access_token(&token)
        .account_id("222222222222")
        .max_results(1)
        .next_token("1")
        .send()
        .await
        .unwrap();
    assert_eq!(out.role_list()[0].role_name(), Some("ReadOnly"));
    assert_eq!(out.next_token(), None);
    let roles = fake
        .requests()
        .into_iter()
        .filter(|r| r.action == "ListAccountRoles")
        .collect::<Vec<_>>();
    assert_eq!(param(&roles[0], "account_id"), Some("222222222222"));

    let err = sso
        .list_account_roles()
        .access_token(&token)
        .account_id("999999999999")
        .send()
        .await
        .unwrap_err()
        .into_service_error();
    assert!(err.is_resource_not_found_exception(), "{err:?}");
}

#[tokio::test]
async fn role_credentials_need_a_valid_token() {
    let fake = FakeAws::start().await;
    fake.set_sso_accounts(two_accounts());
    let token = log_in(&fake).await;
    let sso = portal(&fake);
    let call = |token: String, role: &'static str| {
        sso.get_role_credentials()
            .access_token(token)
            .account_id("111111111111")
            .role_name(role)
            .send()
    };

    let out = call(token.clone(), "Admin").await.unwrap();
    let c = out.role_credentials().unwrap();
    assert_eq!(c.access_key_id(), Some("ASIASSO0001"));
    assert_eq!(c.secret_access_key(), Some("fake-sso-secret-1"));
    assert_eq!(c.session_token(), Some("fake-sso-token-1"));
    let want = (jiff::Timestamp::now().as_second() + 3600) * 1000;
    let off = (c.expiration() - want).abs();
    assert!(off <= 5000, "expiration {} is {off} ms off", c.expiration());
    let r = fake.requests().pop().unwrap();
    assert_eq!(param(&r, "role_name"), Some("Admin"));
    assert_eq!(param(&r, "account_id"), Some("111111111111"));

    let err = call(token.clone(), "Nope")
        .await
        .unwrap_err()
        .into_service_error();
    assert!(err.is_resource_not_found_exception(), "{err:?}");

    let err = call("bad".to_owned(), "Admin")
        .await
        .unwrap_err()
        .into_service_error();
    assert!(err.is_unauthorized_exception(), "{err:?}");

    sso.logout().access_token(&token).send().await.unwrap();
    assert_eq!(fake.count("Logout"), 1);
    let err = call(token.clone(), "Admin")
        .await
        .unwrap_err()
        .into_service_error();
    assert!(err.is_unauthorized_exception(), "{err:?}");
    let err = sso
        .list_accounts()
        .access_token(&token)
        .send()
        .await
        .unwrap_err()
        .into_service_error();
    assert!(err.is_unauthorized_exception(), "{err:?}");
}

#[tokio::test]
async fn revoke_sso_tokens_makes_issued_tokens_fail() {
    let fake = FakeAws::start().await;
    fake.set_sso_accounts(two_accounts());
    let token = log_in(&fake).await;
    let sso = portal(&fake);
    sso.list_accounts()
        .access_token(&token)
        .send()
        .await
        .unwrap();

    fake.revoke_sso_tokens();
    let err = sso
        .list_accounts()
        .access_token(&token)
        .send()
        .await
        .unwrap_err()
        .into_service_error();
    assert!(err.is_unauthorized_exception(), "{err:?}");

    // A new login gives a token that works.
    let token = log_in(&fake).await;
    sso.list_accounts()
        .access_token(&token)
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn throttling_is_a_too_many_requests_exception() {
    let fake = FakeAws::start().await;
    fake.set_sso_accounts(two_accounts());
    let token = log_in(&fake).await;
    let sso = portal(&fake);
    fake.fail_next("ListAccountRoles", 429, "TooManyRequestsException", "slow");
    let call = || {
        sso.list_account_roles()
            .access_token(&token)
            .account_id("111111111111")
            .send()
    };
    let err = call().await.unwrap_err().into_service_error();
    assert!(err.is_too_many_requests_exception(), "{err:?}");
    assert_eq!(err.meta().message(), Some("slow"));
    assert_eq!(call().await.unwrap().role_list().len(), 2);
    assert_eq!(fake.count("ListAccountRoles"), 2);
}

#[tokio::test]
async fn requests_record_their_arrival_time() {
    let fake = FakeAws::start().await;
    fake.set_sso_accounts(two_accounts());
    let token = log_in(&fake).await;
    let sso = portal(&fake);
    // The first call waits 200 ms in the fake, so the second call arrives at least 200 ms
    // after the first.
    fake.delay_next("ListAccounts", Duration::from_millis(200));
    sso.list_accounts()
        .access_token(&token)
        .send()
        .await
        .unwrap();
    sso.list_accounts()
        .access_token(&token)
        .send()
        .await
        .unwrap();

    let lists: Vec<_> = fake
        .requests()
        .into_iter()
        .filter(|r| r.action == "ListAccounts")
        .collect();
    assert_eq!(lists.len(), 2);
    let gap = lists[1].at.duration_since(lists[0].at);
    assert!(gap >= Duration::from_millis(200), "{gap:?}");
}
