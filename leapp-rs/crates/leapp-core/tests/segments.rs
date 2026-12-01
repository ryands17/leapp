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
