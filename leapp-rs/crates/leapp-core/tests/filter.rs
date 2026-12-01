mod common;

use common::Harness;
use leapp_core::{
    IntegrationId, Nav, NewIamRoleChained, Provider, Segment, Session, SessionFilter, SessionKind,
    SessionStatus, Workspace,
};
use uuid::Uuid;

const READONLY_ARN: &str = "arn:aws:iam::123456789012:role/ReadOnly";

fn names(sessions: Vec<&Session>) -> Vec<String> {
    sessions.into_iter().map(|s| s.name.clone()).collect()
}

fn search(text: &str) -> SessionFilter {
    SessionFilter {
        search: text.to_string(),
        ..SessionFilter::default()
    }
}

/// `prod-admin` (profile `default`, eu-west-1), `dev` (profile `dev`, us-east-1) and the chained
/// `prod-readonly` below `dev` (profile `ci`, role ReadOnly of account 123456789012).
async fn workspace() -> Workspace {
    let h = Harness::new().await;
    h.leapp
        .create_iam_user(h.iam_user("prod-admin", "default"))
        .unwrap();
    let mut dev = h.iam_user("dev", "dev");
    dev.region = "us-east-1".into();
    let dev = h.leapp.create_iam_user(dev).unwrap();
    h.leapp
        .create_iam_role_chained(NewIamRoleChained {
            name: "prod-readonly".into(),
            parent_session_id: dev,
            role_arn: READONLY_ARN.into(),
            role_session_name: None,
            external_id: None,
            profile_name: "ci".into(),
            region: "eu-west-1".into(),
        })
        .unwrap();
    h.leapp.workspace()
}

fn id_of(ws: &Workspace, name: &str) -> Uuid {
    ws.sessions.iter().find(|s| s.name == name).unwrap().id
}

fn profile_id(ws: &Workspace, name: &str) -> Uuid {
    ws.profiles.iter().find(|p| p.name == name).unwrap().id
}

fn sso(name: &str, integration_id: IntegrationId) -> Session {
    Session {
        id: Uuid::new_v4(),
        name: name.into(),
        region: "us-east-1".into(),
        profile_id: Uuid::new_v4(),
        status: SessionStatus::Inactive,
        start_time: None,
        session_token_expiration: None,
        kind: SessionKind::SsoRole {
            role_arn: "arn:aws:iam::999988887777/Admin".into(),
            account_id: "999988887777".into(),
            role_name: "Admin".into(),
            integration_id,
            email: "a@example.com".into(),
        },
    }
}

fn chained(name: &str, parent: &Session) -> Session {
    Session {
        kind: SessionKind::IamRoleChained {
            role_arn: READONLY_ARN.into(),
            parent_session_id: parent.id,
            role_session_name: None,
            external_id: None,
        },
        ..sso(name, Uuid::new_v4())
    }
}

#[tokio::test]
async fn search_matches_each_field_without_case() {
    let ws = workspace().await;
    let shown = |text: &str| names(search(text).shown(&ws));

    assert_eq!(shown("PROD"), ["prod-admin", "prod-readonly"]);
    // The role of a chained session.
    assert_eq!(shown("readonly"), ["prod-readonly"]);
    // The region.
    assert_eq!(shown("us-east"), ["dev"]);
    // The account number comes from the role ARN of a chained session.
    assert_eq!(shown("123456789012"), ["prod-readonly"]);
    // The named profile: only `prod-readonly` has the profile `ci`.
    assert_eq!(shown("CI"), ["prod-readonly"]);
    assert!(shown("no-such-text").is_empty());
}

#[tokio::test]
async fn search_matches_the_role_and_account_of_an_sso_session() {
    let mut ws = Workspace::new();
    ws.sessions.push(sso("sandbox", Uuid::new_v4()));
    ws.sessions.push(Session {
        name: "other".into(),
        kind: SessionKind::IamUser {
            mfa_device: None,
            account: None,
        },
        ..sso("x", Uuid::new_v4())
    });

    assert_eq!(names(search("admin").shown(&ws)), ["sandbox"]);
    assert_eq!(names(search("99998888").shown(&ws)), ["sandbox"]);
}

#[tokio::test]
async fn groups_combine_with_and_values_with_or() {
    let ws = workspace().await;
    let f = SessionFilter {
        providers: vec![Provider::IamUser],
        regions: vec!["eu-west-1".into(), "us-east-1".into()],
        ..SessionFilter::default()
    };
    assert_eq!(names(f.shown(&ws)), ["prod-admin", "dev"]);

    let f = SessionFilter {
        profile_ids: vec![profile_id(&ws, "dev")],
        ..f
    };
    assert_eq!(names(f.shown(&ws)), ["dev"]);
}

