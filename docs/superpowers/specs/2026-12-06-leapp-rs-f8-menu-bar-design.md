# Leapp RS F8: menu bar, notifications, settings, finish

Status: draft for owner review (2026-12-06). Base spec: `docs/superpowers/specs/2026-11-23-leapp-rs-design.md`
(sections 8.2, 10.4, 14.8, 14.9, 16 F8). This document records only the decisions on top of that
spec. Where they differ, this document wins.

## 1. Intent

The owner keeps Leapp RS open all day in the menu bar. They pick the credentials they need from
the menu bar and sometimes switch between sessions. The window is for setup (integrations,
regions, profiles). F8 makes the menu bar the main way to use the app, and makes the app safe to
leave running: a problem while the window is hidden gives a notification, never a surprise
browser window or a blocked refresh.

Success: the owner logs in to their Mac, Leapp RS is in the menu bar (if they enabled start at
login), they start a pinned SSO session from the menu with one click, switch to another one with
one click, and when the SSO login expires later in the day they get one notification and log in
again when they next start a session.

## 2. Goals, non-goals, anti-goals

Goals:
- Menu bar icon and menu (section 4.1), on macOS.
- Window close hides the window and keeps the app (and the refresh loop) running. "Open Leapp RS"
  shows it again. Cmd+Q and "Quit Leapp RS" stop all sessions and quit.
- The Dock icon (and the Cmd+Tab entry) shows only while the window is open.
- Start at login: a switch in Settings → General, off by default. When the app starts at login,
  the window stays hidden; only the menu bar icon shows.
- A refresh never asks the user a question (section 4.1).
- macOS notifications: session stopped by a refresh, SSO login expired.
- Settings window: General (theme, default region, start at login), Profiles (as now), About
  (version, "Open logs folder").
- Color theme: System / Light / Dark. "System" follows macOS when it changes.
- Logs with `tracing` (section 4.2).
- Quit cleanup per profile, and no frozen window during quit (carry-forward F8 items).
- A development bundle `Leapp RS.dev.app` so notifications and start at login work on the
  owner's Mac before F9.

Non-goals:
- F7 (web console, SSM) is skipped by the owner (2026-12-06). Its settings (macOS terminal, web
  console duration, SSM region behaviour) are not built.
- Proxy: not built (owner does not use one; the work VPN is transparent). No Proxy tab, no
  `proxy-password` keychain item. The `proxy` field of the base spec workspace shape is not added.
- Notarization, Developer ID, `.dmg`, release workflow, auto-update: F9.
- Linux and Windows menu bar.

Anti-goals (a failure even if it works):
- A refresh that opens the browser or shows a dialog while the user did not ask for anything.
- One stopped session that blocks the refresh of the other sessions.
- A secret (keys, session token, SSO access token, MFA code) in a log line, a notification, the
  menu bar menu, or `Debug` output.
- A keychain write while the core `state` lock is held (CLAUDE.md lock rule).
- A quit that leaves credentials of one profile in `~/.aws/credentials` because another profile
  failed to clean.
- A test that touches the real `~/.aws`, the real keychain, real AWS, posts a real notification,
  changes the real login items, or opens a real browser.
- A notification storm: more than one notification per refresh tick.

## 3. Constraints

- Rune pinned at rev `3d4e2df`. Its `rune::tray` does not support macOS ("macOS isn't supported
  yet"), so the menu bar uses another crate on the main thread (base spec 16 F8 already says
  this). `rune-notify` posts on macOS only from a `.app` bundle with a bundle identifier. Rune has
  window `hide` / `show`, `keep_running`, and `system_dark`.
- No Apple certificate on the owner's Mac (no Developer ID, no Apple Development). The
  development bundle is signed with a self-signed identity made for it, so its signature is
  stable across builds (keychain access does not prompt again after each rebuild). The base spec
  text "local builds are signed with an Apple Development certificate" is wrong and changes to
  this.
- Existing patterns: `Leapp` core with `state: Mutex<State>` and `token_lock`; `Prompter` for
  questions; the recording `Opener`; the headless `AppHarness`; element keys are the test contract.
- All subagents (implementers, fixers, reviewers, commit agent) run on Sonnet. Implementers and
  fixers never commit. Reviewers also run `rust-review`. One signed commit per task or fix.

## 4. Decisions

### 4.1 Made with the owner

