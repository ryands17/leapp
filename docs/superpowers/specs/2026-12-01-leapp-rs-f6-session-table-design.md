# Leapp RS F6: session table functions

Status: approved by the owner on 2026-12-01. Base spec: `docs/superpowers/specs/2026-11-23-leapp-rs-design.md`
(sections 12, 14.1, 14.3, 14.4, 16 F6). This document records only the decisions on top of that
spec. Where they differ, this document wins.

## 1. Intent

The owner has about 20 sessions, most of them AWS SSO sessions of work accounts. F6 makes it fast
to find one session and to start it: type a part of its name, role or account and see it at once.
Search is the main value. Pins, the filter menu, segments, columns and keyboard control come
after it.

Success: the owner types "prod" and sees only the matching rows; presses the down arrow and
Enter, and the session starts.

## 2. Goals, non-goals, anti-goals

Goals (base spec 16 F6):
- Search box in the toolbar.
- Filter menu (base spec 14.4) with the groups: pinned only, provider types, named profiles,
  regions, integrations.
- Pin / Unpin in the row menu; "Pinned" item in the sidebar.
- Segments: save, apply, delete; listed in the sidebar.
- Column selector (`visible_columns`); the Role column already exists.
- Keyboard: arrow keys move the selection, Enter starts or stops, Cmd+F focuses search, Esc
  clears search.
- Existing: sort (active first, then name) and the empty state stay as they are.

Non-goals:
- No sort by a column header. No column resize or reorder.
- No "date" filter or "type" filter of Leapp (`dateFilter`, `typeFilter`).
- The current filter and search text are not saved across a restart.
- No search inside the sidebar.

Anti-goals (a failure even if it works):
- The sidebar and the filter menu show a different filter (two sources of truth).
- A pin or segment change that loses other workspace data, or that writes the workspace while a
  keychain call holds the `state` lock (CLAUDE.md lock rule).
- A row menu or key action that acts on the wrong session when the shown rows change (actions use
  the session id, never the row index). Active and `Pending` sessions get no special visibility:
  the filter can hide them like any other session.
- A test that touches the real `~/.aws`, the real keychain, real AWS or opens a real browser.

## 3. Constraints

- Existing patterns: `Leapp` core with `state: Mutex<State>`; the Rune headless harness
  `AppHarness`; element keys are the test contract (`leapp-rs/CLAUDE.md`).
- Workspace format: new fields `pinned` (list of session ids), `segments` (list of
  `{ name, filter }`) and `settings.visible_columns`, with the shapes of base spec section 12.
  Each new field has `#[serde(default)]`, so a workspace of F0 to F5 loads without change.
  `WORKSPACE_VERSION` stays 1.
- Rune has key events (`on_key`), focus control (`Tx::focus`) and a text input in `rune-kit`.
  No new UI library.
- All subagents (implementers, fixers, reviewers, commit agent) run on Sonnet (owner decision for
  F6). Implementers and fixers never commit. Reviewers also run the `rust-review` skill. One
  signed commit per task or fix; never `git push --force`.

## 4. Decisions

### 4.1 Made with the owner

- Option A: one filter. The search text, pinned-only, provider types, named profiles, regions and
  integrations are one filter state (Leapp's `GlobalFilters` has `integrationFilter` in the same
  group).
  - Inside one group the selected values combine with OR; across groups with AND. An empty group
    does not filter.
  - "All Sessions" clears the full filter (search text too).
  - "Pinned" sets the filter to pinned-only and nothing else.
  - A click on an integration sets the filter to that integration only. An integration match
    includes the chained sessions below its SSO sessions, at each depth (as in F4).
  - A segment saves the full filter, the integrations included. A click on a segment replaces
    the current filter with the segment's filter.
- Search matches the name, role, named profile, region and account number, case-insensitive, as
  a substring. Esc clears it; Cmd+F focuses it.
- Delivery order (tracer bullet first): search first, then pins, filter menu, segments, columns,
  keyboard.

### 4.2 Made by the designer (the owner can change them)

