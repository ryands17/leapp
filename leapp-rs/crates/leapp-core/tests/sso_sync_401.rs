//! F4 sync after AWS refuses the access token (spec 4.1, F45-D9): a 401 of `ListAccounts` or
//! `ListAccountRoles` forgets the token, logs in again one time and syncs again. A second 401 is
//! returned. All calls go to `fake-aws`.

mod common;

use common::{Harness, no_progress, two_accounts};
use fake_aws::FakeAccount;
use leapp_core::{Error, IntegrationId, SessionKind, SyncReport};

const UNAUTHORIZED: &str = "Session token not found or invalid";

/// The requests of `action`, oldest first.
fn calls(h: &Harness, action: &str) -> Vec<fake_aws::Recorded> {
    h.fake
        .requests()
        .into_iter()
        .filter(|r| r.action == action)
        .collect()
}

fn token_of(h: &Harness, id: IntegrationId) -> Option<String> {
    h.secrets
        .snapshot()
        .get(&format!("sso-token-{id}"))
        .cloned()
}

/// The (account, role) of each SSO Role session, sorted.
fn roles(h: &Harness) -> Vec<(String, String)> {
    let mut roles: Vec<(String, String)> = h
        .leapp
        .workspace()
        .sessions
        .iter()
        .filter_map(|s| match &s.kind {
            SessionKind::SsoRole {
                account_id,
                role_name,
                ..
            } => Some((account_id.clone(), role_name.clone())),
            _ => None,
        })
        .collect();
    roles.sort();
    roles
}

/// Logs in and syncs `two_accounts`, then gives the portal one more role.
async fn synced_with_a_new_role() -> (Harness, IntegrationId) {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let mut accounts = two_accounts();
    accounts.push(FakeAccount::new(
        "333333333333",
        "test",
        "test@example.com",
        &["Admin"],
    ));
    h.fake.set_sso_accounts(accounts);
    (h, id)
}

fn unauthorized(h: &Harness, action: &str) {
    h.fake
        .fail_next(action, 401, "UnauthorizedException", UNAUTHORIZED);
}

const ONE_ADDED: SyncReport = SyncReport {
    added: 1,
    removed: 0,
    kept_back: 0,
};

#[tokio::test]
async fn a_sync_with_a_revoked_token_logs_in_again() {
    let (h, id) = synced_with_a_new_role().await;
    h.fake.revoke_sso_tokens();

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(report, ONE_ADDED);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    let lists = calls(&h, "ListAccounts");
    assert_eq!(lists.len(), 3);
    assert_eq!(lists[1].bearer_token.as_deref(), Some("fake-sso-access-1"));
    assert_eq!(lists[2].bearer_token.as_deref(), Some("fake-sso-access-2"));
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
    assert!(roles(&h).contains(&("333333333333".into(), "Admin".into())));
    assert!(
        h.leapp
            .workspace()
            .integration(id)
            .unwrap()
            .access_token_expiration
            .is_some()
    );
}

#[tokio::test]
async fn a_401_of_list_account_roles_logs_in_again() {
    let (h, id) = synced_with_a_new_role().await;
    unauthorized(&h, "ListAccountRoles");

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(report, ONE_ADDED);
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-2"));
}

#[tokio::test]
async fn a_second_401_fails_the_sync() {
    let (h, id) = synced_with_a_new_role().await;
    let before = roles(&h);
    unauthorized(&h, "ListAccounts");
    unauthorized(&h, "ListAccounts");

    let err = h
        .leapp
        .sync_integration(id, &no_progress)
        .await
        .unwrap_err();

    match err {
        Error::Aws(m) => assert_eq!(m, UNAUTHORIZED),
        other => panic!("expected an AWS error, got {other:?}"),
    }
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 2);
    assert_eq!(h.fake.count("ListAccounts"), 3);
    assert_eq!(roles(&h), before);
}

#[tokio::test]
async fn another_list_error_does_not_log_in() {
    let (h, id) = synced_with_a_new_role().await;
    h.fake
        .fail_next("ListAccounts", 403, "ForbiddenException", "no access");

    let err = h
        .leapp
        .sync_integration(id, &no_progress)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("no access"), "{err}");
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(token_of(&h, id).as_deref(), Some("fake-sso-access-1"));
}