- **Menu bar menu:**

  ```
  ● prod-admin   (default)        active sessions, sorted by name
  ● dev-readonly (dev)
  ─────────
  ○ staging-admin (default)       pinned sessions that are not active, sorted by name
  ─────────
  All Sessions ▸                  submenu, below
  ─────────
  Open Leapp RS
  Settings…                       designer call: opens the window with the Settings dialog
  Quit Leapp RS
  ```

  - Each session line: state dot, session name, named profile in brackets. A click on an inactive
    session starts it; a click on an active session stops it. A `Pending` session shows its line
    disabled.
  - "All Sessions ▸": one submenu per SSO integration (by alias, sorted), each with its sessions
    sorted by name; a chained session whose top parent is an SSO session goes in that
    integration's submenu (same rule as the F4 integration filter). Below the integration
    submenus, the sessions with no integration (IAM User, chained on IAM User), sorted by name.
    One level of grouping only.
  - Switching: a start of a session whose named profile is used by an active session already
    stops that one (core does this). No new mechanism.
  - The menu updates when sessions change (start, stop, refresh failure, sync, edit).
- **A start that needs input opens the window.** If a start from the menu bar needs an MFA code,
  an SSO device-code login, or an overwrite question, the window shows (and the Dock icon) with
  that dialog.
- **A refresh never asks.** When a refresh needs an SSO login (token missing or expired, or a 401)
  or an MFA code, it does not run the login and does not ask. It stops the session (removes its
  credentials, status `Inactive`) and adds it to the tick's notification. The user logs in later
  by starting the session. This replaces F45-D9 for refreshes (F45-D9 still holds for a start)
  and closes the two carry-forward F8 items "one MFA question blocks the whole refresh tick" and
  "SSO login in a refresh tick".
- **Notifications** (silent; a click opens the window):
  - Session stopped by refresh: one notification per refresh tick at most. One session: "<name>
    stopped: <short reason>. Start it again to log in." Several: "<N> sessions stopped" with the
    names in the body (cut after 5 with "and N more"). Reasons: "SSO login expired", "MFA code
    needed", or the short AWS error.
  - SSO login expired: "<alias>: SSO login expired." When the access token of an integration
    that has at least one active session passes its expiry. One per integration per expiry.
- **Start at login:** off by default; a switch in Settings → General. Started at login, the app
  shows no window.
- **Dock icon:** shows only while the window is open.
- **Proxy and F7:** not built (see non-goals).

### 4.2 Made by the designer (the owner can change them)

