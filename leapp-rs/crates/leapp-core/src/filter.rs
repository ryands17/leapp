//! The session filter (F6 design 4): one value for the search text, pinned-only, providers,
//! named profiles, regions and integrations. The live filter and the filter of a segment are
//! the same type, so core tests cover the match rule.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{IntegrationId, Session, SessionKind, Workspace};

/// The provider type of a session: the tag of its `SessionKind`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    IamUser,
    IamRoleChained,
    SsoRole,
}

impl Provider {
    pub const ALL: [Provider; 3] = [
        Provider::IamUser,
        Provider::IamRoleChained,
        Provider::SsoRole,
    ];

    pub fn of(kind: &SessionKind) -> Provider {
        match kind {
            SessionKind::IamUser { .. } => Provider::IamUser,
            SessionKind::IamRoleChained { .. } => Provider::IamRoleChained,
            SessionKind::SsoRole { .. } => Provider::SsoRole,
        }
    }
}

/// Inside one group the values combine with OR; across groups with AND. An empty group does not
/// filter. A value that names something that is gone matches nothing in its group.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SessionFilter {
    /// Case-insensitive substring of name, role, named profile, region or account number.
    pub search: String,
    pub pinned_only: bool,
    pub providers: Vec<Provider>,
    pub profile_ids: Vec<Uuid>,
    pub regions: Vec<String>,
    pub integration_ids: Vec<IntegrationId>,
}

/// The sidebar item that a filter highlights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    All,
    Pinned,
    Integration(IntegrationId),
    /// The position in `Workspace::segments`.
    Segment(usize),
}

impl SessionFilter {
    /// The filter of a click on an integration: that integration only.
    pub fn only_integration(id: IntegrationId) -> SessionFilter {
        SessionFilter {
            integration_ids: vec![id],
            ..SessionFilter::default()
        }
    }

    /// The filter of a click on "Pinned": pinned-only and nothing else.
    pub fn only_pinned() -> SessionFilter {
        SessionFilter {
            pinned_only: true,
            ..SessionFilter::default()
        }
    }

    /// True if no group is set and pinned-only is off. The search text is ignored.
    pub fn is_empty(&self) -> bool {
        self.active_count() == 0
    }

    /// The number of groups that are set, plus one for pinned-only. The search text is not
    /// counted.
    pub fn active_count(&self) -> usize {
        [
            !self.providers.is_empty(),
            !self.profile_ids.is_empty(),
            !self.regions.is_empty(),
            !self.integration_ids.is_empty(),
            self.pinned_only,
        ]
        .into_iter()
        .filter(|set| *set)
        .count()
    }

    /// The sessions that pass the filter, in workspace order (no sort).
    pub fn shown<'a>(&self, ws: &'a Workspace) -> Vec<&'a Session> {
        // An integration includes the chained sessions below its SSO sessions, at each depth.
        let in_integrations: HashSet<_> = self
            .integration_ids
            .iter()
            .flat_map(|id| ws.sessions_of(*id))
            .flat_map(|root| {
                let below = ws.descendants(root);
                std::iter::once(root).chain(below)
            })
            .collect();
        let needle = self.search.to_lowercase();
        let profile_names: HashMap<Uuid, String> = if needle.is_empty() {
            HashMap::new()
        } else {
            ws.profiles
                .iter()
                .map(|p| (p.id, p.name.to_lowercase()))
                .collect()
        };
        ws.sessions
            .iter()
            .filter(|s| {
                (!self.pinned_only || ws.pinned.contains(&s.id))
                    && (self.providers.is_empty()
                        || self.providers.contains(&Provider::of(&s.kind)))
                    && (self.profile_ids.is_empty() || self.profile_ids.contains(&s.profile_id))
                    && (self.regions.is_empty() || self.regions.contains(&s.region))
                    && (self.integration_ids.is_empty() || in_integrations.contains(&s.id))
                    && (needle.is_empty() || matches_search(s, &needle, &profile_names))
            })
            .collect()
    }

    /// True if both filters make the same choices: the groups compare as sets (order and
    /// duplicates do not matter), the search text and pinned-only compare as they are.
    fn same_choices(&self, other: &SessionFilter) -> bool {
        fn same_set<T: Eq + std::hash::Hash>(a: &[T], b: &[T]) -> bool {
            a.iter().collect::<HashSet<_>>() == b.iter().collect::<HashSet<_>>()
        }
        self.search == other.search
            && self.pinned_only == other.pinned_only
            && same_set(&self.providers, &other.providers)
            && same_set(&self.profile_ids, &other.profile_ids)
            && same_set(&self.regions, &other.regions)
            && same_set(&self.integration_ids, &other.integration_ids)
    }

    /// The sidebar item to highlight (design 4.2): a segment whose filter equals this one (the
    /// groups compare as sets; the first one; the search text counts); else "All Sessions" when nothing is set; "Pinned"
    /// when only pinned-only is set; an integration when only it is set; else nothing. The search
    /// text does not matter for the last three.
    pub fn nav(&self, ws: &Workspace) -> Option<Nav> {
        if let Some(i) = ws
            .segments
            .iter()
            .position(|seg| seg.filter.same_choices(self))
        {
            return Some(Nav::Segment(i));
        }
        let groups = self.active_count();
        if groups == 0 {
            return Some(Nav::All);
        }
        if groups == 1 && self.pinned_only {
            return Some(Nav::Pinned);
        }
        match self.integration_ids.as_slice() {
            [id] if groups == 1 => Some(Nav::Integration(*id)),
            _ => None,
        }
    }
}

/// `needle` is lower case.
fn matches_search(s: &Session, needle: &str, profile_names: &HashMap<Uuid, String>) -> bool {
    let has = |text: &str| text.to_lowercase().contains(needle);
    has(&s.name)
        || s.role_name().is_some_and(has)
        || profile_names
            .get(&s.profile_id)
            .is_some_and(|name| name.contains(needle))
        || has(&s.region)
        || s.account().is_some_and(|a| has(&a))
}
