# Leapp RS

Rust and Rune rewrite of the Leapp AWS credentials app. The old TypeScript app is in the parent folder.

## Commands

Run all commands in `leapp-rs/`.

- Test: `cargo test --workspace`
- Lint: `cargo clippy --workspace --all-targets -- -D warnings`
- Format check: `cargo fmt --check`
- Run the app: `cargo run -p leapp-app`. It uses the real home folder, the real keychain
  (service `leapp-rs`) and real AWS. Close the window to hide it (the app stays in the menu bar).
  Press Cmd+Q or choose Quit in the menu bar menu to quit and clean up. Notifications and start at
  login do not work here (no bundle): use the dev bundle.
- Dev bundle (owner only: it writes to the real keychain): `scripts/dev-bundle.sh`, then
  `open "target/Leapp RS.dev.app"`. See the gotcha "Dev bundle".
- Headless snapshots (no window, no real home, no keychain):
  `cargo run -p leapp-app -- --snap target/shots/main-empty.png`, add `--scene one-session`,
  `--scene create-dialog`, `create-dialog-region`, `create-dialog-profile`, `settings-profiles`,
  `chained-dialog`, `choose-type`, `integration-dialog`, `device-code`, `sso-sessions`,
  `set-region-all`, `search`, `filter-menu`, `settings-about` or `segments` for other states (`--list-scenes` lists them). Scenes are in `SCENES` in
  `crates/leapp-app/src/lib.rs`. A scene needs no AWS: `sso-sessions` and `set-region-all` put
  the online state and the 4 SSO rows only in the workspace copy of the UI (core has no call that
  adds SSO sessions without a sync).

## Rules

- Tests never touch the real home folder, the real keychain, or real AWS.
  Use a `tempfile::TempDir` as home, `MemoryStore`, and `fake-aws`.
- Keep secrets in the `SecretStore` only. Never put them in `workspace.json` or logs.
- Secrets are secret access keys, session tokens, MFA codes and the user's backed-up section. They
  never go in `workspace.json`, logs, `Debug` output, error text or the element tree. The access key
  ID is an identifier (owner ruling): it may show in the UI and the element tree, but it is kept
  only in the `SecretStore` and never goes in `workspace.json`, logs, `Debug` output or error text.
- The SSO access token, the OIDC client secret and the device code are secrets too. The access
  token is kept only in the `SecretStore` under the key `sso-token-<integration id>`. The client
  ID and secret are never stored (each login registers again). The user code (`ABCD-EFGH`) and
  the verification URL are not secrets: the device-code dialog shows them.
- `leapp-core` must not depend on Rune.

## Rune

- Rune and rune-kit are git dependencies at rev `3d4e2dfcecb71890f7f4d6167e82fe6db9dbb695`.
- The root `Cargo.toml` patches `winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`,
  `accesskit_windows` and `accesskit_macos` from the same git URL and rev.
- Update the Rune rev and all patches together. Cargo does not inherit patches from a dependency.
- UI tests use the headless harness in `crates/leapp-app/tests/common/mod.rs` (`AppHarness`).
  Element keys such as `row-<id>` and `status-<id>` are the test contract; keep them stable.
- `AppSpec::init` is a plain `fn`. It builds `Ui` from `leapp_app::install(..)`, which must run
  before `rune::run`.
- The headless runtime does not call `setup`, so the harness has no waker. `poll` runs every frame.
- rune-kit `Dialog::new(k, ..)` keys its panel `<k>-dialog`; `Select::new(k, ..)` keys its trigger `<k>-trigger`.
  The brief's keys (`dlg-iam-user`, `sel-region`) are wrapper elements around them.
- The region field is a rune-kit `Combobox` keyed `sel-region`: its trigger is
  `sel-region-value-trigger`, its options are `sel-region-option-<region>`, and typed text goes to
  its search field once it is open. Tests find a region by typing it, not by its list position.
- `sel-session-region` (integration dialog) is a region `Combobox` with the extra first option
  `none` (`sel-session-region-option-none`, `fields::optional_region_field`). The list opens on
  the current option, so tests find `none` by typing `none` too.
- Every question (overwrite and MFA) ignores answers for `CONFIRM_ARM_SECONDS` (0.5 s of harness
  time) after it comes to the front, and its buttons are disabled until then. UI tests call
  `h.wait_for_arming()` before they tap `btn-overwrite-*` or `btn-mfa-*`.
