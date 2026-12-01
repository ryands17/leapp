//! F4 sync (spec 11.4 step 5, design 4.1): paging, progress, the in-place diff, busy sessions,
//! the throttle of `ListAccountRoles` with its backoff, and `sync_all`. All calls go to
//! `fake-aws`. The throttle tests read the real arrival times in the log of the fake (F45-D2).

mod common;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::{Harness, no_progress, two_accounts};
use fake_aws::FakeAccount;
use leapp_core::{
    Error, IntegrationId, NewIamRoleChained, NewIntegration, SecretStore, SessionId, SessionKind,
    SessionStatus, Settings, SyncProgress, SyncReport,
};

const MINE: &str = "[default]\naws_access_key_id = MYKEY\naws_secret_access_key = MYSECRET\n";
const SECOND: Duration = Duration::from_secs(1);

fn param<'a>(r: &'a fake_aws::Recorded, key: &str) -> Option<&'a str> {
    r.params.get(key).map(String::as_str)
}

/// The requests of `action`, oldest first.
fn calls(h: &Harness, action: &str) -> Vec<fake_aws::Recorded> {
    h.fake
        .requests()
        .into_iter()
        .filter(|r| r.action == action)
        .collect()
}

/// The SSO Role session of `account` and `role`, if there is one.
fn find(h: &Harness, account: &str, role: &str) -> Option<SessionId> {
    h.leapp
        .workspace()
        .sessions
        .iter()
        .find(|s| {
            matches!(&s.kind, SessionKind::SsoRole { account_id, role_name, .. }
                if account_id == account && role_name == role)
        })
        .map(|s| s.id)
}

fn sso_session(h: &Harness, account: &str, role: &str) -> SessionId {
    find(h, account, role).unwrap_or_else(|| panic!("no session for {account}/{role}"))
}

/// `two_accounts` with a changed account `111111111111` and the roles of `222222222222`.
fn accounts(prod: (&str, &str, &[&str]), dev_roles: &[&str]) -> Vec<FakeAccount> {
    vec![
        FakeAccount::new("111111111111", prod.0, prod.1, prod.2),
        FakeAccount::new("222222222222", "dev", "dev@example.com", dev_roles),
    ]
}

/// `n` accounts with the role `Admin` each.
fn many_accounts(n: usize) -> Vec<FakeAccount> {
    (0..n)
        .map(|i| {
            let id = format!("{:012}", 100_000_000_000 + i);
            FakeAccount::new(&id, &format!("acct-{i}"), "a@example.com", &["Admin"])
        })
        .collect()
}

/// Logs in and syncs `two_accounts`.
async fn synced() -> (Harness, IntegrationId) {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    (h, id)
}

/// Logs in with a sync of no accounts, so that the log holds only the login calls.
async fn logged_in() -> (Harness, IntegrationId) {
    let (h, _clock) = Harness::with_manual_clock().await;
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    (h, id)
}

/// No 6 `ListAccountRoles` calls arrived in less than 1 s (spec F4: at most 5 per second), with a
/// margin of 150 ms for a late first call on a loaded host. The throttle unit tests
/// (`sso/throttle.rs`) hold the exact rule (a window of 1.1 s). A throttle with no limit still
/// fails here: its calls arrive within about 0.1 s.
fn assert_five_per_second(h: &Harness) {
    let at: Vec<Instant> = calls(h, "ListAccountRoles").iter().map(|r| r.at).collect();
    assert!(at.len() > 5, "the test needs more than 5 calls");
    for i in 0..at.len() - 5 {
        let gap = at[i + 5] - at[i];
        assert!(
            gap >= SECOND - Duration::from_millis(150),
            "calls {i} and {} are {gap:?} apart",
            i + 5
        );
    }
}

#[tokio::test]
async fn sync_follows_paging_on_both_calls() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.fake.set_sso_page_size(1);
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    let ws = h.leapp.workspace();
    let names: Vec<&str> = ws.sessions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["prod", "prod", "dev", "dev"]);
    assert!(find(&h, "111111111111", "ReadOnly").is_some());
    assert!(find(&h, "222222222222", "Deploy").is_some());
    assert_eq!(h.fake.count("ListAccounts"), 2);
    assert_eq!(h.fake.count("ListAccountRoles"), 4);
    let list = calls(&h, "ListAccounts");
    assert_eq!(param(&list[0], "next_token"), None);
    assert_eq!(param(&list[1], "next_token"), Some("1"));
    let roles = calls(&h, "ListAccountRoles");
    let pages: Vec<(Option<&str>, Option<&str>)> = roles
        .iter()
        .map(|r| (param(r, "account_id"), param(r, "next_token")))
        .collect();
    assert_eq!(
        pages,
        [
            (Some("111111111111"), None),
            (Some("111111111111"), Some("1")),
            (Some("222222222222"), None),
            (Some("222222222222"), Some("1")),
        ]
    );
}

