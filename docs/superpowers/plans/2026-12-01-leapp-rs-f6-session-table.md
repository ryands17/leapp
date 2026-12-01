# Leapp RS F6: session table functions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Search, one shared filter (sidebar + filter menu), pins, segments, a column selector and
keyboard control for the session table.

**Architecture:** A `SessionFilter` type in `leapp-core` is the live filter of the UI and the saved
filter of a segment. Core owns the match rule and the sidebar-highlight rule, so core integration
tests cover them. The app keeps one `SessionFilter` in `Ui` (it replaces `filter:
Option<IntegrationId>`), and every sidebar item and the filter menu read and write it.

**Tech Stack:** Rust 2024, `leapp-core`, `leapp-app` on Rune and `rune-kit` (`TextInput`,
`Checkbox`, `on_key`, `Tx::focus`), the headless `AppHarness`.

**Spec:** `docs/superpowers/specs/2026-12-01-leapp-rs-f6-session-table-design.md` (on top of
`docs/superpowers/specs/2026-11-23-leapp-rs-design.md` sections 12, 14.1, 14.3, 14.4, 16 F6).

## Global Constraints

- Run all commands in `leapp-rs/`. Gate for each task: `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`.
- One filter (owner, option A): search text, pinned-only, providers, named profiles, regions and
  integrations are one `SessionFilter`. OR inside a group, AND across groups, an empty group does
  not filter.
- An integration match includes the chained sessions below its SSO sessions, at each depth
  (`Workspace::sessions_of` + `Workspace::descendants`, as in F4).
- Search: case-insensitive substring of name, role (`role_name` for SSO and chained, none for IAM
  User), named profile name, region code, account number (`Session::account()`).
- New workspace fields `pinned: Vec<SessionId>`, `segments: Vec<Segment>`,
  `settings.visible_columns: Vec<Column>`; each `#[serde(default)]`; `WORKSPACE_VERSION` stays 1.
  Default `visible_columns`: `["session", "role", "provider", "named_profile", "region"]`.
- Segment filter JSON: `{ "search": "", "pinned_only": false, "providers": [..], "profile_ids":
  [uuid], "regions": ["eu-west-1"], "integration_ids": [uuid] }`; providers are `"iam_user"`,
  `"iam_role_chained"`, `"sso_role"` (the `SessionKind` tags).
- Copy, exact: "Pinned", "Segments", "Filter", "Filter · N", "Save segment…", "Columns",
  "No sessions match the filter", "Clear filter", "Pin", "Unpin", "Delete",
  "Search sessions…" (placeholder), "A segment needs a name.",
  "Replace the segment \"<name>\"?" with buttons "Replace" and "Cancel".
- The current filter and search are not saved; after a restart the UI shows "All Sessions".
- Actions use the session id, never the row index. The filter can hide active and `Pending`
  sessions.
- Never write the keychain while `state` is held; never hold a std guard across `.await`.
- Tests never touch the real `~/.aws`, the real keychain, real AWS or a real browser.
- Element keys are the test contract; the new keys are in each task and go into
  `leapp-rs/CLAUDE.md` in Task 7.
- Process: all subagents run on Sonnet. Implementers and fixers never commit; they list changed
  files in the report. A Sonnet commit agent makes one signed commit per task or fix.

## Review Focus

1. A segment or the filter menu names a profile, region or integration that was deleted: the
   segment still applies, the missing value matches nothing, the menu still shows the selected
   value so it can be cleared. Test in Task 1 (core) and Task 3 (app).
2. A session is deleted while it is pinned or selected: the pin leaves `workspace.json`, the
   selection clears, Enter does nothing. Tests in Task 2 and Task 6.
3. A workspace file from F5 (no `pinned`, `segments`, `visible_columns`) loads, all columns show,
   and a save writes the new fields. Test in Task 1 and Task 5 (`workspace_compat.rs`).
4. Typing in the search box (or a dialog field) with a selected row: Up, Down and Enter go to the
   text field, not to the table; Enter does not start a session. Test in Task 6.
5. A filter that hides every row: the table shows "No sessions match the filter" and
   "Clear filter", not "No sessions yet". Test in Task 1.

---

### Task 1: Filter model in core, and search in the app (tracer)

