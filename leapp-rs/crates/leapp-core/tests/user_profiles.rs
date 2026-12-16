mod common;

use std::time::Duration;

use std::sync::Arc;

use common::{FlakyStore, Harness};
use leapp_core::{Error, SecretStore, SessionStatus};

const MINE: &str = "[default]\naws_access_key_id = AKIAUSER\naws_secret_access_key = usersecret\n";
const BACKUP_KEY: &str = "aws-profile-backup-default";

/// Parses the workspace file text. Tests assert on the parsed JSON, not on the text layout.
fn parse(text: &str) -> serde_json::Value {
    serde_json::from_str(text).expect("workspace.json is valid JSON")
}

fn statuses(ws: &serde_json::Value) -> Vec<String> {
    ws["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["status"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn declined_overwrite_fails_and_keeps_the_file() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.prompter.answer(false);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    let err = h.leapp.start(id).await.unwrap_err();

    assert!(matches!(&err, Error::ProfileOverwriteDeclined(p) if p == "default"));
    assert_eq!(
        h.leapp.workspace().session(id).unwrap().status,
        SessionStatus::Inactive
    );
    assert_eq!(h.prompter.asked(), vec!["default".to_string()]);
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert_eq!(h.fake.count("GetSessionToken"), 0);
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
}

#[tokio::test]
async fn accepted_overwrite_saves_the_original_and_restores_it_on_stop() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.prompter.answer(true);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    h.leapp.start(id).await.unwrap();

    let text = h.credentials_text().unwrap();
    assert!(text.contains("ASIAFAKE0001"));
    assert!(!text.contains("AKIAUSER"));
    assert_eq!(
        h.secrets.snapshot().get(BACKUP_KEY).map(String::as_str),
        Some(MINE)
    );
    assert!(h.leapp.workspace().managed_profiles["default"].had_original);
    assert!(!h.workspace_text().contains("usersecret"));

    h.leapp.stop(id).await.unwrap();

    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
    assert!(h.leapp.workspace().managed_profiles.is_empty());
}

#[tokio::test]
async fn failed_start_after_accepted_overwrite_removes_the_backup() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();
    h.fake
        .fail_next("GetSessionToken", 403, "InvalidClientTokenId", "bad key");

    let err = h.leapp.start(id).await.unwrap_err();

    assert!(err.to_string().contains("bad key"));
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
    assert!(h.leapp.workspace().managed_profiles.is_empty());
}

/// Spec 9.3 step 5: the user said yes for this profile once. A switch to another session on the
/// same profile keeps that consent, and the user's section still comes back at the end.
#[tokio::test]
async fn own_managed_profile_does_not_ask_again() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.prompter.answer(true);
    let a = h.leapp.create_iam_user(h.iam_user("a", "default")).unwrap();
    let b = h.leapp.create_iam_user(h.iam_user("b", "default")).unwrap();

    h.leapp.start(a).await.unwrap();
    // A "no" now would make the switch fail: only a second question can see it.
    h.prompter.answer(false);
    h.leapp.start(b).await.unwrap();

    assert_eq!(h.prompter.asked(), vec!["default".to_string()]);
    let ws = h.leapp.workspace();
    assert_eq!(ws.session(a).unwrap().status, SessionStatus::Inactive);
    assert_eq!(ws.session(b).unwrap().status, SessionStatus::Active);
    assert!(ws.managed_profiles["default"].had_original);
    let text = h.credentials_text().unwrap();
    assert!(text.contains("ASIAFAKE0002"), "{text}");
    assert!(!text.contains("ASIAFAKE0001") && !text.contains("AKIAUSER"));
    assert_eq!(
        h.secrets.snapshot().get(BACKUP_KEY).map(String::as_str),
        Some(MINE)
    );

    h.leapp.stop(b).await.unwrap();

    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
    assert!(h.leapp.workspace().managed_profiles.is_empty());
}

#[tokio::test]
async fn duplicate_user_section_blocks_start() {
    let h = Harness::new().await;
    let original = "[default]\na = 1\n[default]\nb = 2\n";
    h.write_credentials(original);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    let err = h.leapp.start(id).await.unwrap_err();

    assert!(matches!(&err, Error::DuplicateProfileSection(p) if p == "default"));
    assert_eq!(h.credentials_text().as_deref(), Some(original));
    assert!(h.prompter.asked().is_empty());
    assert_eq!(
        h.leapp.workspace().session(id).unwrap().status,
        SessionStatus::Inactive
    );
}

