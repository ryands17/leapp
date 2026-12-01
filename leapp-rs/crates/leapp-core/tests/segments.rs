mod common;

use common::Harness;
use leapp_core::{Error, Field, Provider, SaveSegment, SessionFilter};
use uuid::Uuid;

fn search(text: &str) -> SessionFilter {
    SessionFilter {
        search: text.to_string(),
        ..SessionFilter::default()
    }
}

#[tokio::test]
async fn a_saved_segment_survives_a_reopen() {
    let h = Harness::new().await;
    let filter = SessionFilter {
        search: "prod".into(),
        profile_ids: vec![Uuid::new_v4()],
        providers: vec![Provider::IamUser],
        ..SessionFilter::default()
    };
    assert_eq!(
        h.leapp.save_segment("Prod", filter.clone()).unwrap(),
        SaveSegment::Added
    );

    let h = h.reopen();
    let segments = h.leapp.workspace().segments;
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].name, "Prod");
    assert_eq!(segments[0].filter, filter);
}

#[tokio::test]
async fn an_empty_name_is_refused() {
    let h = Harness::new().await;
    let err = h.leapp.save_segment("  ", search("x")).unwrap_err();
    match err {
        Error::InvalidInput { field, message } => {
            assert_eq!(field, Field::SegmentName);
            assert_eq!(message, "A segment needs a name.");
        }
        other => panic!("wrong error: {other:?}"),
    }
    assert!(h.leapp.workspace().segments.is_empty());
}

#[tokio::test]
async fn an_empty_filter_can_be_saved() {
    let h = Harness::new().await;
    h.leapp
        .save_segment("Everything", SessionFilter::default())
        .unwrap();
    assert_eq!(h.leapp.workspace().segments.len(), 1);
}

#[tokio::test]
async fn the_same_name_in_other_case_replaces_in_place() {
    let h = Harness::new().await;
    h.leapp.save_segment("A", search("one")).unwrap();
    h.leapp.save_segment("B", search("two")).unwrap();
    assert!(h.leapp.segment_exists(" a "));
    assert!(!h.leapp.segment_exists("C"));

    let r = h.leapp.save_segment(" a ", search("new")).unwrap();
    assert_eq!(r, SaveSegment::Replaced);
    let segments = h.leapp.workspace().segments;
    let names: Vec<_> = segments.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["A", "B"]);
    assert_eq!(segments[0].filter, search("new"));
    assert_eq!(segments[1].filter, search("two"));
}

#[tokio::test]
async fn delete_removes_only_that_segment() {
    let h = Harness::new().await;
    h.leapp.save_segment("A", search("a")).unwrap();
    h.leapp.save_segment("B", search("b")).unwrap();
    h.leapp.save_segment("C", search("c")).unwrap();
    h.leapp.delete_segment(1).unwrap();
    let names: Vec<_> = h
        .leapp
        .workspace()
        .segments
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, ["A", "C"]);

    let h = h.reopen();
    assert_eq!(h.leapp.workspace().segments.len(), 2);
}

#[tokio::test]
async fn delete_out_of_range_fails() {
    let h = Harness::new().await;
    h.leapp.save_segment("A", search("a")).unwrap();
    assert!(matches!(
        h.leapp.delete_segment(1),
        Err(Error::SegmentNotFound(1))
    ));
    assert_eq!(h.leapp.workspace().segments.len(), 1);
}

/// The pins, the segments and the visible columns as `workspace.json` has them on disk.
fn saved_view_state(h: &Harness) -> (Vec<String>, serde_json::Value, serde_json::Value) {
    let file: serde_json::Value = serde_json::from_str(&h.workspace_text()).unwrap();
    let pinned = file["pinned"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
        .unwrap_or_default();
    (
        pinned,
        file["segments"].clone(),
        file["settings"]["visible_columns"].clone(),
    )
}

/// Pins, a segment and the columns are kept by a sync, "set region for all", a change of the
/// named profile and the delete of an integration (the pins of deleted sessions go).
#[tokio::test]
async fn pins_segments_and_columns_survive_the_session_operations() {
    use fake_aws::FakeAccount;
    use leapp_core::{Column, Provider, SessionKind};

    let h = Harness::new().await;
    let accounts = |dev_roles: &[&str]| {
        vec![
            FakeAccount::new(
                "111111111111",
                "prod",
                "prod@example.com",
                &["Admin", "ReadOnly"],
            ),
            FakeAccount::new("222222222222", "dev", "dev@example.com", dev_roles),
        ]
    };
    h.fake.set_sso_accounts(accounts(&["Admin", "Deploy"]));
    let org = h.my_org();
    h.leapp
        .sync_integration(org, &common::no_progress)
        .await
        .unwrap();
    let sso = |account: &str, role: &str| {
        h.leapp
            .workspace()
            .sessions
            .iter()
            .find(|s| {
                matches!(&s.kind, SessionKind::SsoRole { account_id, role_name, .. }
                    if account_id == account && role_name == role)
            })
            .unwrap()
            .id
    };
    let admin = sso("111111111111", "Admin");
    let read_only = sso("111111111111", "ReadOnly");
    let keep = h
        .leapp
        .create_iam_user(h.iam_user("keep", "default"))
        .unwrap();

    h.leapp.set_pinned(keep, true).unwrap();
    h.leapp.set_pinned(admin, true).unwrap();
    h.leapp.set_pinned(read_only, true).unwrap();
    h.leapp
        .save_segment(
            "Mine",
            SessionFilter {
                providers: vec![Provider::SsoRole],
                pinned_only: true,
                ..SessionFilter::default()
            },
        )
        .unwrap();
    h.leapp.set_column_visible(Column::Role, false).unwrap();
    h.leapp.set_column_visible(Column::Region, false).unwrap();

    let before = saved_view_state(&h);
    assert_eq!(before.0.len(), 3);
    assert_eq!(before.1.as_array().unwrap().len(), 1);
    assert_eq!(
        before.2,
        serde_json::json!(["session", "provider", "named_profile"])
    );

    // 1. A sync that removes an unpinned role and adds one.
    h.fake.set_sso_accounts(accounts(&["Admin", "Billing"]));
    h.leapp
        .sync_integration(org, &common::no_progress)
        .await
        .unwrap();
    assert_eq!(saved_view_state(&h), before, "after the sync");

    // 2. Set region for all sessions.
    h.leapp
        .set_region_for_all(org, "eu-central-1")
        .await
        .unwrap();
    assert_eq!(saved_view_state(&h), before, "after set region for all");

    // 3. A change of the named profile of a pinned session.
    h.leapp.change_profile(admin, "other").await.unwrap();
    assert_eq!(saved_view_state(&h), before, "after the profile change");

    // 4. The delete of the integration removes its sessions and their pins, nothing else.
    h.leapp.delete_integration(org).await.unwrap();
    let after = saved_view_state(&h);
    assert_eq!(after.0, vec![keep.to_string()]);
    assert_eq!(after.1, before.1);
    assert_eq!(after.2, before.2);
}