#[tokio::test]
async fn sync_reports_progress() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    let seen = Mutex::new(Vec::new());

    h.leapp
        .sync_integration(id, &|p: SyncProgress| {
            assert_eq!(p.integration_id, id);
            seen.lock().unwrap().push((p.done, p.total));
        })
        .await
        .unwrap();

    assert_eq!(*seen.lock().unwrap(), [(1, 2), (2, 2)]);
}

#[tokio::test]
async fn a_resync_removes_a_gone_role_and_keeps_the_rest() {
    let (h, id) = synced().await;
    let admin = sso_session(&h, "111111111111", "Admin");
    h.leapp.change_region(admin, "us-west-2").await.unwrap();
    h.leapp.change_profile(admin, "ci").await.unwrap();
    h.fake.set_sso_accounts(accounts(
        ("prod", "prod@example.com", &["Admin", "ReadOnly"]),
        &["Admin"],
    ));

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(
        report,
        SyncReport {
            added: 0,
            removed: 1,
            kept_back: 0
        }
    );
    assert_eq!(find(&h, "222222222222", "Deploy"), None);
    assert_eq!(h.leapp.workspace().sessions.len(), 3);
    let ws = h.leapp.workspace();
    let kept = ws.session(admin).expect("prod/Admin keeps its id");
    assert_eq!(kept.region, "us-west-2");
    assert_eq!(ws.profile_name(kept.profile_id), Some("ci"));
    assert!(!h.workspace_text().contains("Deploy"));
}

#[tokio::test]
async fn a_renamed_account_keeps_its_sessions() {
    let (h, id) = synced().await;
    let before: Vec<SessionId> = h.leapp.workspace().sessions.iter().map(|s| s.id).collect();
    let admin = sso_session(&h, "111111111111", "Admin");
    let chained = h
        .leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "C".into(),
            parent_session_id: admin,
            role_arn: "arn:aws:iam::333333333333:role/C".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "ci".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    h.fake.set_sso_accounts(accounts(
        ("production", "ops@example.com", &["Admin", "ReadOnly"]),
        &["Admin", "Deploy"],
    ));

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(
        report,
        SyncReport {
            added: 0,
            removed: 0,
            kept_back: 0
        }
    );
    let ws = h.leapp.workspace();
    let ids: Vec<SessionId> = ws.sessions.iter().map(|s| s.id).collect();
    assert_eq!(ids, [before, vec![chained]].concat());
    for role in ["Admin", "ReadOnly"] {
        let s = ws.session(sso_session(&h, "111111111111", role)).unwrap();
        assert_eq!(s.name, "production");
        assert!(
            matches!(&s.kind, SessionKind::SsoRole { email, .. } if email == "ops@example.com")
        );
    }
    let dev = ws
        .session(sso_session(&h, "222222222222", "Deploy"))
        .unwrap();
    assert_eq!(dev.name, "dev");
    assert!(ws.session(chained).is_some());
    let text = h.workspace_text();
    assert!(text.contains("production") && text.contains("ops@example.com"));
    assert!(!text.contains("prod@example.com"));
}

#[tokio::test]
async fn a_removed_active_session_is_stopped_with_its_chain() {
    let (h, id) = synced().await;
    h.write_credentials(MINE);
    h.prompter.answer(true);
    let admin = sso_session(&h, "111111111111", "Admin");
    h.leapp.start(admin).await.unwrap();
    let chained = h
        .leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "C".into(),
            parent_session_id: admin,
            role_arn: "arn:aws:iam::333333333333:role/C".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "ci".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    h.leapp.start(chained).await.unwrap();
    assert!(h.credentials_text().unwrap().contains("[ci]"));
    h.fake.set_sso_accounts(accounts(
        ("prod", "prod@example.com", &["ReadOnly"]),
        &["Admin", "Deploy"],
    ));

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(report.removed, 1);
    assert_eq!(report.kept_back, 0);
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    let ws = h.leapp.workspace();
    assert!(ws.session(admin).is_none());
    assert!(ws.session(chained).is_none());
    assert_eq!(ws.sessions.len(), 3);
}