| Decision | Reason |
|---|---|
| Menu bar icon: monochrome template image; filled when at least one session is active, outline when none is. | State visible without opening the menu. |
| Tracer bullet first: icon plus a menu with only "Open Leapp RS" and "Quit Leapp RS", window close hides, Quit stops all sessions. Then the session lines, then the submenu. | The tray crate and Rune's event loop must work together; that is the largest risk. |
| Development bundle: a script (for example `leapp-rs/scripts/dev-bundle.sh`) builds release, wraps it in `target/Leapp RS.dev.app` with `Info.plist` (bundle id `com.leapp-rs.dev`, `LSUIElement` not set, version from Cargo), signs it with a self-signed identity "Leapp RS Local Signing" (the script creates it once if missing, as the owner's other local identities). `leapp-rs/CLAUDE.md` documents the command. | Notifications and login items need a bundle; a stable signature keeps keychain access. |
| Notification check: the first notification task verifies by hand (owner) that a notification posts from the self-signed dev bundle. If it does not, notifications are kept behind the `Notifier` trait, the app logs instead, and the menu bar icon shows a warning badge until the menu is opened; notifications move to F9. | The only unknown that tests can not settle. |
| Notifier trait in core or app, with a recording notifier in tests (same pattern as `Opener`). | No test posts a real notification. |
| Login item through a trait as well (`LoginItem` with `set_enabled(bool)` / `enabled()`), a recording fake in tests; real one uses `SMAppService.mainApp` (macOS 13+). The setting value is read from the system, not stored in `workspace.json`, so a change in System Settings → Login Items shows correctly. | No test changes real login items; one source of truth. |
| Started at login is detected by a launch argument added by the login item, or, if `SMAppService` gives none, by "no window at start when the setting is on". The builder picks the one that works and says which. | Keep it simple. |
| Theme: `settings.color_theme` = `system` / `light` / `dark` (`#[serde(default)]` = `system`), shape of base spec section 12. Element tree shows the theme (base spec acceptance). | Base spec. |
| Logs: `~/.leapp-rs/logs/leapp-rs.log`, daily rotation, last 7 files kept, level `info` (env `LEAPP_RS_LOG` can change it). Logged: app start/quit, session start/stop/refresh result (session id and name, never credentials), sync summary, errors, dropped secondary errors (carry-forward R8). Tests redirect the folder to a `TempDir`. A test checks that a full start/refresh/stop of each kind leaves no secret in the log (search for the fake key values and token). | Base spec 8.2; secrets rule. |
| Quit: `shutdown` cleans each managed profile on its own and goes on after an error; errors go to the log. The UI does not block on the keychain at quit: the window hides at once and the cleanup runs, then the app exits. | Carry-forward F8 items. |
| About: version from Cargo, "Open logs folder" through the `Opener`. | Small. |
| Close and quit: Rune has separate hooks. Window close → `on_close` hides the window (`keep_running`), no shutdown. Cmd+Q, "Quit Leapp RS", the Dock "Quit" and a system logout → `on_quit`, which runs `shutdown`. | Rune `App::on_close` / `App::on_quit` (app.rs:436, 451) already tell them apart. |
| Settings stays the existing `dlg-settings` dialog in the main window (keys `tab-general`, `tab-profiles`), plus a new `tab-about`. No second OS window. The menu bar gets "Settings…", which shows the window and opens the dialog. | Small; keeps the test keys; Settings is reachable while the window is hidden. |
| Menu bar fallback: if the tray crate can not share Rune's main thread event loop, use raw `objc2` `NSStatusItem` / `NSMenu` code. Do not patch the Rune fork. If both fail, stop and ask the owner (the menu bar is the main use, so it is not dropped silently). | Sets the stop rule of the tracer bullet. |
| Expiry check (notification "SSO login expired") runs in the refresh tick. Active sessions of that integration keep running until their own refresh (their role credentials are still valid). The cap is one notification per tick in total: if both kinds are due in one tick, one notification holds both. A session stopped by a refresh because its integration's login expired, when "SSO login expired" for that integration and that expiry was already sent, gives no second notification. | One place, one batch, no repeats. |
| No-prompt refresh: core refresh runs without the `Prompter`; a needed SSO login or MFA code returns a typed error that maps to the reasons "SSO login expired" / "MFA code needed". Other refresh errors (network, AWS) keep today's behaviour: stop the session and notify. | Core API change is fine; behaviour of other errors does not change. |
| Notification tasks are built behind the `Notifier` trait whatever the result of the owner's check; the check only decides whether the warning-badge fallback is built. | Task order does not wait for the owner. |
| Quit and in-flight starts: keep the current `closing` flag rule of core. Paths in About show `~` for the home folder. | No change. |
| Element keys follow the existing style (`btn-…`, `chk-…`, `sel-…`, `tab-…`); tray menu items have stable ids (for example `tray-open`, `tray-quit`, `tray-session-<id>`) that tests drive through a fake tray. | Keys are the test contract. |

## 5. Approaches considered

| | Approach | Trade-off | Decision |
|---|---|---|---|
| Menu A | Top level active + pinned, "All Sessions" submenu grouped by integration | Short daily menu; all sessions reachable | **Chosen by the owner** |
| Menu B | Top level active + pinned only | Simplest; unpinned sessions need the window | Not chosen |
| Refresh A | A refresh never asks: stop + notification; log in on the next start | No surprise browser; the tick never blocks | **Chosen by the owner** ("later is fine") |
| Refresh B | A refresh opens the login (F45-D9) and shows the window | Sessions stay up; random browser windows, blocked tick | Not chosen |
| Proxy | Build the proxy tab | Not used by the owner | Not built |

## 6. Left to the builder

- The tray crate (for example `tray-icon`) and how it joins Rune's main thread event loop.
- How the app hides and shows the Dock icon (activation policy) and how a tray click reaches the
  `Ui` (Rune `AppHandle`, a channel polled by `poll`).
- Module layout (for example `leapp-app/src/tray.rs`, `leapp-core/src/notify.rs`).
- The exact text of the short AWS error reason, within the length a notification shows.
- The settings window layout, within base spec 14.8 minus Proxy and F7 settings.

## 7. Acceptance

- Window close hides the window; the refresh loop still runs (a due session refreshes with the
  window hidden); "Open Leapp RS" shows it.
- Quit (menu or Cmd+Q) → all managed profiles cleaned (core test on `shutdown()`); one profile
  that fails to clean does not stop the others.
- Menu model: 2 active, 1 pinned inactive, 1 integration with 3 sessions, 1 IAM User → the top
  level, the separators and the submenu are as in 4.1 (test on the menu model, through the fake
  tray). A click on a menu session starts it (with `fake-aws`); a click on an active one stops it.
- Start from the menu that needs MFA → the window shows the MFA dialog.
- Refresh of an SSO session whose token expired → the session is `Inactive`, its credentials are
  gone, no device-code request reached `fake-aws`, no browser URL in the recording opener, one
  notification recorded; the other due sessions in the same tick refreshed.
- Two sessions stop in one tick → one notification.
- SSO token of an integration with an active session expires → one "SSO login expired"
  notification.
- Theme setting persists and switches the kit colors (element tree shows the theme).
- Start at login switch calls the fake login item and shows its state; default off.
- Log file has the start/stop lines and no secret.
- A workspace file of F6 loads (no `color_theme`), theme = System.
- Owner's manual check: the dev bundle runs, the menu bar works, a notification shows.
