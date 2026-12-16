//! F8 Task 4: one silent notification per refresh tick at most, for sessions a refresh stopped
//! and for SSO logins that expired. The recording notifier posts nothing real.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{AppHarness, iam_user, sso_session, synced_my_org};
use jiff::SignedDuration;
use leapp_app::notify::{Note, Notifier};
use leapp_core::{SessionId, SessionStatus};

/// A notifier whose first `post` panics. Later posts are kept.
#[derive(Default)]
struct PanicsOnce {
    calls: AtomicUsize,
    notes: Mutex<Vec<Note>>,
}

impl Notifier for PanicsOnce {
    fn post(&self, note: &Note) {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("the notifier panics on its first post");
        }
        self.notes.lock().unwrap().push(note.clone());
    }
}

fn secs(n: i64) -> SignedDuration {
    SignedDuration::from_secs(n)
}

fn status(ui: &leapp_app::Ui, id: SessionId) -> SessionStatus {
    ui.workspace().session(id).unwrap().status
}

fn notes(h: &AppHarness) -> Vec<Note> {
    h.recorders.notifier.notes()
}

/// Waits until at least `n` notes are there.
fn settle_notes(h: &mut AppHarness, n: usize) {
    h.settle_with(|h| notes(h).len() >= n);
}

/// Real time for more ticks (10 ms each) to run, then the notes at that time.
fn notes_after_more_ticks(h: &mut AppHarness) -> Vec<Note> {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        h.frames(1);
    }
    notes(h)
}

/// Texts that are secret in the fake: every key, secret, token, device code and client secret
/// that `fake-aws` hands out (STS, chained roles, SSO OIDC and SSO portal). Each prefix matches
/// a value of `fake-aws/src/lib.rs`.
fn assert_no_secret(notes: &[Note]) {
    const SECRETS: [&str; 14] = [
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
    ];
    for note in notes {
        for secret in SECRETS {
            assert!(
                !note.title.contains(secret) && !note.body.contains(secret),
                "secret {secret} in {note:?}"
            );
        }
    }
}

/// `my-org` synced, its `Admin` session of account 111111111111 started, and the 401 that the
/// next refresh of it gets. Returns the session. The session is due at once.
fn sso_session_due_with_401(h: &mut AppHarness) -> SessionId {
    synced_my_org(h);
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
    h.tap(&format!("status-{sid}"));
    h.settle(|ui| status(ui, sid) == SessionStatus::Active);
    h.clock.advance(secs(1300));
    h.fake
        .fail_next("GetRoleCredentials", 401, "UnauthorizedException", "nope");
    sid
}

#[test]
fn one_stopped_session_gives_one_notification() {
    let mut h = AppHarness::new();
    let sid = sso_session_due_with_401(&mut h);

    let _refresh = h.spawn_refresh_loop();
    h.settle(|ui| status(ui, sid) == SessionStatus::Inactive);
    settle_notes(&mut h, 1);

    let notes = notes_after_more_ticks(&mut h);
    assert_eq!(
        notes,
        vec![Note {
            title: "prod stopped".to_string(),
            body: "SSO login expired. Start it again to log in.".to_string(),
        }]
    );
    assert_no_secret(&notes);
}

#[test]
fn seven_stopped_sessions_give_one_notification_with_five_names() {
    let (mut h, ids) = AppHarness::with_setup(|l| {
        (1..=7)
            .map(|n| {
                l.create_iam_user(iam_user(&format!("s{n}"), &format!("p{n}")))
                    .unwrap()
            })
            .collect::<Vec<_>>()
    });
    for id in &ids {
        h.tap(&format!("status-{id}"));
        h.settle(|ui| status(ui, *id) == SessionStatus::Active);
    }
    // Past the token of each session: before that a refresh needs no call to AWS.
    h.clock.advance(secs(36001));
    for _ in &ids {
        h.fake
            .fail_next("GetSessionToken", 403, "ExpiredToken", "Token is old");
    }

    let _refresh = h.spawn_refresh_loop();
    for id in &ids {
        h.settle(|ui| status(ui, *id) == SessionStatus::Inactive);
    }
    settle_notes(&mut h, 1);

    let notes = notes_after_more_ticks(&mut h);
    assert_eq!(
        notes,
        vec![Note {
            title: "7 sessions stopped".to_string(),
            body: "s1, s2, s3, s4, s5 and 2 more".to_string(),
        }]
    );
    assert_no_secret(&notes);
}

