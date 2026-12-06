//! The log file (F8 Task 6). This binary is the only one that calls `init_logging`: a global
//! subscriber can be set one time for each process, and this binary has one test.

mod common;

use std::time::{Duration, Instant};

use common::{AppHarness, iam_user, mfa_iam_user, sso_session, synced_my_org};
use leapp_core::{Clock, Leapp, NewIamRoleChained, SessionId, SessionStatus};
use tempfile::TempDir;

/// Every secret that `fake-aws` hands out (the prefixes of `notifications.rs`), and the MFA code.
const SECRETS: [&str; 15] = [
    "AKID-",
    "SECRET-",
    "ASIAFAKE",
    "ASIASSO",
    "ASIACHAIN",
    "fake-secret-",
    "fake-token-",
    "fake-chained-secret-",
    "fake-chained-token-",
    "fake-sso-access-",
    "fake-sso-secret-",
    "fake-sso-token-",
    "fake-client-secret-",
    "fake-device-",
    MFA_CODE,
];

/// The code that the MFA dialog gets. It is not part of any id, ARN or name in this test.
const MFA_CODE: &str = "937415";

fn log_text(dir: &std::path::Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("leapp-rs.log"))
        {
            text.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    text
}

fn status(ui: &leapp_app::Ui, id: SessionId) -> SessionStatus {
    ui.workspace().session(id).unwrap().status
}

fn lines_with<'a>(text: &'a str, name: &str, word: &str) -> Vec<&'a str> {
    text.lines()
        .filter(|l| l.contains(name) && l.contains(word))
        .collect()
}

#[test]
fn log_has_lifecycle_lines_and_no_secret() {
    let logs = TempDir::new().unwrap();
    let guard = leapp_app::logging::init_logging(logs.path()).unwrap();

    let (mut h, (alpha, beta, delta)) = AppHarness::with_setup(|l: &Leapp| {
        let alpha = l.create_iam_user(iam_user("alpha", "p-iam")).unwrap();
        let beta = l
            .create_iam_role_chained(NewIamRoleChained {
                name: "beta".to_string(),
                parent_session_id: alpha,
                role_arn: "arn:aws:iam::123456789012:role/deploy".to_string(),
                role_session_name: None,
                external_id: None,
                profile_name: "p-chain".to_string(),
                region: "eu-west-1".to_string(),
            })
            .unwrap();
        let delta = l.create_iam_user(mfa_iam_user("delta", "p-mfa")).unwrap();
        (alpha, beta, delta)
    });
    synced_my_org(&mut h);
    let gamma = sso_session(&h.rt.state, "111111111111", "Admin");
    let gamma_name = h.leapp.workspace().session(gamma).unwrap().name.clone();
    let all = [
        ("alpha", alpha),
        ("beta", beta),
        (gamma_name.as_str(), gamma),
    ];

    // An IAM User with an MFA device: the dialog gets the code, and the code must stay out of the log.
    h.tap(&format!("status-{delta}"));
    h.settle(|ui| ui.pending_mfa().is_some());
    h.wait_for_arming();
    h.type_text(MFA_CODE);
    h.tap("btn-mfa-submit");
    h.settle(|ui| status(ui, delta) == SessionStatus::Active);

    for (_, id) in all {
        h.tap(&format!("status-{id}"));
        h.settle(|ui| status(ui, id) == SessionStatus::Active);
    }
    // Past the session duration: each session is due, and the tokens are still good.
    h.clock.advance(jiff::SignedDuration::from_secs(1201));
    let refresh = h.spawn_refresh_loop();
    let began = Instant::now();
    let mut refreshed = 0;
    while refreshed < 3 && began.elapsed() < Duration::from_secs(10) {
        h.frames(1);
        std::thread::sleep(Duration::from_millis(20));
        // A refreshed session starts again at the clock time of now.
        let now = h.clock.now();
        refreshed = h
            .leapp
            .workspace()
            .sessions
            .iter()
            .filter(|s| s.start_time.is_some_and(|t| t >= now))
            .count();
    }
    // The table shows the refreshed sessions as `Active` again before a tap stops one.
    h.settle(|ui| {
        all.iter()
            .all(|(_, id)| status(ui, *id) == SessionStatus::Active)
    });
    refresh.abort();
    // The child first: stopping a parent stops its children.
    for (_, id) in all.into_iter().rev() {
        h.tap(&format!("status-{id}"));
        h.settle(|ui| status(ui, id) == SessionStatus::Inactive);
    }
    drop(h);
    drop(guard);

    let text = log_text(logs.path());
    for (name, _) in all {
        for word in ["started", "refreshed", "stopped"] {
            assert!(
                !lines_with(&text, name, word).is_empty(),
                "no `{word}` line for {name} in:\n{text}"
            );
        }
    }
    for secret in SECRETS {
        assert!(
            !text.contains(secret),
            "secret {secret} in the log:\n{text}"
        );
    }
}
