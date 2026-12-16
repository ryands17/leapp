# Leapp RS F8: menu bar, notifications, settings, finish — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make Leapp RS a menu bar app that the owner leaves running all day: start and switch sessions from the menu bar, never get a surprise login from a refresh, get one notification when sessions stop.

**Architecture:** The app gets a `Platform` value (window control, tray host, notifier, login item), each a trait with a real macOS implementation and a recording fake, so the headless `AppHarness` drives every new behaviour. The tray menu is a pure model built from the workspace; tray clicks come back to `Ui` as a `Msg` through the existing `Bridge`. Core refresh runs without the `Prompter` and reports why a session stopped; the app turns one `RefreshReport` into at most one notification.

**Tech Stack:** Rust 2024, tokio, Rune + rune-kit at rev `3d4e2df`, `rune-notify` (same git rev), a macOS tray crate (builder's pick, for example `tray-icon`), `objc2` / `objc2-app-kit` / `objc2-service-management` for the Dock policy and the login item, `tracing` + `tracing-appender`.

**Spec:** `docs/superpowers/specs/2026-12-06-leapp-rs-f8-menu-bar-design.md` (base: `docs/superpowers/specs/2026-11-23-leapp-rs-design.md`). Project rules: `leapp-rs/CLAUDE.md`.

## Global Constraints

- All commands run in `leapp-rs/`. Gate for every task: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`.
- Tests never touch the real home folder, `~/.aws`, the keychain, real AWS, a real browser, a real notification, the real login items, or a real tray icon. Use `TempDir`, `MemoryStore`, `fake-aws`, and the recording fakes of `Platform`.
- Never run the app with a window from an agent. Headless runs only (`--snap`, `--tree`).
- Secrets (keys, session tokens, SSO access token, MFA codes, device code, backed-up section) never go in a log line, a notification, the tray menu, `Debug` output, error text or the element tree.
- Never write the keychain while the core `state` lock is held. Never hold a std guard across `.await`.
- `leapp-core` must not depend on Rune, `objc2` or any tray or notification crate.
- Rune rev stays `3d4e2dfcecb71890f7f4d6167e82fe6db9dbb695`. Do not patch the Rune fork. A new Rune crate (`rune-notify`) uses the same git URL and rev.
- Not built: F7 (web console, SSM and their settings), the proxy (no Proxy tab, no `proxy-password`).
- Notifications are silent. At most one notification per refresh tick in total.
- Element keys follow the existing style; new keys go in `leapp-rs/CLAUDE.md` in the last task.
- Process: all subagents on Sonnet; implementers and fixers never commit; one signed commit per task or fix through the commit agent.

## Review Focus

1. A tray click on a session that was deleted, or became `Pending`, after the menu was built → nothing happens, no panic, the menu is rebuilt (Task 2 test `tray_click_on_a_gone_or_pending_session_does_nothing`).
2. A start from the tray needs an MFA code or an SSO login while the window is hidden → the window shows with the dialog; Cancel leaves the session `Inactive` and the window open (Task 2 test `tray_start_that_needs_mfa_shows_the_window`).
3. A refresh tick where one SSO session needs a login and one IAM User session refreshes normally → the IAM User session is refreshed in the same tick, no device-code request reaches `fake-aws` (Task 3 test `refresh_never_logs_in_and_other_sessions_still_refresh`).
4. Seven sessions stop in one tick with long names → one notification; the body lists 5 names and "and 2 more" (Task 4 test `seven_stopped_sessions_give_one_notification_with_five_names`).
5. Quit while one managed profile can not be cleaned (its backup is missing) → the other profiles are cleaned and the error is logged (Task 6 test `shutdown_cleans_other_profiles_when_one_fails`).

---

### Task 1: Tracer bullet — tray icon with Open, Settings…, Quit; close hides; dev bundle

**Files:**
- Create: `leapp-rs/crates/leapp-app/src/platform.rs` (traits, `Platform`, recording fakes)
- Create: `leapp-rs/crates/leapp-app/src/platform/mac.rs` (real `WindowControl`, real `TrayHost`; `#[cfg(target_os = "macos")]`)
- Create: `leapp-rs/crates/leapp-app/src/tray.rs` (menu model: `TrayMenu`, `TrayItem`, `TrayAction`, `build_menu`)
- Create: `leapp-rs/scripts/dev-bundle.sh`
- Modify: `leapp-rs/crates/leapp-app/src/lib.rs` (`Ui::new` takes `Platform`; `on_close` hides; new `on_quit`; `Msg::Tray` handling in `poll`)
- Modify: `leapp-rs/crates/leapp-app/src/bridge.rs` (`Msg::Tray(TrayAction)`)
- Modify: `leapp-rs/crates/leapp-app/src/main.rs` (`.keep_running()`, `.on_quit(..)`, real `Platform`)
- Modify: `leapp-rs/crates/leapp-app/tests/common/mod.rs` (harness holds the recording `Platform`; `tap_tray(TrayAction)`)
- Modify: `leapp-rs/Cargo.toml`, `leapp-rs/crates/leapp-app/Cargo.toml`
- Test: `leapp-rs/crates/leapp-app/tests/tray.rs`

**Interfaces:**
- Produces (in `leapp_app::platform`):
  - `pub trait WindowControl: Send + Sync { fn show(&self); fn hide(&self); fn is_visible(&self) -> bool; }` — `show` also makes the Dock icon visible (regular activation policy) and focuses the window; `hide` hides the window and the Dock icon (accessory policy).
  - `pub trait TrayHost: Send + Sync { fn set_menu(&self, menu: &TrayMenu); }`
  - `pub struct Platform { pub window: Arc<dyn WindowControl>, pub tray: Arc<dyn TrayHost> }` (later tasks add `notifier` and `login_item`).
  - `Platform::recording() -> (Platform, Recorders)` where `Recorders { pub window: Arc<RecordingWindow>, pub tray: Arc<RecordingTray> }`; `RecordingWindow::visible() -> bool`, `RecordingTray::last_menu() -> Option<TrayMenu>`. Headless runs and tests use it.
- Produces (in `leapp_app::tray`):
  - `pub enum TrayAction { Open, Settings, Quit, Session(SessionId) }` (`Clone, Debug, PartialEq`)
  - `pub struct TrayMenu { pub items: Vec<TrayItem>, pub active: bool }` (`active` = filled icon)
  - `pub enum TrayItem { Action { id: String, label: String, action: TrayAction, enabled: bool }, Separator, Submenu { id: String, label: String, items: Vec<TrayItem> } }`
  - `pub fn build_menu(ws: &Workspace) -> TrayMenu` — Task 1: only `tray-open` "Open Leapp RS", `tray-settings` "Settings…", `tray-quit` "Quit Leapp RS".
- `Ui::new(leapp, rt, bridge, platform: Platform) -> Ui`. `Ui` calls `platform.tray.set_menu(&build_menu(&ws))` at start and each time it reads the workspace again.
- Tray events reach `Ui` as `Msg::Tray(TrayAction)` through `Bridge::send` (the bridge wakes the UI even when the window is hidden).

- [ ] **Step 1: Write the failing tests** in `tests/tray.rs`:
  - `close_hides_the_window_and_keeps_sessions` — start an IAM User session (fake-aws), call `leapp_app::on_close`; assert `recorders.window.visible() == false`, the session is still `Active`, its section is still in the harness `~/.aws/credentials`.
  - `tray_open_shows_the_window` — after close, `h.tap_tray(TrayAction::Open)`; assert `visible() == true`.
  - `tray_settings_shows_the_window_with_settings` — after close, `tap_tray(TrayAction::Settings)`; assert visible and `dlg-settings` is in the tree.
  - `refresh_runs_while_hidden` — start a session, close (hide), `h.spawn_refresh_loop()`, advance the clock past `SESSION_DURATION` → the session's `start_time` moved (it refreshed).
  - `tray_quit_cleans_up` — start a session, `tap_tray(TrayAction::Quit)`; assert the managed section is gone from the credentials file and the session is `Inactive`.
  - `menu_has_open_settings_quit` — `recorders.tray.last_menu()` items are, in order, the ids `tray-open`, `tray-settings`, `tray-quit` (no session items yet).
- [ ] **Step 2: Run** `cargo test -p leapp-app --test tray` — Expected: FAIL (no `platform` module).
- [ ] **Step 3: Implement.** `on_close(s, tx)` now only hides (`s.platform.window.hide()`); `on_quit(s, tx)` holds today's cleanup (abort refresh loop, drain questions, `shutdown`). `Msg::Tray(Quit)` runs the same path as `on_quit` and then `tx.quit()`. `main.rs`: `rune::App::new(spec()).keep_running().on_close(on_close).on_quit(on_quit)`; real `Platform` from `platform::mac` (the real `WindowControl` uses the `AppHandle` from `App::handle()` for `show`/`hide` and `NSApplication::setActivationPolicy` for the Dock icon; the real `TrayHost` creates the status item on the main thread in `setup` and sends menu clicks as `Msg::Tray` on the bridge). Fallback if the tray crate can not run with Rune's event loop: raw `objc2` `NSStatusItem` + `NSMenu`. If both fail, stop and report BLOCKED (do not drop the tray). Icon: a monochrome template PNG embedded with `include_bytes!` (filled and outline variants, 18×18 @2x), in `crates/leapp-app/assets/`.
- [ ] **Step 4: Write `scripts/dev-bundle.sh`**: `cargo build --release -p leapp-app`; create `target/Leapp RS.dev.app/Contents/{MacOS,Resources}`, copy the binary, write `Info.plist` (`CFBundleIdentifier` `com.leapp-rs.dev`, `CFBundleName` `Leapp RS`, `CFBundleExecutable` `leapp-app`, `CFBundleShortVersionString` from `cargo metadata`); if `security find-identity -v -p codesigning` has no `"Leapp RS Local Signing"`, create a self-signed code-signing certificate with that name in the login keychain (`openssl` + `security import`, with `-T /usr/bin/codesign`) and print what it did; `codesign --force --sign "Leapp RS Local Signing" "target/Leapp RS.dev.app"`. The script is idempotent. Do not run it from a test.
- [ ] **Step 5: Run** the gate. Expected: all pass. Also `cargo run -p leapp-app -- --snap target/shots/f8-main.png` works (headless uses `Platform::recording()`).
- [ ] **Step 6: Owner check (controller asks the owner; not the implementer):** `scripts/dev-bundle.sh`, open the app, see the icon, close the window (Dock icon goes), Open, Settings…, Quit. A failure here is reported before Task 2.
- [ ] **Step 7: Commit** (commit agent): `feat: menu bar tracer, window close hides, dev bundle (F8 Task 1)`.

### Task 2: Tray menu with sessions and the All Sessions submenu

**Files:**
- Modify: `leapp-rs/crates/leapp-app/src/tray.rs`
- Modify: `leapp-rs/crates/leapp-app/src/lib.rs` (`Msg::Tray(Session(id))` → start or stop; a question while hidden shows the window)
- Test: `leapp-rs/crates/leapp-app/tests/tray.rs`

**Interfaces:**
- Consumes: Task 1 types.
- `build_menu(ws)` full shape (design 4.1): active sessions (sorted by name, case-insensitive) → `Separator` → pinned inactive sessions (sorted) → `Separator` → `Submenu { id: "tray-all", label: "All Sessions" }` → `Separator` → open, settings, quit. Empty groups and their separator are left out. Session item: id `tray-session-<uuid>`, label `"● <name> (<profile>)"` when active, `"○ <name> (<profile>)"` otherwise, `enabled: false` when `Pending`. Submenu: one `Submenu { id: "tray-integration-<uuid>", label: <alias> }` per integration (sorted by alias) with its SSO sessions and the chained sessions below them at each depth (same rule as the F4 integration filter: reuse it, do not copy it), then the sessions with no integration. `TrayMenu.active` = any session `Active`.
- Session click: `Active` → stop; `Inactive` → start (the existing start path of the row, so MFA, device code and overwrite questions work as now); `Pending` or unknown id → nothing.
- When a question (`ConfirmOverwrite`, MFA, device code) reaches `Ui` while `!platform.window.is_visible()`, `Ui` calls `platform.window.show()`.

- [ ] **Step 1: Write the failing tests:**
  - `menu_groups_active_pinned_and_all_sessions` — workspace: 2 active (`b-act`, `a-act`), 1 pinned inactive, 1 integration "Work SSO" with 3 SSO sessions (one with a chained session below it), 1 IAM User. Assert top-level ids in order: `tray-session-<a-act>`, `tray-session-<b-act>`, separator, `tray-session-<pinned>`, separator, `tray-all`, separator, `tray-open`, `tray-settings`, `tray-quit`; `tray-all` holds `tray-integration-<id>` (with 3 SSO + 1 chained) then the IAM User; `active == true`.
  - `menu_without_active_or_pinned_has_no_empty_groups` — only inactive unpinned sessions: top level starts with `tray-all`; `active == false`.
  - `tray_click_starts_and_stops_a_session` — click an inactive IAM User → `Active` and the credentials section is written; click again → `Inactive`.
  - `tray_click_switches_on_the_same_profile` — two sessions on profile `default`; one active; click the other → it is `Active`, the first `Inactive`.
  - `tray_start_that_needs_mfa_shows_the_window` — window hidden; click an IAM User with an MFA device → `visible() == true` and `dlg-mfa` shows; `btn-mfa-cancel` → session `Inactive`.
  - `tray_click_on_a_gone_or_pending_session_does_nothing` — build menu, delete the session, send `TrayAction::Session(old_id)` → no panic, no new toast, menu rebuilt without it; a `Pending` session item has `enabled == false`.
  - `menu_updates_after_a_refresh_failure` — a session stops in a refresh tick → the next `last_menu()` shows it with `○`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test tray` — Expected: the new tests FAIL.
- [ ] **Step 3: Implement** `build_menu` and the click handling as above.
- [ ] **Step 4: Run** the gate. Expected: pass.
- [ ] **Step 5: Commit:** `feat: tray menu with sessions and All Sessions (F8 Task 2)`.

### Task 3: Core — a refresh never asks; login expiry in the report

**Files:**
- Modify: `leapp-rs/crates/leapp-core/src/error.rs` (`Error::SsoLoginNeeded(IntegrationId)`, `Error::MfaNeeded`)
- Modify: `leapp-rs/crates/leapp-core/src/sessions/mod.rs`, `sessions/iam_user.rs`, `sessions/chained.rs`, `sessions/sso_role.rs`, `sso/oidc.rs` (an `Interaction` flag down the activate path)
- Modify: `leapp-rs/crates/leapp-core/src/refresh.rs` (`RefreshReport` new fields; expiry check)
- Test: `leapp-rs/crates/leapp-core/tests/refresh.rs` (or the existing refresh test file)

**Interfaces:**
- Produces: `pub(crate) enum Interaction { Ask, Never }`. A start passes `Ask` (today's behaviour, F45-D9 unchanged). `refresh_session` passes `Never`: where a start would call `prompter.ask_mfa_code` it returns `Err(Error::MfaNeeded)`; where `sso_token` would call `login` (no valid token, or the 401 re-login of F45-D9) it returns `Err(Error::SsoLoginNeeded(integration_id))`. The refresh then stops the session as any failed refresh does.
- Produces: `RefreshFailure` gains `pub reason: StopReason` with `pub enum StopReason { SsoLoginExpired { integration_id: IntegrationId, alias: String, already_reported: bool }, MfaNeeded, Other }` (`Clone, Debug, PartialEq`). Display texts for the app: "SSO login expired", "MFA code needed", and for `Other` the error text cut to 80 chars.
- Produces: `RefreshReport` gains `pub logins_expired: Vec<ExpiredLogin>` with `pub struct ExpiredLogin { pub integration_id: IntegrationId, pub alias: String }`. In each `refresh_tick`, an integration whose access token expiration is at or before `clock.now()` and that has at least one `Active` session is listed once per expiration value (core keeps the last reported expiration per integration in memory, not in `workspace.json`). A new login gives a new expiration, so a later expiry is reported again.
- Produces: `StopReason::SsoLoginExpired` has a third field `already_reported: bool`: true when core listed that integration in `logins_expired` for the same token expiration (this tick or earlier). The app uses it to skip a second notification (Task 4).

- [ ] **Step 1: Write the failing tests** (core, `ManualClock`, `fake-aws`, `MemoryStore`):
  - `refresh_with_expired_sso_token_stops_without_login` — SSO session active; advance the clock past token expiry and past `SESSION_DURATION`; `refresh_tick()` → session `Inactive`, its section gone from the credentials file, `fake-aws` request log has no `RegisterClient`/`StartDeviceAuthorization`/`CreateToken`, recording opener has no URL, prompter's `show_device_code` was never called, failure reason `SsoLoginExpired { alias: "Work SSO", .. }`.
  - `refresh_on_401_does_not_log_in_again` — token valid in the workspace but `GetRoleCredentials` answers 401 → same assertions, reason `SsoLoginExpired`.
  - `refresh_that_needs_mfa_stops_with_mfa_needed` — IAM User with MFA whose cached token expired → `ask_mfa_code` never called, reason `MfaNeeded`.
  - `refresh_never_logs_in_and_other_sessions_still_refresh` — one SSO session that needs a login + one IAM User without MFA, both due → IAM User in `refreshed`, SSO in `failures`.
  - `start_still_logs_in_when_the_token_expired` — a start (not a refresh) after token expiry still runs the device-code login (F45-D9 for starts).
  - `login_expiry_is_reported_once` — integration with an active session; advance past token expiry; tick → `logins_expired` has it; next tick → empty; integration with no active session → never listed.
  - `stop_after_reported_expiry_is_marked` — after the tick above, the session becomes due and stops → its reason is `SsoLoginExpired { already_reported: true, .. }`; with no earlier report → `already_reported: false`.
- [ ] **Step 2: Run** `cargo test -p leapp-core` — Expected: new tests FAIL.
- [ ] **Step 3: Implement** as in Interfaces. Do not add the `Prompter` to the `Never` path at all (no call, not a call that is then dropped).
- [ ] **Step 4: Run** the gate. Expected: pass; existing F1–F6 tests unchanged.
- [ ] **Step 5: Commit:** `feat: refresh never asks; report stop reasons and login expiry (F8 Task 3)`.

### Task 4: Notifications

**Files:**
- Modify: `leapp-rs/crates/leapp-app/src/platform.rs` (`Notifier`, `RecordingNotifier`, `Platform.notifier`)
- Modify: `leapp-rs/crates/leapp-app/src/platform/mac.rs` (real notifier with `rune-notify`)
- Create: `leapp-rs/crates/leapp-app/src/notify.rs` (`notification_for(report, sent) -> Option<Note>`)
- Modify: `leapp-rs/crates/leapp-app/src/refresh.rs` (send the note)
- Test: `leapp-rs/crates/leapp-app/tests/notifications.rs`

**Interfaces:**
- Consumes: Task 3 `RefreshReport`, `StopReason`, `ExpiredLogin`.
- Produces: `pub struct Note { pub title: String, pub body: String }`; `pub trait Notifier: Send + Sync { fn post(&self, note: &Note); }`; `RecordingNotifier::notes() -> Vec<Note>`.
- `notification_for(report: &RefreshReport) -> Option<Note>` — pure function, no state (core's `already_reported` carries the dedupe).
- Texts (exact):
  - One stopped session: title `"<name> stopped"`, body `"<reason>. Start it again to log in."` for `SsoLoginExpired`/`MfaNeeded`; `"<reason>."` for `Other`.
  - N ≥ 2 stopped: title `"<N> sessions stopped"`, body the names joined with `", "`, at most 5, then `" and <M> more"`.
  - Login expired only: title `"<alias>: SSO login expired"`, body `"Sessions of <alias> stop at their next refresh."`.
  - Both kinds in one tick: one note; title of the stopped-sessions kind, body adds a last line `"SSO login expired: <alias>[, <alias>]"`.
  - A stopped session with `SsoLoginExpired { already_reported: true, .. }` is left out of the note; a note with nothing left is not sent.
- A click on a notification sends `Msg::Tray(TrayAction::Open)`.
- The toast in the window stays as today.

- [ ] **Step 1: Write the failing tests** (harness, `spawn_refresh_loop` 10 ms tick, `ManualClock`):
  - `one_stopped_session_gives_one_notification` — exact title and body for an SSO session: `"prod-admin stopped"`, `"SSO login expired. Start it again to log in."`.
  - `seven_stopped_sessions_give_one_notification_with_five_names` — exact body ends `" and 2 more"`.
  - `login_expired_then_stop_gives_no_second_notification` — tick 1: token expired, session not due → one "SSO login expired" note; tick 2: session due and stops with `SsoLoginExpired` → no new note.
  - `a_tick_with_nothing_gives_no_notification`.
  - `notification_has_no_secret` — for all notes recorded across the tests above, the text contains none of the fake keys, session token or access token values of `fake-aws`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test notifications` — Expected: FAIL.
- [ ] **Step 3: Implement.** Real notifier: `rune_notify` post with id `leapp-rs-<counter>`; if `rune_notify::available()` is false, log at `warn` and do nothing.
- [ ] **Step 4: Run** the gate. Expected: pass.
- [ ] **Step 5: Owner check (controller asks):** rebuild the dev bundle, start a session, wait for a stop (or force one by logging out the integration in the window) → a notification shows. If it does not show, the controller records it and adds the fallback (menu bar icon warning badge until the menu opens) as a fix round of this task.
- [ ] **Step 6: Commit:** `feat: refresh notifications (F8 Task 4)`.

### Task 5: Settings — theme, start at login, About

**Files:**
- Modify: `leapp-rs/crates/leapp-core/src/model.rs` (`ColorTheme`, `Settings.color_theme`)
- Modify: `leapp-rs/crates/leapp-core/src/lib.rs` (`Leapp::set_color_theme(ColorTheme) -> Result<()>`, same shape as `set_column_visible`)
- Modify: `leapp-rs/crates/leapp-app/src/platform.rs` (`LoginItem`, `RecordingLoginItem`, `Platform.login_item`), `platform/mac.rs` (`SMAppService.mainApp`)
- Modify: `leapp-rs/crates/leapp-app/src/views/settings_dialog.rs` (theme select, login switch, `tab-about`)
- Modify: `leapp-rs/crates/leapp-app/src/lib.rs` (`view` passes the theme to `Kit::neutral(dark)`; start hidden at login)
- Test: `leapp-rs/crates/leapp-app/tests/settings.rs`, `leapp-rs/crates/leapp-core/tests/workspace_compat.rs`

**Interfaces:**
- `#[serde(rename_all = "snake_case")] pub enum ColorTheme { System, Light, Dark }`, default `System`; `Settings.color_theme` with `#[serde(default)]`.
- `pub trait LoginItem: Send + Sync { fn enabled(&self) -> bool; fn set_enabled(&self, on: bool) -> Result<(), String>; }` — read from the system each time the dialog shows; not stored in `workspace.json`.
- Started at login: the login item launches the app with argument `--login-item` (or the builder's working equivalent, named in the report); with it, the app starts with the window hidden.
- Keys: `sel-theme` (options `sel-theme-option-system|light|dark`), `chk-start-at-login`, `err-start-at-login`, `tab-about`, `txt-version`, `btn-open-logs`.
- About: `txt-version` = `env!("CARGO_PKG_VERSION")`; `btn-open-logs` opens `<data_dir>/logs` through the core `Opener` (a `file://` URL); the shown path uses `~` for the home folder.

- [ ] **Step 1: Write the failing tests:**
  - `theme_persists_and_switches_the_kit` — pick `dark` → `workspace.json` has `"color_theme": "dark"`; the element tree shows the dark kit (assert on the root background value or the kit flag the tree exposes); reopen (`h.reopen()`) → still dark.
  - `system_theme_follows_the_system` — `System` + `rt` system dark true/false → the kit follows.
  - `f6_workspace_loads_with_system_theme` (core) — an F6 file without `color_theme` loads as `System`.
  - `start_at_login_is_off_by_default_and_toggles` — `chk-start-at-login` unchecked; tap → `RecordingLoginItem` enabled; tap → disabled; a `set_enabled` error shows in `err-start-at-login` and the box shows the system state.
  - `about_shows_version_and_opens_logs` — `txt-version` text equals `CARGO_PKG_VERSION`; `btn-open-logs` → recording opener got a `file://…/.leapp-rs/logs` URL.
  - `settings_has_no_proxy_or_f7_fields` — no element key contains `proxy`, `terminal`, `console` or `ssm` in the Settings dialog tree.
- [ ] **Step 2: Run** — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the gate and `cargo run -p leapp-app -- --snap target/shots/f8-settings-about.png --scene settings-about` (add the scene). Expected: pass; look at the PNG.
- [ ] **Step 5: Commit:** `feat: theme, start at login, About (F8 Task 5)`.

### Task 6: Logs and a quit that cleans each profile

**Files:**
- Create: `leapp-rs/crates/leapp-app/src/logging.rs` (`init_logging(dir: &Path) -> Result<WorkerGuard, String>`)
- Modify: `leapp-rs/crates/leapp-core/src/sessions/mod.rs` (`clean_all` per profile), core call sites that drop secondary errors (log them with `tracing::warn!`)
- Modify: `leapp-rs/crates/leapp-app/src/main.rs`, `lib.rs` (`on_quit` hides first; `eprintln!` → `tracing`), `refresh.rs`
- Modify: `leapp-rs/Cargo.toml`, crate `Cargo.toml`s (`tracing` in core and app, `tracing-appender` + `tracing-subscriber` in app)
- Test: `leapp-rs/crates/leapp-core/tests/shutdown.rs` (or existing), `leapp-rs/crates/leapp-app/tests/logging.rs`

**Interfaces:**
- Log file `<data_dir>/logs/leapp-rs.log`, daily rotation, keep 7 files, level `info`, `LEAPP_RS_LOG` overrides (an `EnvFilter` string). Core logs with `tracing` macros only (no subscriber in core).
- Logged: app start and quit; session start / stop / refresh result with session id and name; sync summary; every error that reaches a toast; every dropped secondary error (carry-forward R8). Never a secret.
- `clean_all` releases each profile on its own: a failing profile is skipped (logged at `error`), the others are released and saved; it returns the first error after all others are done. The rollback-all behaviour goes.
- `on_quit`: `platform.window.hide()` first, then the cleanup, then quit.

- [ ] **Step 1: Write the failing tests:**
  - `shutdown_cleans_other_profiles_when_one_fails` (core) — 3 active sessions on 3 profiles; delete the backup of profile 2 in the `MemoryStore`; `shutdown()` → profiles 1 and 3 have their original sections back, all sessions `Inactive`, result `Err(BackupMissing("p2"))`.
  - `log_has_lifecycle_lines_and_no_secret` (app) — `init_logging` into a `TempDir`; run start, refresh (advance clock), stop of an IAM User, a chained and an SSO session with `fake-aws`; the log has a line with each session name and `started` / `refreshed` / `stopped`; the log text contains none of the fake secret values (access keys' secrets, session tokens, SSO access token, MFA code `123456`).
  - `quit_hides_the_window_before_cleanup` — `RecordingWindow` records the order of calls; `on_quit` → `hide` is recorded before the credentials file changes (assert via a recorded event sequence the harness exposes).
- [ ] **Step 2: Run** — Expected: FAIL.
- [ ] **Step 3: Implement.** Headless runs and tests do not call `init_logging` (except the logging test, with a temp dir).
- [ ] **Step 4: Run** the gate. Expected: pass.
- [ ] **Step 5: Commit:** `feat: logs, per-profile cleanup at quit (F8 Task 6)`.

### Task 7: Docs

**Files:**
- Modify: `leapp-rs/CLAUDE.md` (F8 keys and tray ids, `Platform` and its fakes, `on_close` hides / `on_quit` cleans (replace the old gotcha), dev bundle command, replace the Apple Development codesign gotcha with the dev bundle and "Leapp RS Local Signing", log file and `LEAPP_RS_LOG`, refresh never asks)
- Modify: `docs/superpowers/specs/2026-11-23-leapp-rs-design.md` (F7 status: "skipped by the owner on 2026-12-06"; F8 status line; Settings 14.8 and the proxy line marked not built; the Apple Development sentence in F9 corrected)
- Modify: `docs/superpowers/plans/2026-11-24-leapp-rs-f0-carry-forward.md` (mark closed: MFA blocks tick, SSO login in tick, `clean_all` all-or-nothing, keychain prompt freezes quit, R8 logging; add new parked items)

- [ ] **Step 1:** Edit the three files. Every key in the F8 tests appears in `CLAUDE.md`.
- [ ] **Step 2:** `grep -n "on_quit is not used\|Apple Development" leapp-rs/CLAUDE.md` → no stale line.
- [ ] **Step 3: Commit:** `docs: F8 keys, gotchas, status and carry-forward (F8 Task 7)`.
