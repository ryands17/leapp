mod common;

use common::Harness;
use leapp_core::{Error, NewIamRoleChained, SessionId};
use uuid::Uuid;

/// The `pinned` array that is in `workspace.json` on disk.
fn pinned_in_file(h: &Harness) -> Vec<String> {
    let text = std::fs::read_to_string(h.workspace_path()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["pinned"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

async fn one() -> (Harness, SessionId) {
    let h = Harness::new().await;
    let a = h.leapp.create_iam_user(h.iam_user("a", "default")).unwrap();
    (h, a)
}

#[tokio::test]
async fn a_pin_survives_a_reopen() {
    let (h, a) = one().await;
    h.leapp.set_pinned(a, true).unwrap();
    assert!(h.leapp.workspace().is_pinned(a));

    let h = h.reopen();
    assert!(h.leapp.workspace().is_pinned(a));
}

#[tokio::test]
async fn pin_twice_keeps_one_entry() {
    let (h, a) = one().await;
    h.leapp.set_pinned(a, true).unwrap();
    h.leapp.set_pinned(a, true).unwrap();
    assert_eq!(h.leapp.workspace().pinned, vec![a]);
    assert_eq!(pinned_in_file(&h), vec![a.to_string()]);
}

#[tokio::test]
async fn unpin_removes_it() {
    let (h, a) = one().await;
    let b = h.leapp.create_iam_user(h.iam_user("b", "default")).unwrap();
    h.leapp.set_pinned(a, true).unwrap();
    h.leapp.set_pinned(b, true).unwrap();
    h.leapp.set_pinned(a, false).unwrap();
    assert_eq!(h.leapp.workspace().pinned, vec![b]);
    assert_eq!(pinned_in_file(&h), vec![b.to_string()]);
    // Unpin of a session that is not pinned is fine.
    h.leapp.set_pinned(a, false).unwrap();
}

#[tokio::test]
async fn a_deleted_session_loses_its_pin() {
    let (h, parent) = one().await;
    let child = h
        .leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "child".into(),
            parent_session_id: parent,
            role_arn: "arn:aws:iam::123456789012:role/ReadOnly".into(),
            role_session_name: None,
            external_id: None,
            profile_name: "default".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    let other = h.leapp.create_iam_user(h.iam_user("o", "default")).unwrap();
    for id in [parent, child, other] {
        h.leapp.set_pinned(id, true).unwrap();
    }

    h.leapp.delete_session(parent).await.unwrap();

    assert_eq!(h.leapp.workspace().pinned, vec![other]);
    assert_eq!(pinned_in_file(&h), vec![other.to_string()]);
}

#[tokio::test]
async fn a_load_drops_pins_of_missing_sessions() {
    let (h, a) = one().await;
    h.leapp.set_pinned(a, true).unwrap();
    let path = h.workspace_path();
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    json["pinned"]
        .as_array_mut()
        .unwrap()
        .push(Uuid::new_v4().to_string().into());
    std::fs::write(&path, json.to_string()).unwrap();

    let h = h.reopen();
    assert_eq!(h.leapp.workspace().pinned, vec![a]);
}

#[tokio::test]
async fn pin_of_an_unknown_session_fails() {
    let (h, _) = one().await;
    let ghost = Uuid::new_v4();
    assert!(matches!(h.leapp.set_pinned(ghost, true), Err(Error::NotFound(id)) if id == ghost));
    assert!(h.leapp.workspace().pinned.is_empty());
    assert!(pinned_in_file(&h).is_empty());
}