#[tokio::test]
async fn keeps_crlf_and_missing_final_newline() {
    let h = Harness::new().await;
    h.write_credentials("[work]\r\nx = 1");
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    h.leapp.start(id).await.unwrap();

    let text = h.credentials_text().unwrap();
    assert!(text.starts_with("[work]\r\nx = 1\r\n[default]\r\n"));
    assert!(!text.replace("\r\n", "").contains('\n'));

    h.leapp.stop(id).await.unwrap();
    assert_eq!(h.credentials_text().as_deref(), Some("[work]\r\nx = 1\r\n"));
}

#[tokio::test]
async fn second_start_on_a_pending_profile_is_refused() {
    let h = Harness::new().await;
    let a = h.leapp.create_iam_user(h.iam_user("a", "default")).unwrap();
    let b = h.leapp.create_iam_user(h.iam_user("b", "default")).unwrap();
    h.fake
        .delay_next("GetSessionToken", Duration::from_millis(300));

    let (ra, rb) = tokio::join!(h.leapp.start(a), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        h.leapp.start(b).await
    });

    ra.unwrap();
    assert!(matches!(rb, Err(Error::ProfilePending(_))));
    let ws = h.leapp.workspace();
    assert_eq!(ws.session(a).unwrap().status, SessionStatus::Active);
    assert_eq!(ws.session(b).unwrap().status, SessionStatus::Inactive);
}

#[tokio::test]
async fn stop_of_a_pending_session_is_refused_and_changes_nothing() {
    let h = Harness::new().await;
    let a = h.leapp.create_iam_user(h.iam_user("a", "default")).unwrap();
    h.fake
        .delay_next("GetSessionToken", Duration::from_millis(300));

    let (ra, stopped) = tokio::join!(h.leapp.start(a), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let result = h.leapp.stop(a).await;
        let status = h.leapp.workspace().session(a).unwrap().status;
        (result, status)
    });

    ra.unwrap();
    let (result, status_during) = stopped;
    assert!(matches!(result, Err(Error::ProfilePending(_))));
    assert_eq!(status_during, SessionStatus::Pending);
    assert_eq!(
        h.leapp.workspace().session(a).unwrap().status,
        SessionStatus::Active
    );
    assert!(h.credentials_text().unwrap().contains("[default]"));
}

#[tokio::test]
async fn startup_after_crash_removes_our_sections() {
    let h = Harness::new().await;
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();
    h.leapp.start(id).await.unwrap();

    let h = h.reopen();
    h.leapp.startup().await.unwrap();

    assert!(!h.credentials_text().unwrap().contains("[default]"));
    let ws = h.leapp.workspace();
    assert_eq!(ws.session(id).unwrap().status, SessionStatus::Inactive);
    assert!(ws.session(id).unwrap().start_time.is_none());
    assert!(ws.managed_profiles.is_empty());
}

#[tokio::test]
async fn startup_after_crash_restores_the_user_section() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.prompter.answer(true);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();
    h.leapp.start(id).await.unwrap();

    let h = h.reopen();
    h.leapp.startup().await.unwrap();

    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
}

#[tokio::test]
async fn startup_resets_a_pending_status_saved_by_a_crash() {
    let h = Harness::new().await;
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();
    h.leapp.start(id).await.unwrap();
    // Simulate a crash while Pending: the saved file says "pending".
    let text = h.workspace_text().replace("\"active\"", "\"pending\"");
    std::fs::write(h.workspace_path(), text).unwrap();

    let h = h.reopen();
    assert_eq!(
        h.leapp.workspace().session(id).unwrap().status,
        SessionStatus::Pending
    );
    h.leapp.startup().await.unwrap();

    assert_eq!(
        h.leapp.workspace().session(id).unwrap().status,
        SessionStatus::Inactive
    );
}

