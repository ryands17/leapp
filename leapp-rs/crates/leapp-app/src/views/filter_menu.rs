//! The filter menu of the toolbar: check boxes for pinned-only, provider, named profile, region and
//! integration. A box tap changes `Ui.filter`, the one filter that the sidebar and the table read.

use std::collections::BTreeSet;

use leapp_core::{Column, IntegrationId, Provider, SessionFilter, Settings, Workspace};
use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, Placement, Popover, popover};
use uuid::Uuid;

use crate::Ui;

/// The space between two sections of the menu.
const SECTION_GAP: f32 = 12.0;

/// The label of a selected profile that is not in the workspace.
const DELETED_PROFILE: &str = "Deleted profile";
/// The label of a selected integration that is not in the workspace.
const DELETED_INTEGRATION: &str = "Deleted integration";

/// The values that the menu offers.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FilterOptions {
    /// The regions that a session uses, and the regions that the filter selects (so that a
    /// selected region that no session uses now can still be cleared). Sorted.
    pub regions: Vec<String>,
    /// Every named profile, then the selected ids that are gone: `(id, name)`.
    pub profiles: Vec<(Uuid, String)>,
    /// Every integration, then the selected ids that are gone: `(id, alias)`.
    pub integrations: Vec<(IntegrationId, String)>,
}

/// What the menu offers for `ws` and the filter `f`.
pub(crate) fn options(ws: &Workspace, f: &SessionFilter) -> FilterOptions {
    let regions: BTreeSet<&String> = ws
        .sessions
        .iter()
        .map(|s| &s.region)
        .chain(&f.regions)
        .collect();
    // A selected id with no match in the workspace (a deleted item) stays, so it can be cleared.
    let mut profiles: Vec<(Uuid, String)> =
        ws.profiles.iter().map(|p| (p.id, p.name.clone())).collect();
    profiles.extend(
        f.profile_ids
            .iter()
            .filter(|id| !ws.profiles.iter().any(|p| p.id == **id))
            .map(|id| (*id, DELETED_PROFILE.to_string())),
    );
    let mut integrations: Vec<(IntegrationId, String)> = ws
        .integrations
        .iter()
        .map(|i| (i.id, i.alias.clone()))
        .collect();
    integrations.extend(
        f.integration_ids
            .iter()
            .filter(|id| ws.integration(**id).is_none())
            .map(|id| (*id, DELETED_INTEGRATION.to_string())),
    );
    FilterOptions {
        regions: regions.into_iter().cloned().collect(),
        profiles,
        integrations,
    }
}

/// Adds `value` to `values`, or removes it if it is there.
fn toggle<T: PartialEq>(values: &mut Vec<T>, value: T) {
    match values.iter().position(|v| *v == value) {
        Some(at) => {
            values.remove(at);
        }
        None => values.push(value),
    }
}

/// The key suffix of a provider: the `SessionKind` tag.
fn provider_tag(p: Provider) -> &'static str {
    match p {
        Provider::IamUser => "iam_user",
        Provider::IamRoleChained => "iam_role_chained",
        Provider::SsoRole => "sso_role",
    }
}

fn provider_label(p: Provider) -> &'static str {
    match p {
        Provider::IamUser => "IAM User",
        Provider::IamRoleChained => "IAM Role Chained",
        Provider::SsoRole => "AWS SSO Role",
    }
}

/// The label of the toolbar button: `Filter`, or `Filter · N` for N groups.
fn button_label(f: &SessionFilter) -> String {
    match f.active_count() {
        0 => "Filter".to_string(),
        n => format!("Filter \u{b7} {n}"),
    }
}

/// One check box keyed `key`. A tap calls `change` on the filter.
fn check(
    k: &Kit,
    key: String,
    label: String,
    on: bool,
    change: impl Fn(&mut SessionFilter) + 'static,
) -> El {
    Checkbox::new(on)
        .label(label)
        .on_toggle(move |s: &mut Ui| {
            let mut filter = s.filter().clone();
            change(&mut filter);
            s.set_filter(filter);
        })
        .build(k)
        .key(key)
}

fn section(k: &Kit, title: &str, boxes: Vec<El>) -> El {
    col()
        .gap(4.0)
        .child(text(title).font(k.ty.ui_medium).color(k.c.text_muted))
        .children(boxes)
}

/// The title of a column in the menu: the header title.
fn column_label(c: Column) -> &'static str {
    match c {
        Column::Session => "Session",
        Column::Role => "Role",
        Column::Provider => "Provider",
        Column::NamedProfile => "Named Profile",
        Column::Region => "Region",
    }
}

