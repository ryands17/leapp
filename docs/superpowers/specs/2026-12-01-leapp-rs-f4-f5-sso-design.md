# Leapp RS F4 + F5: AWS SSO integration and SSO region control

Status: approved by the owner and complete (merged to `master` on 2026-12-01). The owner's manual
check with the real work account (section 7) is still open. Base spec: `docs/superpowers/specs/2026-11-23-leapp-rs-design.md`
(sections 6, 11.3, 11.4, 12, 14.2, 14.6, 14.7, 15, 16 F4 and F5). This document records only the
decisions on top of that spec. Where they differ, this document wins.

## 1. Intent

The owner uses AWS SSO (IAM Identity Center) for their work accounts. Today (in Leapp) they must
set the region of each SSO session one by one. The main value of this work is F5: set the region
once for all sessions of one integration. F4 is the base that F5 needs: integrations, login, sync
and SSO Role sessions.

Success: the owner adds their work portal, logs in with the browser, syncs, sets one region for
all sessions, and `aws sts get-caller-identity --profile <p>` works for an SSO session.

## 2. Goals, non-goals, anti-goals

Goals:
- F4 as in base spec 16 F4: 11.3 and 11.4 completely, sidebar "Integrations" (14.2),
  add/edit/delete integration dialog (14.6), device-code dialog (14.7), sync progress in a status
  bar, a sync button in the toolbar that syncs all online integrations, the integration filter
  (a click on an integration in the sidebar shows only its sessions).
- F5 as in base spec 16 F5, with the change in section 4.2 below.
- "AWS Single Sign-On" in the type chooser opens the add-integration dialog. The empty state gets
  the "Add AWS SSO integration" button (carry-forward F4 item).

Non-goals:
- No refresh token, no PKCE login, no in-app browser. Device-code login only (owner decision:
  their work device has 2FA, so they log in again anyway).
- No SAML, no web console, no SSM (F7), no session table search and filters (F6), no tray (F8).
- SSO Role sessions can not be created or edited by hand (base spec 11.3).

Anti-goals (a failure even if it works):
- An SSO access token, client secret or role credential in `workspace.json`, logs, `Debug`
  output, error text or the element tree. They are secrets (same rule as `leapp-rs/CLAUDE.md`).
- A keychain write while the core `state` lock is held (CLAUDE.md gotcha). Token writes use
  `Leapp::token_lock` where a state check and a write must be one step.
- A test that touches the real `~/.aws`, the real keychain, real AWS or opens a real browser.
- "Set region for all" that changes sessions of another integration.

## 3. Constraints

- Existing patterns: `Leapp` with `state: Mutex<State>` and `token_lock`; `change_sessions` with
  the `Editing` reservation; `Prompter` for questions to the UI; `fake-aws` with a request log;
  the Rune headless harness `AppHarness`; element keys are the test contract.
- AWS calls use the official SDK: `aws-sdk-sso` and `aws-sdk-ssooidc` (base spec 8.2), same
  feature flags as `aws-sdk-sts` (`rustls`, `rt-tokio`, `behavior-version-latest`). These use the
  REST-JSON protocol, so `fake-aws` must route them by HTTP method and path, not by `Action=`.
- `Endpoints` gets `sso` and `sso_oidc` (`None` = real AWS).
- Opening the browser goes through a new trait (an `Opener`, base spec 15.2 names it), so tests
  record the URL and never open a real browser. Headless runs use the recording opener.
- Same timings as Leapp: device-code poll interval from the response (default 5 s),
  `SlowDownException` adds 5 s.

## 4. Decisions

### 4.1 Made with the owner

- F4 and F5 are built together, in one plan.
- Login: device code only (option A). No refresh token. When the access token is missing or
  expired, the next action that needs it (start, sync, refresh of an active SSO session) runs
  the login again. One login at a time for each integration; a second request waits for the
  result of the first.
- "Set region for all sessions…" uses the existing `change_sessions` path (option 1): it reserves
  the integration's sessions, stops the active ones, saves the new region, then starts them again.
  For SSO a start again is one `GetRoleCredentials` call. Active sessions show `Pending` for a
  short time, then are active again. This replaces the base spec text "rewritten at once (no
  stop…)". F5 acceptance test 1 changes to: all 3 sessions have `eu-central-1`; the active one is
  active again and its section has `region = eu-central-1`.
- The `session_region` field of the add/edit integration dialog sets only the region of new
  sessions that a later sync adds. A save of the dialog never changes existing sessions (a new
  value, a changed value or a clear). Under the field the dialog shows: "New sessions from a sync
  get this region. To change existing sessions, use Set region for all sessions." Only the menu
  item "Set region for all sessions…" changes existing sessions.
- Sync match key: (`integration_id`, `account_id`, `role_name`). This replaces the
  (`name`, `role_arn`, `email`) key of base spec 11.4 step 5 and the (`email`, `role_arn`) key of
  step 4. A kept session keeps its id, region, named profile, status, pin and chained sessions
  below it; sync updates its `name` (account name) and `email` in place, so a renamed account is
  not a delete and create. A role that is gone on the server deletes its session through the
  normal delete path (stop if active, and its chained sessions are deleted too).