#[tokio::test]
async fn shutdown_cleans_all_active_sessions() {
    let h = Harness::new().await;
    let a = h.leapp.create_iam_user(h.iam_user("a", "default")).unwrap();
    let b = h.leapp.create_iam_user(h.iam_user("b", "ci")).unwrap();
    h.leapp.start(a).await.unwrap();
    h.leapp.start(b).await.unwrap();

    h.leapp.shutdown().await.unwrap();

    let text = h.credentials_text().unwrap();
    assert!(!text.contains("[default]") && !text.contains("[ci]"));
    let ws = h.leapp.workspace();
    assert_eq!(ws.session(a).unwrap().status, SessionStatus::Inactive);
    assert_eq!(ws.session(b).unwrap().status, SessionStatus::Inactive);
}

const THREE_USERS: &str = "[p1]\naws_access_key_id = AKIA1\naws_secret_access_key = one\n\n\
[p2]\naws_access_key_id = AKIA2\naws_secret_access_key = two\n\n\
[p3]\naws_access_key_id = AKIA3\naws_secret_access_key = three\n";

/// Three sessions on three profiles that each held a user section. Returns the session ids.
async fn three_active_user_profiles(h: &Harness) -> [leapp_core::SessionId; 3] {
    h.write_credentials(THREE_USERS);
    h.prompter.answer(true);
    let mut ids = Vec::new();
    for n in 1..=3 {
        let id = h
            .leapp
            .create_iam_user(h.iam_user(&format!("s{n}"), &format!("p{n}")))
            .unwrap();
        h.leapp.start(id).await.unwrap();
        ids.push(id);
    }
    [ids[0], ids[1], ids[2]]
}

/// The user section of `profile` in the credentials file (its header and two key lines).
fn section_of(text: &str, profile: &str) -> Option<String> {
    let start = text.find(&format!("[{profile}]"))?;
    Some(text[start..].lines().take(3).collect::<Vec<_>>().join("\n"))
}

#[tokio::test]
async fn shutdown_cleans_other_profiles_when_one_fails() {
    let h = Harness::new().await;
    let ids = three_active_user_profiles(&h).await;
    h.secrets.delete("aws-profile-backup-p2").unwrap();

    let result = h.leapp.shutdown().await;

    assert!(
        matches!(&result, Err(Error::BackupMissing(p)) if p == "p2"),
        "{result:?}"
    );
    let text = h.credentials_text().unwrap();
    assert!(text.contains("AKIA1") && text.contains("AKIA3"), "{text}");
    assert!(!text.contains("[p2]"), "our section of p2 is gone: {text}");
    let ws = h.leapp.workspace();
    for id in ids {
        assert_eq!(ws.session(id).unwrap().status, SessionStatus::Inactive);
    }
}

/// A profile whose backup the keychain refuses to read must not keep the other profiles
/// from their cleanup. Its own section stays in the file, and its entry stays managed, so the
/// next startup retries it.
#[tokio::test]
async fn shutdown_cleans_other_profiles_when_a_backup_read_fails() {
    let store = Arc::new(FlakyStore::default());
    let h = Harness::with_store(store.clone()).await;
    let ids = three_active_user_profiles(&h).await;
    store.fail_get("aws-profile-backup-p2");

    let result = h.leapp.shutdown().await;

    assert!(matches!(&result, Err(Error::Secret(_))), "{result:?}");
    let text = h.credentials_text().unwrap();
    assert_eq!(
        section_of(&text, "p1").as_deref(),
        section_of(THREE_USERS, "p1").as_deref()
    );
    assert_eq!(
        section_of(&text, "p3").as_deref(),
        section_of(THREE_USERS, "p3").as_deref()
    );
    let ws = h.leapp.workspace();
    assert_eq!(ws.session(ids[0]).unwrap().status, SessionStatus::Inactive);
    assert_eq!(ws.session(ids[2]).unwrap().status, SessionStatus::Inactive);
    assert!(ws.managed_profiles.contains_key("p2"));
    assert!(!ws.managed_profiles.contains_key("p1"));
    assert!(!ws.managed_profiles.contains_key("p3"));
}

#[tokio::test]
async fn orphan_backup_is_never_overwritten() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.secrets.set(BACKUP_KEY, "ORIGINAL").unwrap();
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    let err = h.leapp.start(id).await.unwrap_err();

    assert!(matches!(&err, Error::BackupConflict(p) if p == "default"));
    let text = err.to_string();
    assert!(text.contains(BACKUP_KEY) && text.contains("leapp-rs"));
    assert!(!text.contains("ORIGINAL") && !text.contains("usersecret"));
    assert_eq!(
        h.secrets.snapshot().get(BACKUP_KEY).map(String::as_str),
        Some("ORIGINAL")
    );
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(h.leapp.workspace().managed_profiles.is_empty());
    assert_eq!(
        h.leapp.workspace().session(id).unwrap().status,
        SessionStatus::Inactive
    );
}