- A rune-kit `Dialog` focuses its first Tab stop (the close button), and `TextInput` has no
  `autofocus`. To focus a field when a dialog opens, set `TextEdit::focused = true` in the model
  (the field needs `on_edit`).
- `ElementInfo` has no disabled flag. Read it from `rt.accessibility_json()`: the node keyed `k`
  has `"disabled"` in its `states` (`AppHarness::is_disabled`).
- A tap on a disabled button takes focus from a text field: tap the field again before you type.
- `Runtime::wake_deadline()` gives only the earliest wake of all sources (Rune has its own wakes), so
  a test cannot read one `wake_after` of `poll` from it.
- A `Select` list scrolls and its options can lie outside the window; tests pick the first options.
- `ScrollSpec` has no `Default`: write `ScrollSpec { stick_bottom: false }`.
- F1 keys: `row-menu-<id>` (the `⋯` button of a row), `menu-<id>` (the `Menu` key of its menu: the
  frame element is `menu-<id>-menu`, the items are `menu-<id>-item<i>`), `dlg-mfa`,
  `fld-mfa-code`, `btn-mfa-submit`, `btn-mfa-cancel`, `dlg-delete`, `btn-delete-yes`,
  `btn-delete-no`, `btn-secret-eye`, `fld-mfa-device`, `err-mfa-device`, `btn-empty-add-session`.
- F2 and F3 keys. Forms: `sel-profile` (a `Combobox`: the Named Profile select; the old text field
  `fld-profile` is gone), `sel-region`, `err-profile`, `err-region`. The option `__new__`
  (`sel-profile-option-__new__`) creates the typed name. The options of a select have the key
  `<select key>-option-<value>`: the region for `sel-region`, `sel-change-region` and
  `sel-default-region`, the profile name for `sel-profile` and `sel-change-profile`. Settings:
  `dlg-settings`, `tab-general`, `tab-profiles`, `sel-default-region`, `err-default-region`,
  `btn-settings-close`, `fld-new-profile`, `btn-profile-add`, `err-new-profile`,
  `btn-profile-rename-<id>`, `fld-profile-rename-<id>`, `btn-profile-rename-save-<id>`,
  `err-profile-rename-<id>`, `btn-profile-delete-<id>`, `dlg-delete-profile`,
  `btn-delete-profile-yes`, `btn-delete-profile-no`. Row menu items (by label): `Change region…`,
  `Change named profile…` and, for a chained session only, `Copy role ARN`. Change dialogs:
  `dlg-change-region`, `sel-change-region`, `btn-change-region-save`, `btn-change-region-cancel`,
  `err-change-region`, and the same keys with `-profile` (`dlg-change-profile`,
  `sel-change-profile`, ...). `dlg-chg-region` and `dlg-chg-profile` are only the rune-kit `Dialog`
  keys (panels `dlg-chg-region-dialog`, `dlg-chg-profile-dialog`). Type chooser: `dlg-choose-type`,
  `btn-type-iam-user`, `btn-type-iam-role-chained`. Chained form: `dlg-iam-role-chained`,
  `fld-chained-name`, `sel-parent` (a `Combobox`; its options are `sel-parent-option-<session id>`),
  `fld-role-arn`, `fld-role-session-name`, `fld-external-id`, `err-chained-name`, `err-parent`,
  `err-role-arn`, `err-role-session-name`, `err-external-id`, `err-chained-form`,
  `btn-chained-submit`, `btn-chained-cancel`.