- Delivery order (tracer bullet first):
  1. Tracer: add one integration, log in (device code), sync, start one SSO session. `fake-aws`
     gets the SSO-OIDC and SSO operations.
  2. Rest of F4: logout, edit, delete, re-login and retry on start failure, sync paging and
     throttle, sync of all online integrations, sidebar filter, status bar progress.
  3. F5: integration `session_region`, "Set region for all sessions…", sync uses it.
  4. Owner's manual check with the real work account.
- Process: subagents do all implementation and tests. A Sonnet subagent reviews each task and also
  runs the `rust-review` skill. A separate Sonnet subagent makes the commits (one commit per task
  or fix, signed; never `git push --force`). Implementer and fixer subagents never commit. The
  main agent checks the diff and runs the tests, then gives the commit subagent the exact files
  and message. If signing fails (1Password locked), the commit subagent stops and reports, and
  the owner is asked to unlock it. Signing is never bypassed.

### 4.2 Made by the designer (the owner can change them)

| Decision | Reason |
|---|---|
| Keychain keys: `sso-token-<integration id>` for the access token. The client id and secret of `RegisterClient` are not kept (a login registers again, as Leapp does). | Option A has no refresh token, so the registration has no later use. |
| The device-code dialog is a `Prompter` question: core sends the user code and the verification URL, and waits for Cancel or the login result. The opener opens `verificationUriComplete` once; "Open browser again" opens it again. | Same pattern as the MFA question. Core stays free of Rune. |
| A login that a refresh tick needs runs in that tick, like the MFA question (Leapp does this). The F8 carry-forward item "one question blocks the tick" covers both. | No new mechanism. |
| Sync runs under the `Editing` reservation of the integration's sessions it removes; a start or edit of those sessions during sync gives `ProfilePending`. | Same guard as `change_sessions`. |
| Clearing `session_region` in the edit dialog changes no session (base spec F5). | Owner wants control; clear is not a reset. |
| The integration dot: green when `access_token_expiration` is in the future, else grey. | Base spec 14.2. |
| Status bar: one line at the bottom of the main pane, shows "Syncing <alias>: N of M accounts" during sync and "Sync done: X added, Y removed" for a few seconds after. Errors use the existing toast. | Small; base spec says "status bar" with no more detail. |
| Element keys follow the existing style (`dlg-…`, `fld-…`, `btn-…`, `sel-…`, `err-…`, `nav-…`); the plan lists them and `leapp-rs/CLAUDE.md` gets them at the end. | Keys are the test contract. |

## 5. Approaches considered

| | Approach | Trade-off | Decision |
|---|---|---|---|
| Login A | Device code only (base spec, Leapp) | Least work. Browser login each time the portal session ends. | **Chosen by the owner** |
| Login B | Device code plus refresh token | Fewer browser logins; keeps client registration in the keychain. | Not chosen (2FA means a login anyway) |
| Login C | PKCE plus refresh token (AWS CLI default) | No code to compare; needs a local redirect listener and a fake authorize page. | Not chosen |
| Region 1 | Reuse `change_sessions` (stop, save, start again) | Short `Pending` on active sessions; one `GetRoleCredentials` each. Reuses guards and tests. | **Chosen by the owner** |
| Region 2 | Rewrite the `region` line in place, no stop | Matches base spec text; second path with its own locks, rollback and tests. | Not chosen |
| Field a | Integration `session_region` field affects only new synced sessions | A dialog save never changes existing sessions. | **Chosen by the owner** |
| Field b | Saving a new field value also sets all sessions | The dialog duplicates the menu item; a save can fail with `ProfilePending`. | Not chosen |
| Match a | Sync match by (`account_id`, `role_name`), update name and email in place | An account rename keeps the session, its settings and its chain. | **Chosen by the owner** |
| Match b | Leapp match (`name`, `role_arn`, `email`) | An account rename deletes the session and its chained sessions. | Not chosen |

## 6. Left to the builder

- Module layout in `leapp-core` (for example `sessions/sso_role.rs`, `integrations.rs`).
- How `fake-aws` scripts `CreateToken` answers (pending N times, then token), failures and paging.
- The throttle mechanism (max 5 `ListAccountRoles` calls in any 1 s window, retry with backoff on
  throttling).
- Exact dialog layout, within base spec 14.6 and 14.7.
- Following the portal URL redirects (base spec 11.4 step 1): the fake can serve the start URL.
- The builder check settled these as builder calls (the plan states each choice): the timer and
  clock for device-code polling, the throttle, logout and delete of an integration while
  offline, a change of the portal URL while logged in, a sync that finds a session that is
  `Pending` or held by an edit, and an SSO Role session as the parent of a chained session.

## 7. Acceptance

The acceptance tests of base spec 16 F4 and F5 (with the F5 change in 4.1), plus:
- No secret of this feature is in `workspace.json`, the request log assertions confirm the token
  is sent only to SSO calls, and the element tree has no token.
- `workspace()` returns while an SSO token keychain write is blocked (same shape as the
  `token_lock` test of the parent token).
- Owner's manual check with the real work account.