#[tokio::test]
async fn stale_orphan_backup_equal_to_the_file_is_reused() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.secrets.set(BACKUP_KEY, MINE).unwrap();
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    h.leapp.start(id).await.unwrap();
    assert!(h.credentials_text().unwrap().contains("ASIAFAKE0001"));
    h.leapp.stop(id).await.unwrap();

    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
}

/// The write-ahead save must not put `pending` on disk. Trigger: the clock is read after the
/// file write, when the write-ahead save is the newest workspace.json.
#[tokio::test]
async fn write_ahead_save_does_not_persist_pending() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None::<String>));
    let seen_in_hook = seen.clone();
    let h = Harness::with_clock(|home| {
        let home = home.to_path_buf();
        Arc::new(common::HookClock(move || {
            let creds = home.join(".aws").join("credentials");
            if std::fs::read_to_string(creds).is_ok_and(|t| t.contains("ASIAFAKE")) {
                *seen_in_hook.lock().unwrap() =
                    std::fs::read_to_string(home.join(".leapp-rs").join("workspace.json")).ok();
            }
        }))
    })
    .await;
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    h.leapp.start(id).await.unwrap();

    let on_disk = seen
        .lock()
        .unwrap()
        .clone()
        .expect("hook saw the file write");
    let ws = parse(&on_disk);
    assert!(ws["managed_profiles"].get("default").is_some());
    assert!(!statuses(&ws).contains(&"pending".to_string()));
}

/// Every writer goes through one save. Trigger: a start waits on the token call (Pending), and
/// meanwhile `create_iam_user` saves the workspace.
#[tokio::test]
async fn create_during_a_pending_start_does_not_persist_pending() {
    let h = Harness::new().await;
    let a = h.leapp.create_iam_user(h.iam_user("a", "default")).unwrap();
    h.fake
        .delay_next("GetSessionToken", Duration::from_millis(300));

    let (ra, seen) = tokio::join!(h.leapp.start(a), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            h.leapp.workspace().session(a).unwrap().status,
            SessionStatus::Pending
        );
        h.leapp.create_iam_user(h.iam_user("b", "ci")).unwrap();
        parse(&h.workspace_text())
    });

    ra.unwrap();
    assert_eq!(seen["sessions"].as_array().unwrap().len(), 2);
    assert!(!statuses(&seen).contains(&"pending".to_string()));
}

/// Skips a test that needs a failing write when the process ignores folder modes (root).
#[cfg(unix)]
fn modes_are_ignored() -> bool {
    let dir = tempfile::TempDir::new().unwrap();
    common::set_mode(dir.path(), 0o500);
    let ignored = std::fs::write(dir.path().join("probe"), "x").is_ok();
    common::set_mode(dir.path(), 0o700);
    if ignored {
        eprintln!("skipped: this process ignores folder modes");
    }
    ignored
}

/// File write fails after the write-ahead save. Trigger: `.aws` is read-only before the start.
#[cfg(unix)]
#[tokio::test]
async fn failed_file_write_leaves_inactive_on_disk() {
    if modes_are_ignored() {
        return;
    }
    let h = Harness::new().await;
    h.write_credentials(MINE);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();
    common::set_mode(&h.home.path().join(".aws"), 0o500);

    let result = h.leapp.start(id).await;
    common::set_mode(&h.home.path().join(".aws"), 0o700);

    assert!(result.is_err());
    let on_disk = parse(&h.workspace_text());
    assert_eq!(statuses(&on_disk), vec!["inactive".to_string()]);
    assert!(
        on_disk["managed_profiles"].get("default").is_none(),
        "entry must be gone"
    );
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
}