/// The key suffix of a column: its `serde` name.
fn column_tag(c: Column) -> &'static str {
    match c {
        Column::Session => "session",
        Column::Role => "role",
        Column::Provider => "provider",
        Column::NamedProfile => "named_profile",
        Column::Region => "region",
    }
}

/// Shows or hides `column`, off the render thread. Only `visible_columns` changes: the new
/// settings are the saved ones of core. An error shows in the toast and the columns stay as the
/// workspace says.
fn toggle_column(s: &mut Ui, column: Column) {
    let leapp = s.leapp.clone();
    s.run(async move {
        let mut settings: Settings = leapp.workspace().settings;
        toggle(&mut settings.visible_columns, column);
        leapp.update_settings(settings)
    });
}

/// A check box for each column but Session.
fn columns_section(s: &Ui, k: &Kit) -> El {
    let boxes = Column::ALL
        .into_iter()
        .filter(|c| *c != Column::Session)
        .map(|c| {
            Checkbox::new(s.ws.settings.visible_columns.contains(&c))
                .label(column_label(c).to_string())
                .on_toggle(move |s: &mut Ui| toggle_column(s, c))
                .build(k)
                .key(format!("chk-column-{}", column_tag(c)))
        })
        .collect();
    section(k, "Columns", boxes)
}

/// The button `btn-filter` of the toolbar. If the menu is open, the menu (keyed `menu-filter`)
/// goes to `layer`.
pub(crate) fn build(s: &Ui, k: &Kit, layer: &mut Vec<El>) -> El {
    let f = s.filter();
    let open = s.filter_menu_open();
    let button = Button::new(button_label(f))
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut Ui| s.toggle_filter_menu())
        .build(k)
        .key("btn-filter");
    let mut popover = Popover::new("menu-filter")
        .trigger(button)
        .open(open)
        .placement(Placement::BottomStart)
        .padding(8.0)
        .label("Filter")
        .on_close(|s: &mut Ui| s.close_filter_menu());
    if open {
        popover = popover.child(body(s, k));
    }
    popover.build(k, layer)
}

fn body(s: &Ui, k: &Kit) -> El {
    let f = s.filter();
    let o = options(&s.ws, f);
    let mut sections = vec![section(
        k,
        "Pinned only",
        vec![check(
            k,
            "chk-pinned-only".to_string(),
            "Pinned only".to_string(),
            f.pinned_only,
            |f| f.pinned_only = !f.pinned_only,
        )],
    )];
    sections.push(section(
        k,
        "Provider",
        Provider::ALL
            .into_iter()
            .map(|p| {
                check(
                    k,
                    format!("chk-provider-{}", provider_tag(p)),
                    provider_label(p).to_string(),
                    f.providers.contains(&p),
                    move |f| toggle(&mut f.providers, p),
                )
            })
            .collect(),
    ));
    if !o.profiles.is_empty() {
        sections.push(section(
            k,
            "Named profile",
            o.profiles
                .into_iter()
                .map(|(id, name)| {
                    check(
                        k,
                        format!("chk-profile-{id}"),
                        name,
                        f.profile_ids.contains(&id),
                        move |f| toggle(&mut f.profile_ids, id),
                    )
                })
                .collect(),
        ));
    }
    if !o.regions.is_empty() {
        sections.push(section(
            k,
            "Region",
            o.regions
                .into_iter()
                .map(|region| {
                    let on = f.regions.contains(&region);
                    check(
                        k,
                        format!("chk-region-{region}"),
                        region.clone(),
                        on,
                        move |f| toggle(&mut f.regions, region.clone()),
                    )
                })
                .collect(),
        ));
    }
    if !o.integrations.is_empty() {
        sections.push(section(
            k,
            "Integration",
            o.integrations
                .into_iter()
                .map(|(id, alias)| {
                    check(
                        k,
                        format!("chk-integration-{id}"),
                        alias,
                        f.integration_ids.contains(&id),
                        move |f| toggle(&mut f.integration_ids, id),
                    )
                })
                .collect(),
        ));
    }
    sections.push(columns_section(s, k));
    sections.push(
        Button::new("Save segment\u{2026}")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut Ui| {
                s.close_filter_menu();
                super::segment_dialog::open(s);
            })
            .build(k)
            .key("btn-save-segment"),
    );
    let list = col().key("menu-filter").gap(SECTION_GAP).children(sections);
    // A list taller than the window scrolls.
    col()
        .min_h(0.0)
        .child(popover::fit_scroll(row().child(list)))
}