#[test]
fn login_expired_then_stop_gives_no_second_notification() {
    let mut h = AppHarness::new();
    synced_my_org(&mut h);
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
    // Start late in the token life, so that the session is young when the token ends.
    h.clock.advance(secs(28700));
    h.tap(&format!("status-{sid}"));
    h.settle(|ui| status(ui, sid) == SessionStatus::Active);
    h.clock.advance(secs(150));

    let _refresh = h.spawn_refresh_loop();
    settle_notes(&mut h, 1);
    assert_eq!(
        notes(&h),
        vec![Note {
            title: "my-org: SSO login expired".to_string(),
            body: "Sessions of my-org stop at their next refresh.".to_string(),
        }]
    );

    // Now the session is due: it stops with the login reason, already told.
    h.clock.advance(secs(1100));
    h.settle(|ui| status(ui, sid) == SessionStatus::Inactive);
    let after = notes_after_more_ticks(&mut h);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_no_secret(&after);
}

#[test]
fn a_tick_with_nothing_gives_no_notification() {
    let (mut h, id) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "dev-profile")).unwrap());
    h.tap(&format!("status-{id}"));
    h.settle(|ui| status(ui, id) == SessionStatus::Active);

    let _refresh = h.spawn_refresh_loop();

    assert_eq!(notes_after_more_ticks(&mut h), vec![]);
}

/// `dev` (IAM User) and the `Admin` session of `my-org` are active; the login of `my-org` ends
/// early, and a refresh of `dev` fails with an AWS error. One tick later both are due: `dev`
/// stops with the AWS error, the SSO session stops for the login that core listed in the same
/// tick. Returns the two sessions (`dev`, SSO).
fn two_kinds_in_one_tick(h: &mut AppHarness, iam: SessionId) -> (SessionId, SessionId) {
    h.fake.set_token_expires_in(100);
    synced_my_org(h);
    let sid = sso_session(&h.rt.state, "111111111111", "Admin");
    h.tap(&format!("status-{iam}"));
    h.settle(|ui| status(ui, iam) == SessionStatus::Active);
    h.tap(&format!("status-{sid}"));
    h.settle(|ui| status(ui, sid) == SessionStatus::Active);
    h.clock.advance(secs(36001));
    h.fake
        .fail_next("GetSessionToken", 403, "ExpiredToken", "Token is old");
    (iam, sid)
}

#[test]
fn a_stopped_session_and_an_expired_login_share_one_note() {
    let (mut h, iam) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "dev-profile")).unwrap());
    let (iam, sid) = two_kinds_in_one_tick(&mut h, iam);

    let _refresh = h.spawn_refresh_loop();
    h.settle(|ui| status(ui, iam) == SessionStatus::Inactive);
    h.settle(|ui| status(ui, sid) == SessionStatus::Inactive);
    settle_notes(&mut h, 1);

    // The SSO session stopped for the login that the note names, so it is not a second line.
    assert_eq!(
        notes_after_more_ticks(&mut h),
        vec![Note {
            title: "dev stopped".to_string(),
            body: "Token is old.\nSSO login expired: my-org".to_string(),
        }]
    );
}

#[test]
fn notification_has_no_secret() {
    let (mut h, iam) =
        AppHarness::with_setup(|l| l.create_iam_user(iam_user("dev", "dev-profile")).unwrap());
    let (iam, sid) = two_kinds_in_one_tick(&mut h, iam);

    let _refresh = h.spawn_refresh_loop();
    h.settle(|ui| {
        status(ui, iam) == SessionStatus::Inactive && status(ui, sid) == SessionStatus::Inactive
    });
    settle_notes(&mut h, 1);

    let notes = notes_after_more_ticks(&mut h);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_no_secret(&notes);
}

#[test]
fn a_panic_in_the_notifier_ends_only_that_tick() {
    let (mut h, ids) = AppHarness::with_setup(|l| {
        ["s1", "s2"]
            .map(|n| l.create_iam_user(iam_user(n, &format!("p-{n}"))).unwrap())
            .to_vec()
    });
    let (first, second) = (ids[0], ids[1]);
    h.tap(&format!("status-{first}"));
    h.settle(|ui| status(ui, first) == SessionStatus::Active);
    h.clock.advance(secs(36001));
    h.fake
        .fail_next("GetSessionToken", 403, "ExpiredToken", "Token is old");

    let notifier = Arc::new(PanicsOnce::default());
    let _refresh = h.spawn_refresh_loop_with(notifier.clone());
    h.settle(|ui| status(ui, first) == SessionStatus::Inactive);
    h.settle_with(|_| notifier.calls.load(Ordering::SeqCst) >= 1);

    // The first post panicked. A later tick must still refresh and still post.
    h.tap(&format!("status-{second}"));
    h.settle(|ui| status(ui, second) == SessionStatus::Active);
    h.clock.advance(secs(36001));
    h.fake
        .fail_next("GetSessionToken", 403, "ExpiredToken", "Token is old");
    h.settle(|ui| status(ui, second) == SessionStatus::Inactive);
    h.settle_with(|_| !notifier.notes.lock().unwrap().is_empty());
    assert_eq!(notifier.notes.lock().unwrap()[0].title, "s2 stopped");
}