- F4 and F5 keys. Sidebar: `sidebar`, `nav-all-sessions`, `nav-integrations` (the
  `Integrations` header), `btn-add-integration` (its ⊕), `nav-integration-<id>` (the alias; a tap
  shows only the SSO sessions of that integration and the chained sessions below them, at each
  depth), `dot-integration-<id>` (its label is `offline` or
  `online, expires in N hours`), `integration-menu-<id>` (the `⋯` button). The integration menu
  is the `Menu` `imenu-<id>` (frame `imenu-<id>-menu`, items `imenu-<id>-item<i>`); its items by
  label, in this order: `Log in and sync` (offline) or `Sync` (online), `Log out`,
  `Set region for all sessions…`, `Edit`, `Delete` (`AppHarness::tap_integration_menu_item`).
  Toolbar and main pane: `btn-sync-all`, `btn-empty-add-integration`, `status-bar`,
  `cell-role-<id>`. Type chooser: `btn-type-aws-sso`. Integration form: `dlg-integration`
  (rune-kit `Dialog` key `dlg-intg`), `fld-alias`, `fld-portal-url`, `sel-portal-region`,
  `txt-session-region-help`, `err-alias`, `err-portal-url`, `err-portal-region`,
  `err-session-region`, `err-integration-form`, `btn-integration-submit`,
  `btn-integration-cancel`. Device-code dialog:
  `dlg-device-code` (rune-kit `Dialog` key `device-code`), `txt-user-code`,
  `btn-device-open-browser`, `btn-device-cancel`. Delete integration: `dlg-delete-integration`
  (rune-kit `Dialog` key `dlg-del-intg`), `btn-delete-integration-yes`,
  `btn-delete-integration-no`. Set region for all: `dlg-set-region-all` (rune-kit `Dialog` key
  `dlg-set-region`), `txt-set-region-all`, `sel-set-region-all` (options
  `sel-set-region-all-option-<region>`), `err-set-region-all`, `btn-set-region-all-save`,
  `btn-set-region-all-cancel`.
- F6 keys. One `SessionFilter` is the search text, pinned-only, providers, profiles, regions and
  integrations. Toolbar: `fld-search` (placeholder `Search sessions…`; Esc clears it, Cmd+F focuses
  it), `btn-filter` (label `Filter` or `Filter · N`). Filter menu `menu-filter` (its content frame is
  `menu-filter-content`): `chk-pinned-only`, `chk-provider-<tag>` (`iam_user`, `iam_role_chained`,
  `sso_role`), `chk-profile-<id>`, `chk-region-<region>`, `chk-integration-<id>`,
  `chk-column-<tag>` (`role`, `provider`, `named_profile`, `region`; `session` always shows),
  `btn-save-segment`. A selected profile or integration that was deleted still shows, checked,
  as `Deleted profile` or `Deleted integration`. Table: `hdr-session`, `hdr-role`, `hdr-provider`,
  `hdr-profile`, `hdr-region`, `pin-<id>` (the pin icon of a pinned row), `row-<id>` (a tap or the
  arrow keys select it), `filter-empty` with `btn-clear-filter` (a filter hides every row). Row
  menu items by label: `Pin` or `Unpin`. Sidebar: `nav-pinned`, `nav-segments` (the header; it
  shows only with 1 or more segments), `nav-segment-<index>` (the highlight follows the first
  segment whose filter equals the current one), `btn-segment-menu-<index>`, `menu-segment-<index>`
  (item `Delete`). Segment dialogs: `dlg-save-segment` (rune-kit `Dialog` key `dlg-save-seg`),
  `fld-segment-name`, `err-segment-name`, `btn-save-segment-ok`, `btn-save-segment-cancel`;
  `dlg-replace-segment` (`Dialog` key `dlg-repl-seg`), `btn-replace-segment`,
  `btn-replace-segment-cancel`. Both ask for a confirm arming like the other questions.
- F8 keys. Tray model ids (`tray::build_menu`; tests read `TrayMenu`, not the real icon):
  `tray-session-<id>` (an item: `●` active, `○` not; it is disabled while the session is Pending),
  `tray-all` (the `All Sessions` submenu), `tray-integration-<id>` (a submenu inside `tray-all`),
  `tray-open`, `tray-settings`, `tray-quit`. Main window: `btn-settings` (opens Settings),
  `toast-error`. Settings: `dlg-settings`, `tab-general`, `tab-profiles`, `tab-about`,
  `sel-theme` (a `Combobox`: trigger `sel-theme-value-trigger`, options
  `sel-theme-option-system|light|dark`), `err-color-theme`, `chk-start-at-login`,
  `err-start-at-login`. About tab: `txt-version`, `txt-logs-path`, `btn-open-logs`. Scene
  `settings-about` shows the About tab.
- Core `change_sessions(ids, change)` (`sessions/change.rs`) is the one path for a change of many
  sessions (region, profile, rename or delete of a profile). It reserves the sessions with
  `Editing` (`sessions/edit.rs`) so that no start or refresh runs on them, stops the `Active` ones,
  saves, then starts them again. A session that another edit or change holds gives
  `ProfilePending`. Edit and delete of a chained session use the same `Editing` reservation.
  A create does not reserve: a create, or the save of an edit, whose parent an `Editing`
  reservation holds gives `ProfilePending` and changes nothing. A delete reserves every session
  below its target, so this also covers a delete of any session above the parent.