#[tokio::test]
async fn an_integration_includes_the_chained_sessions_below_its_sessions() {
    let i = Uuid::new_v4();
    let a = sso("A", i);
    let b = chained("B", &a);
    let c = chained("C", &b);
    let other = sso("other", Uuid::new_v4());
    let mut ws = Workspace::new();
    ws.sessions = vec![c, other, b, a];

    assert_eq!(
        names(SessionFilter::only_integration(i).shown(&ws)),
        ["C", "B", "A"]
    );
}

#[tokio::test]
async fn a_missing_value_matches_nothing_in_its_group() {
    let ws = workspace().await;
    let gone_profile = SessionFilter {
        profile_ids: vec![Uuid::new_v4()],
        ..SessionFilter::default()
    };
    assert!(gone_profile.shown(&ws).is_empty());

    let gone_region = SessionFilter {
        regions: vec!["xx-gone-1".into()],
        ..SessionFilter::default()
    };
    assert!(gone_region.shown(&ws).is_empty());

    assert!(
        SessionFilter::only_integration(Uuid::new_v4())
            .shown(&ws)
            .is_empty()
    );

    // A missing value beside a present one: OR keeps the present one.
    let mixed = SessionFilter {
        regions: vec!["xx-gone-1".into(), "us-east-1".into()],
        ..SessionFilter::default()
    };
    assert_eq!(names(mixed.shown(&ws)), ["dev"]);
}

#[tokio::test]
async fn pinned_only_shows_the_pinned_sessions() {
    let mut ws = workspace().await;
    ws.pinned = vec![id_of(&ws, "dev")];
    assert_eq!(names(SessionFilter::only_pinned().shown(&ws)), ["dev"]);
    assert_eq!(SessionFilter::default().shown(&ws).len(), 3);
}

#[tokio::test]
async fn is_empty_and_active_count_ignore_the_search() {
    assert!(search("x").is_empty());
    assert_eq!(search("x").active_count(), 0);
    let f = SessionFilter {
        pinned_only: true,
        providers: vec![Provider::SsoRole],
        regions: vec!["eu-west-1".into()],
        ..SessionFilter::default()
    };
    assert!(!f.is_empty());
    assert_eq!(f.active_count(), 3);
}

#[tokio::test]
async fn nav_follows_the_highlight_rule() {
    let i = Uuid::new_v4();
    let mut ws = Workspace::new();
    let by_provider = SessionFilter {
        providers: vec![Provider::IamUser],
        ..SessionFilter::default()
    };
    let by_region = SessionFilter {
        regions: vec!["eu-west-1".into()],
        ..SessionFilter::default()
    };
    let seg = |name: &str, filter: &SessionFilter| Segment {
        name: name.into(),
        filter: filter.clone(),
    };
    ws.segments = vec![seg("a", &by_provider), seg("b", &by_region)];

    assert_eq!(search("x").nav(&ws), Some(Nav::All));
    assert_eq!(SessionFilter::only_pinned().nav(&ws), Some(Nav::Pinned));
    assert_eq!(
        SessionFilter::only_integration(i).nav(&ws),
        Some(Nav::Integration(i))
    );
    let two = SessionFilter {
        providers: vec![Provider::IamUser],
        regions: vec!["eu-west-1".into()],
        ..SessionFilter::default()
    };
    assert_eq!(two.nav(&ws), None);
    assert_eq!(by_region.nav(&ws), Some(Nav::Segment(1)));
    // The search text counts for a segment match.
    let with_search = SessionFilter {
        search: "x".into(),
        ..by_region.clone()
    };
    assert_eq!(with_search.nav(&ws), None);

    // A segment match wins over the integration rule; the first equal segment wins.
    ws.segments = vec![
        seg("c", &SessionFilter::only_integration(i)),
        seg("d", &SessionFilter::only_integration(i)),
    ];
    assert_eq!(
        SessionFilter::only_integration(i).nav(&ws),
        Some(Nav::Segment(0))
    );
}

#[tokio::test]
async fn nav_compares_the_groups_as_sets() {
    let mut ws = Workspace::new();
    let saved = SessionFilter {
        regions: vec!["eu-west-1".into(), "us-east-1".into()],
        providers: vec![Provider::IamUser, Provider::SsoRole],
        ..SessionFilter::default()
    };
    ws.segments = vec![Segment {
        name: "a".into(),
        filter: saved,
    }];
    // The same choices in another order, with a duplicate (untick then retick).
    let reordered = SessionFilter {
        regions: vec!["us-east-1".into(), "eu-west-1".into(), "us-east-1".into()],
        providers: vec![Provider::SsoRole, Provider::IamUser],
        ..SessionFilter::default()
    };
    assert_eq!(reordered.nav(&ws), Some(Nav::Segment(0)));
    // A different set still does not match.
    let fewer = SessionFilter {
        regions: vec!["eu-west-1".into()],
        providers: vec![Provider::SsoRole, Provider::IamUser],
        ..SessionFilter::default()
    };
    assert_ne!(fewer.nav(&ws), Some(Nav::Segment(0)));
}