| Decision | Reason |
|---|---|
| The account number of a chained session comes from its `role_arn` (the 5th `:` field). IAM User uses its stored account (if known). SSO uses `account_id`. | Search finds every kind by account. |
| The role of a session for search is the same text as the Role column (`role_name`). | One meaning of "role". |
| The `Filter` button shows the number of active groups and the pinned flag, for example "Filter · 2". The search text does not count. | The user sees that rows are hidden. |
| A pinned row shows a small pin icon beside its name. | Pins are visible without the Pinned view. |
| "Save segment…" is in the filter menu; it asks for a name. An empty name is refused. A name that exists asks to replace the old segment. | One place for filter actions. |
| A segment's `⋯` menu in the sidebar has "Delete". No confirm (a segment is cheap to make again). | Small. |
| "Columns" is in the filter menu with one check box per column. The Session column can not be hidden. The status dot and `⋯` are not columns. | Base spec `visible_columns` list. |
| A single click selects a row; a double-click starts or stops (as now). The selection is a session id, so it stays on the same session when the sort changes. If the selected session is hidden by the filter, the selection clears. | Arrow keys need a selection. |
| Up and Down move the selection in the shown order; at the ends they stop. Enter on the selection starts or stops it. Keys work while the table has focus, not while a text field or dialog has focus. | Same as a list in macOS. |
| The current filter is not saved. After a restart the app shows "All Sessions". | Base spec saves only pins, segments and columns. |
| A session delete also removes its id from `pinned`. A load drops pin ids that have no session. | No dead pins. |
| A segment that names a profile, region or integration that is gone still applies; the missing value matches nothing in its group. | No silent change of a saved segment. |
| When a filter shows no rows but sessions exist, the table shows "No sessions match the filter" and a "Clear filter" button. The "No sessions yet" empty state stays for a workspace with no sessions. | The user is never stuck with an empty table. |
| Segment filter shape (saved in `workspace.json`): `{ "search": "", "pinned_only": false, "providers": ["iam_user" \| "iam_role_chained" \| "sso_role"], "profile_ids": [uuid], "regions": ["eu-west-1"], "integration_ids": [uuid] }`. Each field has `#[serde(default)]`. The same type is the live filter and lives in `leapp-core`, with the match function, so core tests cover it. | Ids survive a rename of a profile or an integration. Region codes and the provider tag of `SessionKind` are stable. |
| A segment saves the search text too (as Leapp does). | A segment is the full filter. |
| Sidebar highlight: "All Sessions" when no group is set and pinned-only is off (the search text does not matter); "Pinned" when only pinned-only is set; an integration when only that integration is set; a segment when the full filter (search text included) equals the segment's filter; else nothing. When two segments are equal, the first is highlighted. | One rule from one state, so the sidebar and the menu never disagree. |
| Save segment: the name is trimmed; an empty name is refused; an empty filter can be saved. Names compare case-insensitive. A replace keeps the segment's place in the list and its first name. New segments go at the end. | Simple and predictable. |
| Filter menu options: providers = the 3 types, always; named profiles = all profiles of the workspace; regions = the regions that sessions use, plus each region that is selected now; integrations = all integrations. A selected value that no session uses still shows, so the user can clear it. | About 20 sessions: short lists, no dead choices. |
| A single click on a row only selects it; it does not change the double-click, the right-click or the `⋯` menu. Down or Up with no selection selects the first or the last shown row. The table takes key focus on a click on a row. | No change to F0 to F5 behaviour. |
| Element keys follow the existing style (`fld-…`, `btn-…`, `chk-…`, `nav-…`, `menu-…`); the plan lists them and `leapp-rs/CLAUDE.md` gets them at the end. | Keys are the test contract. |

## 5. Approaches considered

| | Approach | Trade-off | Decision |
|---|---|---|---|
| A | One filter: sidebar items and filter menu set the same state; segments save the full filter | One truth; matches Leapp. A sidebar click replaces menu choices. | **Chosen by the owner** |
| B | Sidebar picks a view (All, Pinned, integration, segment); the filter menu narrows inside it | Menu choices survive a view change; two states can disagree, and a segment can not hold an integration. | Not chosen |

## 6. Left to the builder

- Module layout (for example a `filter.rs` in `leapp-app` or `leapp-core` for the match logic,
  `views/filter_menu.rs`, `views/search.rs`).
- Core API for pins, segments and columns (for example `set_pinned(id, bool)`,
  `save_segment(name, filter)`, `delete_segment(name)`, `update_settings`).
- The exact layout of the filter menu popup and the save-segment name prompt.
- Search debounce (none is needed for about 20 sessions).

## 7. Acceptance

The acceptance tests of base spec 16 F6:
- Search "prod" shows only matching rows; Esc clears it.
- Filter by provider and region combine with AND across groups, OR inside a group.
- Pin → the row is in the "Pinned" view; pins survive a restart.
- Save a segment → it is in the sidebar after a restart; a click on it sets the filter.
- Hide the Role column → the column is gone; the setting is saved.

Plus:
- A click on an integration and then on a segment, and "All Sessions", each leave one filter that
  the sidebar highlight and the filter menu both show.
- Down arrow and Enter start the selected session (with `fake-aws`).
- A workspace file of F5 (no `pinned`, `segments`, `visible_columns`) loads, and all columns show.
- A deleted session's pin is gone from `workspace.json`.