- Menu item keys hold an index, not a name. Tests pick an item by its label:
  `AppHarness::tap_menu_item(id, "Delete session")`.
- rune-kit `Menu::new(k)` keys its frame `<k>-menu` and its items `<k>-item<i>`. A chosen item does not close the menu: each `on_select` clears the app's open-menu state. `row-` also matches the `row-menu-<id>` buttons: tests list rows with `AppHarness::row_keys`.
- A revealed secure field (`TextInput::revealed(true)`) stays secure: `has_secure_focus()` is still true and the
  element tree has no text for it. A field's placeholder is only in `rt.accessibility_json()` (`AppHarness::placeholder_of`).

## Gotchas

- Headless runs (`rune::is_headless()`: `--snap`, `--tree`, `--script`, `--list-scenes`, `--frames`, ...)
  use a `tempfile::TempDir` home and a `MemoryStore`, so they never touch `~/.aws` or the keychain.
  `main.rs` keeps the `TempDir` alive for the whole run.
- The app is a menu bar app (`keep_running`). `leapp_app::on_close` only hides the window and the
  Dock icon (`Platform.window.hide()`). Cmd+Q, the Dock quit and the tray Quit run
  `leapp_app::on_quit` (the tray Quit calls `tx.quit()`, which runs it a second time: the
  `shut_down` flag makes it run one time). `on_quit` hides the window first, aborts the refresh
  loop, drops open questions, runs `Leapp::shutdown` (`block_on` on the UI thread; it cleans each
  profile on its own) and calls `logging::flush()` last: Rune ends the process with `_exit`, so
  no destructor runs and the log guard would never write its last lines.
- `Platform { window, tray, notifier, login_item }` (`platform.rs`) holds the OS seams of `Ui`.
  `Platform::recording()` gives fakes and `Recorders` (`RecordingWindow`, `RecordingTray`,
  `RecordingNotifier`, `RecordingLoginItem`) that tests read. The Mac impls are in
  `platform/mac.rs`: `MacWindow`, `MacTray` (`tray-icon`, made in `setup`; menu clicks reach `Ui`
  as `Msg::Tray`; it skips a menu equal to the last one, so a refresh does not close an open
  menu), `MacNotifier`, `MacLoginItem`. Tests and headless runs never use them.
- Launch. A real run starts with `App::windowless()`. A normal launch opens the window. A login
  launch (`observe_login_launch` reads `NSAppleEventManager currentAppleEvent`: `oapp` event and
  `keyAEPropData == lgit`, as in the hex project) keeps it hidden, with no Dock icon. Start at
  login uses `SMAppService` (`objc2-service-management`) and runs off the UI thread. The system
  holds the value (`workspace.json` does not). `RequiresApproval` shows a note in Settings.
- Notifications (`rune-notify`, `notify.rs`) are silent. They work only inside a `.app` bundle
  (`rune_notify::available()` is false from `cargo run`: the post only logs a warning). One
  refresh tick gives at most one note. A click on a note opens the window.
- Refresh never asks. The refresh loop runs with `Interaction::Never`: an IAM User session with
  MFA, or an SSO session whose login expired, stops with a `StopReason` (`MfaNeeded`,
  `SsoLoginExpired`, `Other`) in `RefreshReport`, and the app posts a note. It opens no dialog and
  no browser. The user starts the session again. An expired login gets one note for each expiry
  (`already_reported`).
- Dev bundle. `scripts/dev-bundle.sh` (run it from `leapp-rs/`; it is idempotent) builds a release
  binary into `target/Leapp RS.dev.app` (id `com.leapp-rs.dev`) and signs it with the
  self-signed certificate `Leapp RS Local Signing`. The first run makes that certificate in the
  login keychain with `/usr/bin/openssl` (not the Homebrew one: its PKCS12 format does not import)
  and trusts it for code signing (macOS asks for the login password). Notifications and start at
  login need this bundle. Never run it from a test.
- Logs. A real run (not headless, not a test) writes `~/.leapp-rs/logs/leapp-rs.log.<YYYY-MM-DD>`
  (one file each day, the last 7 kept). The default filter is `info,aws_smithy_runtime=error`.
  `LEAPP_RS_LOG` replaces it with `EnvFilter` text (for example `debug` or `leapp_core=debug`); a
  bad text falls back to the default. Only `tests/logging.rs` sets the subscriber. Never log a
  secret (key, token, device code, MFA code, credentials section); a test scans the log for them.