#[tokio::test]
async fn a_busy_session_is_removed_at_the_next_sync() {
    let (h, id) = synced().await;
    let deploy = sso_session(&h, "222222222222", "Deploy");
    // Real time: the start waits 2 s for its credentials, and the sync must end in that time. If
    // the start ended first, the session would be `Active` and the asserts on `Pending` and
    // `kept_back: 1` fail: the test cannot pass by chance.
    h.fake
        .delay_next("GetRoleCredentials", Duration::from_secs(2));

    let start = h.leapp.start(deploy);
    let sync_while_pending = async {
        let t0 = Instant::now();
        // The fake answers from the roles at the arrival of the call, so the role goes only
        // after the call came.
        while h.fake.count("GetRoleCredentials") == 0 {
            assert!(
                t0.elapsed() < Duration::from_secs(5),
                "the start did not begin"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(
            h.leapp.workspace().session(deploy).unwrap().status,
            SessionStatus::Pending
        );
        h.fake.set_sso_accounts(accounts(
            ("prod", "prod@example.com", &["Admin", "ReadOnly"]),
            &["Admin"],
        ));
        let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();
        // The start still waits for its credentials.
        assert_eq!(
            h.leapp.workspace().session(deploy).unwrap().status,
            SessionStatus::Pending
        );
        report
    };
    let (started, report) = tokio::join!(start, sync_while_pending);
    started.unwrap();

    assert_eq!(
        report,
        SyncReport {
            added: 0,
            removed: 0,
            kept_back: 1
        }
    );
    assert!(h.leapp.workspace().session(deploy).is_some());

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(
        report,
        SyncReport {
            added: 0,
            removed: 1,
            kept_back: 0
        }
    );
    assert!(h.leapp.workspace().session(deploy).is_none());
}

#[tokio::test]
async fn a_missing_backup_is_returned_after_the_sync() {
    let (h, id) = synced().await;
    h.write_credentials(MINE);
    h.prompter.answer(true);
    let admin = sso_session(&h, "111111111111", "Admin");
    h.leapp.start(admin).await.unwrap();
    h.secrets.delete("aws-profile-backup-default").unwrap();
    h.fake.set_sso_accounts(accounts(
        ("production", "prod@example.com", &["ReadOnly"]),
        &["Admin", "Deploy"],
    ));

    let result = h.leapp.sync_integration(id, &no_progress).await;

    assert!(
        matches!(&result, Err(Error::BackupMissing(p)) if p == "default"),
        "{result:?}"
    );
    let ws = h.leapp.workspace();
    assert!(ws.session(admin).is_none());
    assert_eq!(ws.sessions.len(), 3);
    let read_only = ws
        .session(sso_session(&h, "111111111111", "ReadOnly"))
        .unwrap();
    assert_eq!(read_only.name, "production");
}

#[tokio::test]
async fn a_failed_fetch_changes_nothing() {
    let (h, id) = synced().await;
    let before = h.workspace_text();
    h.fake.set_sso_accounts(accounts(
        ("production", "ops@example.com", &["Admin", "ReadOnly"]),
        &["Admin"],
    ));
    // The roles of the 1st account come; the roles of the 2nd fail.
    let fail_second = |p: SyncProgress| {
        if p.done == 1 {
            h.fake
                .fail_next("ListAccountRoles", 403, "ForbiddenException", "no");
        }
    };

    let result = h.leapp.sync_integration(id, &fail_second).await;

    assert_eq!(h.fake.count("ListAccountRoles"), 4);
    assert!(
        matches!(&result, Err(Error::Aws(m)) if m == "no"),
        "{result:?}"
    );
    assert_eq!(h.workspace_text(), before);
    assert_eq!(h.leapp.workspace().sessions.len(), 4);
}

#[tokio::test]
async fn the_throttle_keeps_five_calls_per_second() {
    let (h, id) = logged_in().await;
    h.fake.set_sso_accounts(many_accounts(12));

    let t0 = Instant::now();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let took = t0.elapsed();

    assert_eq!(h.fake.count("ListAccountRoles"), 12);
    assert_five_per_second(&h);
    // About 2.2 s is expected. The bound is wide for a slow test machine; a throttle that
    // makes each of the 12 calls wait 1 s still fails it.
    assert!(took < Duration::from_secs(8), "the sync took {took:?}");
    assert_eq!(h.leapp.workspace().sessions.len(), 12);
}

#[tokio::test]
async fn every_page_of_roles_passes_the_throttle() {
    let (h, id) = logged_in().await;
    h.fake.set_sso_page_size(1);
    let mut more = many_accounts(1);
    more[0].roles = vec!["A".into(), "B".into()];
    let mut all = accounts(
        ("prod", "prod@example.com", &["Admin", "ReadOnly"]),
        &["Admin", "Deploy"],
    );
    all.extend(more);
    h.fake.set_sso_accounts(all);

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("ListAccountRoles"), 6);
    assert_five_per_second(&h);
    assert_eq!(h.leapp.workspace().sessions.len(), 6);
}

#[tokio::test]
async fn throttling_is_retried_with_backoff() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    for _ in 0..2 {
        h.fake
            .fail_next("ListAccountRoles", 429, "TooManyRequestsException", "slow");
    }

    let report = h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(report.added, 4);
    assert_eq!(h.leapp.workspace().sessions.len(), 4);
    assert_eq!(h.fake.count("ListAccountRoles"), 4);
    let roles = calls(&h, "ListAccountRoles");
    let accounts: Vec<Option<&str>> = roles.iter().map(|r| param(r, "account_id")).collect();
    assert_eq!(
        accounts,
        [
            Some("111111111111"),
            Some("111111111111"),
            Some("111111111111"),
            Some("222222222222"),
        ]
    );
    let first_gap = roles[1].at - roles[0].at;
    let second_gap = roles[2].at - roles[1].at;
    assert!(first_gap >= Duration::from_millis(200), "{first_gap:?}");
    assert!(second_gap >= Duration::from_millis(400), "{second_gap:?}");
}