**Files:**
- Create: `crates/leapp-core/src/filter.rs`
- Modify: `crates/leapp-core/src/model.rs` (Workspace fields, `Segment`), `crates/leapp-core/src/lib.rs` (exports)
- Modify: `crates/leapp-app/src/lib.rs` (`Ui.filter: SessionFilter`, search `TextEdit`), `crates/leapp-app/src/views/main_window.rs` (search box, `sorted`, no-match state), `crates/leapp-app/src/views/sidebar.rs`, `crates/leapp-app/src/views/integration_menu.rs` (`filter`/`set_filter`)
- Test: `crates/leapp-core/tests/filter.rs`, `crates/leapp-app/tests/search.rs`, `crates/leapp-core/tests/workspace_compat.rs`

**Interfaces:**
- Produces (core, exported from `leapp_core`):
  - `#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)] #[serde(default)] pub struct SessionFilter { pub search: String, pub pinned_only: bool, pub providers: Vec<Provider>, pub profile_ids: Vec<Uuid>, pub regions: Vec<String>, pub integration_ids: Vec<IntegrationId> }`
  - `#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)] #[serde(rename_all = "snake_case")] pub enum Provider { IamUser, IamRoleChained, SsoRole }` with `Provider::of(&SessionKind) -> Provider` and `Provider::ALL: [Provider; 3]`.
  - `SessionFilter::shown<'a>(&self, ws: &'a Workspace) -> Vec<&'a Session>` (workspace order; no sort).
  - `SessionFilter::is_empty(&self) -> bool` (no group set, pinned-only off, search ignored) and `SessionFilter::active_count(&self) -> usize` (number of non-empty groups, +1 for pinned-only; search not counted).
  - `pub enum Nav { All, Pinned, Integration(IntegrationId), Segment(usize) }` and `SessionFilter::nav(&self, ws: &Workspace) -> Option<Nav>` with the design 4.2 highlight rule (segment index = position in `ws.segments`; first equal segment wins; a segment match wins over All/Pinned/Integration).
  - `SessionFilter::only_integration(id) -> SessionFilter`, `SessionFilter::only_pinned() -> SessionFilter`.
  - `Workspace` fields: `#[serde(default)] pub pinned: Vec<SessionId>`, `#[serde(default)] pub segments: Vec<Segment>`; `#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)] pub struct Segment { pub name: String, pub filter: SessionFilter }`.
  - `Session::role_name(&self) -> Option<&str>` in `model.rs` (moves the app's `role_name` rule to core; the app Role column uses it).
- Produces (app): `Ui::filter(&self) -> &SessionFilter`, `Ui::set_filter(&mut self, f: SessionFilter)`; `pub fn shown_ids(&self) -> Vec<SessionId>` on `Ui` (the rows in shown order), for tests.

- [ ] **Step 1: Write the failing core tests** in `crates/leapp-core/tests/filter.rs`, using the core `Harness` and building a workspace with: IAM User `prod-admin` (profile `default`, `eu-west-1`), IAM User `dev` (profile `dev`, `us-east-1`), chained `prod-readonly` below `dev` with role ARN `arn:aws:iam::123456789012:role/ReadOnly`; for SSO rows use `Workspace` values built in the test (sessions with `SessionKind::SsoRole`) since `shown` is pure.
  - `search_matches_each_field_without_case`: `"PROD"` → `prod-admin`, `prod-readonly`; `"readonly"` → `prod-readonly` (role); `"us-east"` → `dev`; `"123456789012"` → `prod-readonly`; profile name `"dev"` → `dev`, `prod-readonly` only if its profile is `dev`.
  - `groups_combine_with_and_values_with_or`: providers `[IamUser]` + regions `["eu-west-1","us-east-1"]` → both IAM Users; add `profile_ids=[dev]` → only `dev`.
  - `an_integration_includes_the_chained_sessions_below_its_sessions`: SSO role `A` of integration `I`, chained `B` under `A`, chained `C` under `B`; `only_integration(I)` → `A, B, C`.
  - `a_missing_value_matches_nothing_in_its_group`: `profile_ids=[Uuid::new_v4()]` → empty; `regions=["xx-gone-1"]` + other groups empty → empty.
  - `pinned_only_shows_the_pinned_sessions`: `ws.pinned=[dev]` → `dev` only.
  - `nav_follows_the_highlight_rule`: empty filter with search `"x"` → `Some(Nav::All)`; `only_pinned()` → `Pinned`; `only_integration(I)` → `Integration(I)`; providers+regions → `None`; filter equal to `ws.segments[1].filter` (and `[0]` different) → `Segment(1)`; two equal segments → `Segment(0)`.
  - In `workspace_compat.rs`: `a_workspace_from_f5_loads_with_no_pins_and_no_segments` (a JSON file with no `pinned`/`segments` loads; both empty; a save writes `"pinned": []` and `"segments": []`).
- [ ] **Step 2: Run** `cargo test -p leapp-core --test filter --test workspace_compat`. Expected: FAIL (types missing).
- [ ] **Step 3: Implement** `filter.rs` and the model fields. `shown` builds the integration set once (roots + descendants) and the profile-name map once, then filters.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Write the failing app tests** in `crates/leapp-app/tests/search.rs` (sessions made with `iam_user` in `with_setup`):
  - `typing_in_search_shows_only_matching_rows`: sessions `prod-admin`, `dev`, `prod-db`; tap `fld-search`, `type_text("prod")` → `row_keys()` are the rows of `prod-admin` and `prod-db` only, in name order.
  - `esc_clears_the_search`: after the above, `press(Key::Escape)` → 3 rows, `fld-search` text empty.
  - `a_filter_with_no_rows_offers_clear_filter`: search `"zzz"` → `has("filter-empty")`, `text_of("filter-empty") == "No sessions match the filter"`, not `has("empty-state")`; tap `btn-clear-filter` → 3 rows and empty search.
  - `all_sessions_clears_the_search_and_the_integration`: add an integration in setup; tap `nav-integration-<id>`, type in search, tap `nav-all-sessions` → all rows, empty search.
  - Keep the F4 integration-filter tests green (they now go through `SessionFilter::only_integration`).
- [ ] **Step 6: Run** `cargo test -p leapp-app --test search`. Expected: FAIL.
- [ ] **Step 7: Implement** the search box in the toolbar (`fld-search`, placeholder "Search sessions…", between `btn-sync-all` and the spacer, width 240), Esc in the field clears it, the `Ui.filter` swap, `sorted` uses `SessionFilter::shown` then the existing sort, and the no-match state (`filter-empty` text + `btn-clear-filter` button). Sidebar highlight uses `nav()`.
- [ ] **Step 8: Run** the gate (Global Constraints). Expected: all PASS.

### Task 2: Pins

**Files:**
- Create: `crates/leapp-core/src/pins.rs` (or add to `lib.rs` if under 40 lines)
- Modify: `crates/leapp-core/src/sessions/edit.rs` (delete removes pins), `crates/leapp-core/src/store.rs` (load drops dead pins), `crates/leapp-app/src/views/row_menu.rs`, `crates/leapp-app/src/views/sidebar.rs`, `crates/leapp-app/src/views/main_window.rs`
- Modify: `crates/leapp-app/tests/common/mod.rs` (add `AppHarness::reopen(self) -> AppHarness`: a new `Leapp` and `Ui` on the same `home`, `store`, `fake` and clock)
- Test: `crates/leapp-core/tests/pins.rs`, `crates/leapp-app/tests/pins.rs`

**Interfaces:**
- Consumes: `Workspace::pinned`, `SessionFilter::only_pinned`, `Nav::Pinned` (Task 1).
- Produces: `Leapp::set_pinned(&self, id: SessionId, pinned: bool) -> Result<()>` (`Error::NotFound(id)` for an unknown id; pinning twice keeps one entry; saves the workspace under `state`, no keychain call). `Workspace::is_pinned(&self, id) -> bool`.

- [ ] **Step 1: Write failing core tests** (`tests/pins.rs`): `a_pin_survives_a_reopen` (`set_pinned(a,true)`, `Harness::reopen` → `is_pinned(a)`); `pin_twice_keeps_one_entry`; `unpin_removes_it`; `a_deleted_session_loses_its_pin` (pin a chained session, delete its parent → `pinned` has neither id, also in the file); `a_load_drops_pins_of_missing_sessions` (write a file with a pin id that has no session → loaded `pinned` is empty); `pin_of_an_unknown_session_fails`.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test pins`. Expected: FAIL.
- [ ] **Step 3: Implement** `set_pinned`, the delete cleanup (in the same `next` workspace that removes the sessions) and the load cleanup.
- [ ] **Step 4: Run** it. Expected: PASS.
- [ ] **Step 5: Write failing app tests** (`tests/pins.rs`): `pin_from_the_row_menu_shows_the_pin_and_the_pinned_view` (`tap_menu_item(id, "Pin")` → `has("pin-<id>")`; tap `nav-pinned` → only that row; `nav-pinned` is highlighted per `Ui::filter().nav()`); `unpin_from_the_row_menu` (menu shows "Unpin" for a pinned row; after it, `pin-<id>` gone, Pinned view empty and shows `filter-empty`); `pins_survive_a_restart` (pin, `reopen` → `has("pin-<id>")`, filter is All).
- [ ] **Step 6: Run** `cargo test -p leapp-app --test pins`. Expected: FAIL.
- [ ] **Step 7: Implement** the row menu item "Pin"/"Unpin" (after "Change named profile…"), the pin icon `pin-<id>` beside the name, and the sidebar item `nav-pinned` "Pinned" below `nav-all-sessions`. The core call runs off the render thread with the existing `run` pattern; an error goes to the toast.
- [ ] **Step 8: Run** the gate. Expected: all PASS.

### Task 3: Filter menu

**Files:**
- Create: `crates/leapp-app/src/views/filter_menu.rs`
- Modify: `crates/leapp-app/src/views/main_window.rs` (toolbar button), `crates/leapp-app/src/lib.rs` (`filter_menu_open: bool`), `crates/leapp-app/src/views/mod.rs`
- Test: `crates/leapp-app/tests/filter_menu.rs`

**Interfaces:**
- Consumes: `SessionFilter`, `Provider::ALL`, `active_count`, `Ui::set_filter` (Task 1).
- Produces: `filter_menu::options(ws: &Workspace, f: &SessionFilter) -> FilterOptions` with `regions: Vec<String>` = regions used by sessions ∪ `f.regions`, sorted; profiles = all `ws.profiles`; integrations = all `ws.integrations`. Keys: `btn-filter`, `menu-filter`, `chk-pinned-only`, `chk-provider-iam_user`, `chk-provider-iam_role_chained`, `chk-provider-sso_role`, `chk-profile-<uuid>`, `chk-region-<code>`, `chk-integration-<uuid>`. Task 4 adds `btn-save-segment` and Task 5 adds the Columns part to this menu.

- [ ] **Step 1: Write failing app tests** (`tests/filter_menu.rs`): sessions `u1` IAM User `eu-west-1`, `u2` IAM User `us-east-1`, chained `c1` under `u1` in `eu-west-1`.
  - `provider_and_region_combine_with_and_across_groups_or_inside`: open `btn-filter`, tap `chk-provider-iam_user` → `u1,u2`; tap `chk-region-eu-west-1` → `u1`; tap `chk-region-us-east-1` → `u1,u2`; tap `chk-provider-iam_role_chained` → `u1,u2,c1`.
  - `the_button_counts_the_active_groups`: no choice → `text_of("btn-filter") == "Filter"`; provider + two regions → `"Filter · 2"`; plus pinned-only → `"Filter · 3"`; search text does not change it.
  - `an_integration_click_shows_in_the_menu`: tap `nav-integration-<id>` then open the menu → `chk-integration-<id>` checked, every other box unchecked.
  - `a_selected_region_that_no_session_uses_still_shows`: select `chk-region-us-east-1`, change `u2`'s region to `eu-west-1` (core `change_region`) → `has("chk-region-us-east-1")` and checked, rows empty; untick it → rows back.
  - `the_menu_lists_only_regions_in_use`: `!has("chk-region-ap-south-1")`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test filter_menu`. Expected: FAIL.
- [ ] **Step 3: Implement** the popup (anchored under `btn-filter`, goes to `layer`, closes on outside click like the row menu) with sections "Pinned only", "Provider", "Named profile", "Region", "Integration". A box tap toggles the value in `Ui.filter`.
- [ ] **Step 4: Run** the gate. Expected: all PASS.

### Task 4: Segments

**Files:**
- Create: `crates/leapp-core/src/segments.rs`, `crates/leapp-app/src/views/segment_dialog.rs`
- Modify: `crates/leapp-core/src/lib.rs`, `crates/leapp-app/src/views/sidebar.rs`, `crates/leapp-app/src/views/filter_menu.rs`, `crates/leapp-app/src/lib.rs`
- Test: `crates/leapp-core/tests/segments.rs`, `crates/leapp-app/tests/segments.rs`

**Interfaces:**
- Consumes: `Segment`, `Nav::Segment`, `SessionFilter` (Task 1); the filter menu (Task 3).
- Produces: `Leapp::save_segment(&self, name: &str, filter: SessionFilter) -> Result<SaveSegment>` where `pub enum SaveSegment { Added, Replaced }`; name trimmed; empty → `Error::InvalidInput { field: Field::SegmentName, message: "A segment needs a name." }` (add `Field::SegmentName`); case-insensitive match replaces the filter in place and keeps the stored name. `Leapp::delete_segment(&self, index: usize) -> Result<()>` (`Error::SegmentNotFound(usize)` if out of range; add the variant). `Leapp::segment_exists(&self, name: &str) -> bool` (trim + case-insensitive). Keys: `nav-segments` (header "Segments"), `nav-segment-<index>`, `btn-segment-menu-<index>` with item "Delete", `btn-save-segment`, `dlg-save-segment`, `fld-segment-name`, `btn-save-segment-ok`, `err-segment-name`, `dlg-replace-segment`, `btn-replace-segment`, `btn-replace-segment-cancel`.

- [ ] **Step 1: Write failing core tests** (`tests/segments.rs`): `a_saved_segment_survives_a_reopen` (filter with search `"prod"` and a profile id → reopen → same filter); `an_empty_name_is_refused` (`"  "`); `an_empty_filter_can_be_saved`; `the_same_name_in_other_case_replaces_in_place` (save `A`,`B`, then `" a "` with a new filter → `Replaced`, order `A`,`B`, name `"A"`, new filter); `delete_removes_only_that_segment`; `delete_out_of_range_fails`.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test segments`. Expected: FAIL.
- [ ] **Step 3: Implement** them (one workspace save under `state`, no keychain call).
- [ ] **Step 4: Run** it. Expected: PASS.
- [ ] **Step 5: Write failing app tests** (`tests/segments.rs`): `save_a_segment_and_apply_it_after_a_restart` (set provider IAM User via the menu, `btn-save-segment`, type `"IAM Users"`, `btn-save-segment-ok` → `nav-segment-0` text `"IAM Users"` and highlighted; `reopen` → filter All; tap `nav-segment-0` → only IAM User rows and the menu shows the box checked); `an_empty_name_shows_the_error` (`err-segment-name` = "A segment needs a name.", dialog stays open); `an_existing_name_asks_to_replace` (`dlg-replace-segment` shows `Replace the segment "IAM Users"?`; Cancel keeps the old filter; Replace saves the new one); `delete_a_segment_from_its_menu`; `a_segment_of_a_deleted_profile_still_applies_and_shows_no_rows` (save a segment with `chk-profile-<p>`, delete the session and the profile in core, tap the segment → `filter-empty`).
- [ ] **Step 6: Run** `cargo test -p leapp-app --test segments`. Expected: FAIL.
- [ ] **Step 7: Implement** the "Save segment…" item at the bottom of the filter menu, the name dialog, the replace confirm, the "Segments" sidebar section between "Pinned" and "Integrations", and the segment `⋯` menu. A tap on a segment calls `set_filter(segment.filter.clone())`.
- [ ] **Step 8: Run** the gate. Expected: all PASS.

### Task 5: Column selector

**Files:**
- Modify: `crates/leapp-core/src/model.rs` (`Settings.visible_columns`, `Column`), `crates/leapp-app/src/views/main_window.rs`, `crates/leapp-app/src/views/filter_menu.rs`, `crates/leapp-app/src/lib.rs` (`MIN_WINDOW_WIDTH` use)
- Test: `crates/leapp-core/tests/workspace_compat.rs`, `crates/leapp-app/tests/columns.rs`

**Interfaces:**
- Produces: `#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)] #[serde(rename_all = "snake_case")] pub enum Column { Session, Role, Provider, NamedProfile, Region }`; `Settings.visible_columns: Vec<Column>` with the default of Global Constraints. `update_settings` refuses a list without `Column::Session` (`Error::InvalidInput { field: Field::VisibleColumns, .. }`; add `Field::VisibleColumns`). Keys: `chk-column-role`, `chk-column-provider`, `chk-column-named_profile`, `chk-column-region` (no box for Session).

- [ ] **Step 1: Write failing tests**: core `a_workspace_from_f5_shows_all_columns` (settings with no `visible_columns` → the default 5) and `settings_without_the_session_column_are_refused`; app `hide_the_role_column` (open `btn-filter`, tap `chk-column-role` → `!has("hdr-role")`, no `cell-role-*` keys, `leapp.workspace().settings.visible_columns` has no `Role`; `reopen` → still hidden; tap again → back); `hiding_a_column_keeps_the_other_cells_in_line` (with Region hidden, `rect("hdr-provider")[0] == rect("cell-provider-<id>")[0]`).
- [ ] **Step 2: Run** `cargo test -p leapp-core --test workspace_compat` and `cargo test -p leapp-app --test columns`. Expected: FAIL.
- [ ] **Step 3: Implement**: header and row build only visible columns, in the fixed order; the Session column grows into the freed width. The toggle calls `update_settings` off the render thread and refreshes the workspace copy; an error goes to the toast.
- [ ] **Step 4: Run** the gate. Expected: all PASS.

### Task 6: Keyboard

**Files:**
- Modify: `crates/leapp-app/src/lib.rs` (`selected: Option<SessionId>`, `pub fn selected(&self) -> Option<SessionId>`), `crates/leapp-app/src/views/main_window.rs`
- Modify: `crates/leapp-app/tests/common/mod.rs` (add `press_with(&mut self, key: Key, mods: Mods)`)
- Test: `crates/leapp-app/tests/keyboard.rs`

**Interfaces:**
- Consumes: `Ui::shown_ids` (Task 1), `Ui::toggle(id)` (exists).
- Produces: row key `row-<id>` gets the selected state (`focus_selected(true)` or the `layer_02` fill; tests use `Ui::selected()`).

- [ ] **Step 1: Write failing tests** (`tests/keyboard.rs`, sessions `a`,`b`,`c` by name):
  - `a_click_selects_a_row`: `tap("row-<b>")` → `selected() == Some(b)`; no start (`fake.count("GetSessionToken") == 0`).
  - `arrows_move_the_selection_and_stop_at_the_ends`: no selection, Down → `a`; Down, Down, Down → `c`; Up → `b`; with no selection, Up → `c`.
  - `enter_starts_and_stops_the_selected_session`: select `a`, Enter → settle Active; Enter → settle Inactive.
  - `a_hidden_selection_clears`: select `b`, search `"a"` → `selected() == None`; Enter starts nothing.
  - `a_deleted_selection_clears`: select `b`, delete it in core and refresh the UI → `selected() == None`.
  - `keys_in_the_search_box_do_not_reach_the_table`: select `a`, tap `fld-search`, Enter and Down → no start, selection still `a`.
  - `cmd_f_focuses_the_search_box`: tap a row, `press_with(Key::Text("f"), Mods { cmd: true, .. })`, `type_text("b")` → only row `b` (use the `Mods` field name of Rune; it may be `logo` or `meta`).
  - `the_selection_follows_the_session_when_the_sort_changes`: select `c`, start `c` in core (moves to the top) → `selected() == Some(c)`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test keyboard`. Expected: FAIL.
- [ ] **Step 3: Implement**: the table is focusable with `on_key` (Up, Down, Enter); a single press on a row selects it and focuses the table; Cmd+F is a window-level key that calls `Tx::focus("fld-search", true)`; the selection clears in the view sync when its id is not in `shown_ids()`.
- [ ] **Step 4: Run** the gate. Expected: all PASS.

### Task 7: Docs, scenes and carry-forward

**Files:**
- Modify: `leapp-rs/CLAUDE.md` (keys of Tasks 1–6, gotchas learned), `crates/leapp-app/src/lib.rs` (`SCENES`: `search`, `filter-menu`, `segments`), `docs/superpowers/plans/2026-11-24-leapp-rs-f0-carry-forward.md` (F6 section with the items parked in the reviews), `docs/superpowers/specs/2026-11-23-leapp-rs-design.md` (F6 status line)

- [ ] **Step 1:** Add the scenes; run `cargo run -p leapp-app -- --snap target/shots/f6-search.png --scene search` (and `filter-menu`, `segments`). Expected: PNGs written, no error.
- [ ] **Step 2:** Update `CLAUDE.md` (key list and the `--scene` list in Commands) and the carry-forward list.
- [ ] **Step 3: Run** the gate. Expected: all PASS.