/// Final save fails after the file write. Trigger: the clock is read after the file write and
/// before the last save; there it makes the workspace folder read-only.
#[cfg(unix)]
#[tokio::test]
async fn workspace_lists_the_profile_before_the_file_is_written() {
    if modes_are_ignored() {
        return;
    }
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(None::<String>));
    let seen_in_hook = seen.clone();
    let h = Harness::with_clock(|home| {
        let home = home.to_path_buf();
        Arc::new(common::HookClock(move || {
            let creds = home.join(".aws").join("credentials");
            if std::fs::read_to_string(creds).is_ok_and(|t| t.contains("ASIAFAKE")) {
                let ws = home.join(".leapp-rs");
                *seen_in_hook.lock().unwrap() =
                    std::fs::read_to_string(ws.join("workspace.json")).ok();
                common::set_mode(&ws, 0o500);
            }
        }))
    })
    .await;
    h.write_credentials(MINE);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    let result = h.leapp.start(id).await;
    common::set_mode(&h.home.path().join(".leapp-rs"), 0o700);

    assert!(result.is_err());
    let on_disk = seen
        .lock()
        .unwrap()
        .clone()
        .expect("hook saw the file write");
    assert_eq!(
        parse(&on_disk)["managed_profiles"]["default"]["had_original"],
        serde_json::Value::Bool(true),
        "workspace.json must list the profile before the file is written"
    );
    // Whatever state the failed start left, the next startup gives the user's section back.
    let h = h.reopen();
    h.leapp.startup().await.unwrap();
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
}

/// Final save fails and the rollback fails too. Trigger: after the file write, the clock makes
/// both the workspace folder and the credentials folder read-only, so the save and the restore
/// both fail.
#[cfg(unix)]
#[tokio::test]
async fn failed_rollback_keeps_the_backup_and_startup_restores() {
    if modes_are_ignored() {
        return;
    }
    use std::sync::Arc;
    let h = Harness::with_clock(|home| {
        let home = home.to_path_buf();
        Arc::new(common::HookClock(move || {
            let aws = home.join(".aws");
            if std::fs::read_to_string(aws.join("credentials"))
                .is_ok_and(|t| t.contains("ASIAFAKE"))
            {
                common::set_mode(&home.join(".leapp-rs"), 0o500);
                common::set_mode(&aws, 0o500);
            }
        }))
    })
    .await;
    h.write_credentials(MINE);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();

    let result = h.leapp.start(id).await;
    common::set_mode(&h.home.path().join(".leapp-rs"), 0o700);
    common::set_mode(&h.home.path().join(".aws"), 0o700);

    assert!(result.is_err());
    assert_eq!(
        h.secrets.snapshot().get(BACKUP_KEY).map(String::as_str),
        Some(MINE),
        "the only copy of the user's section must stay"
    );
    assert!(
        parse(&h.workspace_text())["managed_profiles"]
            .get("default")
            .is_some()
    );
    assert!(h.credentials_text().unwrap().contains("ASIAFAKE"));

    let h = h.reopen();
    h.leapp.startup().await.unwrap();
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));
    assert!(h.leapp.workspace().managed_profiles.is_empty());
}

/// Quit is final. Trigger: `shutdown` runs while a start waits on the token call. The start
/// must then fail and leave the user's section, the workspace and the keychain as before.
#[tokio::test]
async fn shutdown_during_a_start_leaves_nothing_behind() {
    let h = Harness::new().await;
    h.write_credentials(MINE);
    h.prompter.answer(true);
    let id = h
        .leapp
        .create_iam_user(h.iam_user("dev", "default"))
        .unwrap();
    h.fake
        .delay_next("GetSessionToken", Duration::from_millis(300));

    let (started, shut) = tokio::join!(h.leapp.start(id), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            h.leapp.workspace().session(id).unwrap().status,
            SessionStatus::Pending,
            "shutdown must run while the start waits on AWS"
        );
        h.leapp.shutdown().await
    });

    shut.unwrap();
    assert!(matches!(started, Err(Error::Closing)), "{started:?}");
    assert_eq!(h.fake.count("GetSessionToken"), 1);
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
    assert!(h.leapp.workspace().managed_profiles.is_empty());
    let on_disk = parse(&h.workspace_text());
    assert!(
        on_disk["managed_profiles"]
            .as_object()
            .is_none_or(|m| m.is_empty()),
        "{on_disk}"
    );
    assert_eq!(statuses(&on_disk), vec!["inactive".to_string()]);
    assert!(!h.secrets.snapshot().contains_key(BACKUP_KEY));

    // A start after shutdown is refused before it changes anything.
    assert!(matches!(h.leapp.start(id).await, Err(Error::Closing)));
    assert_eq!(h.credentials_text().as_deref(), Some(MINE));
}