#[tokio::test]
async fn a_throttled_retry_passes_the_throttle() {
    let (h, id) = logged_in().await;
    h.fake.set_sso_accounts(many_accounts(5));
    h.fake
        .fail_next("ListAccountRoles", 429, "TooManyRequestsException", "slow");

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    assert_eq!(h.fake.count("ListAccountRoles"), 6);
    assert_five_per_second(&h);
    assert_eq!(h.leapp.workspace().sessions.len(), 5);
}

#[tokio::test]
async fn endless_throttling_fails_the_sync() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    for _ in 0..4 {
        h.fake
            .fail_next("ListAccountRoles", 429, "TooManyRequestsException", "slow");
    }

    let result = h.leapp.sync_integration(id, &no_progress).await;

    assert!(
        matches!(&result, Err(Error::Aws(m)) if m.contains("slow")),
        "{result:?}"
    );
    assert_eq!(h.fake.count("ListAccountRoles"), 4);
    assert!(h.leapp.workspace().sessions.is_empty());
}

#[tokio::test]
async fn a_role_error_is_not_retried() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.fake
        .fail_next("ListAccountRoles", 403, "ForbiddenException", "no");

    let result = h.leapp.sync_integration(id, &no_progress).await;

    assert!(
        matches!(&result, Err(Error::Aws(m)) if m == "no"),
        "{result:?}"
    );
    assert_eq!(h.fake.count("ListAccountRoles"), 1);
    assert!(h.leapp.workspace().sessions.is_empty());
}

#[tokio::test]
async fn sync_all_syncs_only_online_integrations() {
    let (h, a) = synced().await;
    h.leapp
        .create_integration(NewIntegration {
            alias: "other-org".into(),
            portal_url: "https://other-org.awsapps.com/start".into(),
            portal_region: "eu-west-1".into(),
            session_region: None,
        })
        .unwrap();
    h.fake.set_sso_accounts(accounts(
        ("prod", "prod@example.com", &["Admin", "ReadOnly"]),
        &["Admin"],
    ));

    let results = h.leapp.sync_all(&no_progress).await;

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0, a);
    assert_eq!(
        *results[0].1.as_ref().unwrap(),
        SyncReport {
            added: 0,
            removed: 1,
            kept_back: 0
        }
    );
    assert_eq!(h.fake.count("StartDeviceAuthorization"), 1);
    assert_eq!(h.prompter.device_codes().len(), 1);
}

/// A token with `SSO_TOKEN_MARGIN` or less left would make `sync_integration` log in, so
/// `sync_all` skips its integration (F45-D14).
#[tokio::test]
async fn sync_all_skips_a_token_in_its_last_minute() {
    let (h, clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    let id = h.my_org();
    h.leapp.sync_integration(id, &no_progress).await.unwrap();
    let expiration = h
        .leapp
        .workspace()
        .integration(id)
        .unwrap()
        .access_token_expiration
        .unwrap();
    clock.set(expiration - jiff::SignedDuration::from_secs(30));
    let logins = h.fake.count("StartDeviceAuthorization");

    let results = h.leapp.sync_all(&no_progress).await;

    assert!(results.is_empty(), "synced: {results:?}");
    assert_eq!(h.fake.count("StartDeviceAuthorization"), logins);
}

#[tokio::test]
async fn new_sessions_get_the_default_region_and_profile() {
    let (h, _clock) = Harness::with_manual_clock().await;
    h.fake.set_sso_accounts(two_accounts());
    h.leapp
        .update_settings(Settings {
            default_region: "eu-west-1".into(),
            ..Settings::default()
        })
        .unwrap();
    let id = h.my_org();

    h.leapp.sync_integration(id, &no_progress).await.unwrap();

    let ws = h.leapp.workspace();
    assert_eq!(ws.sessions.len(), 4);
    for s in &ws.sessions {
        assert_eq!(s.region, "eu-west-1");
        assert_eq!(ws.profile_name(s.profile_id), Some("default"));
    }
}