- Core has no timer. `main.rs` starts `leapp_app::spawn_refresh_loop` with `REFRESH_TICK` (10 s)
  after `startup`. Each tick runs in its own task, and that task also sends the messages and
  posts the note (a panic in the refresh or in the notifier ends only that tick). `on_quit`
  aborts the loop. Two errors of one session in one tick go in one toast message, joined with `; `.
- The harness `Leapp` uses a `ManualClock` (`h.clock.advance(..)`, in `tests/common`; core's own
  test clock is not exported). `fake-aws` sets token expiry from the real time, so advance 36001 s
  to expire a token. `h.spawn_refresh_loop()` runs the loop with a 10 ms tick.
- If the keychain asks for a password at every build, the debug binary has a new signature each
  time. `cargo run` is unsigned, so this is normal there. Use the dev bundle (signed with
  `Leapp RS Local Signing`) for a run where the keychain must stay quiet.
- Never write the keychain while the core `state` lock is held: a keychain write can wait for a
  macOS prompt, and the UI reads the workspace through that lock. If a check of the state and a
  keychain write must be one step, hold `Leapp::token_lock` (take it before `state`, never while
  `state` is held) and take `state` only for the short checks. `save_parent_token`
  (`sessions/iam_user.rs`) and the key change of `update_iam_user` (`sessions/edit.rs`) do this
  for the key generation check (F1-R4). F4 follows the same rule: `save_sso_token`, and the
  token delete of a logout (`end_sso_login`), hold `token_lock` (`sso/oidc.rs`).
- F4 sync in the app (`views/status_bar.rs`): `btn-sync-all` (toolbar, disabled while no
  integration is online) and the integration menu sync go through `Ui::spawn_syncs`. `Ui::syncing`
  holds the integrations of a sync in flight: a second tap on a sync of one of them is ignored.
  One tap gives one `Msg::SyncDone` with all results. `status-bar` shows the progress, then the
  result for `SYNC_DONE_SECONDS` (5 s of `poll` time). A core task in the app uses
  `crate::task_result` (a panic gives an error), and two or more errors for one toast are joined
  with `; `.
- `Config::new` uses a `RecordingOpener`: it records the URL and opens no browser. Only `main.rs`
  sets `SystemOpener`, and only for a run with a window.
- The device-code question has no answer: core drops its `show_device_code` future when the login
  ends (token, timeout, error, shutdown), and `UiPrompter` then closes the dialog
  (`Msg::DeviceCodeClosed`). A prompter must close its dialog when that future drops.
- The login poll waits through `Config.sleeper`. Core tests use a `RecordingSleeper` (it records
  each wait and moves the `ManualClock`); the app harness uses a `ShortSleeper` (at most 10 ms of
  real time). The sync throttle (`SSO_THROTTLE_WINDOW`, `SSO_RETRY_BACKOFF`) uses real time.
- `aws-sdk-sso` and `aws-sdk-ssooidc` use REST-JSON. `fake-aws` routes these calls by method and
  path (`POST /token`, `GET /assignment/accounts`, ...), and its errors give the code in the
  `x-amzn-ErrorType` header.
- `aws-sdk-sts` needs the `rt-tokio` feature. Without it, the client panics at build time.
- The pinned `aws-sdk-sts` uses the Query protocol (form body, `Action=...`).
  `fake-aws` answers in that protocol.
- An `El::on_key` handler runs only for the focused element and its ancestors. A window-wide
  shortcut such as Cmd+F must be the window-level `on_key` (`spec().on_key`, `leapp_app::on_key`).
  The test harness sets `rt.on_key` by hand (in `new` and in `reopen`). Cmd+F does nothing while
  a dialog is open (`Ui::dialog_open`: add each new dialog state to it).
- A column toggle calls core `Leapp::set_column_visible(column, visible)`, which changes only
  `visible_columns` under the one `state` lock. `store::load` adds `Column::Session` to a
  hand-edited list that lacks it (it does not save). `SessionFilter::nav` compares the filter
  groups as sets, so the segment highlight survives an untick and retick.
- A table `on_key` must check `tx.focused()`. Otherwise it takes keys from focused controls inside
  it (`⋯`, the status dot).
- In Rune, Enter does not press a focused plain button. Space does.
