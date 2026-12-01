# Leapp RS F4 + F5: AWS SSO and SSO region control Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The user adds an AWS SSO (IAM Identity Center) integration, logs in with a device code
in the browser, syncs the accounts and roles into SSO Role sessions, starts them like other
sessions, and sets one region for all sessions of an integration (F5) with one menu item.

**Architecture:** All AWS, file and keychain work stays in `leapp-core` behind the `Leapp`
facade. A new `sso/` module does the device-code login (`oidc.rs`), the portal calls with a
throttle (`portal.rs`) and the sync diff (`sync.rs`); `integrations.rs` does create, edit, logout
and delete; `sessions/sso_role.rs` gets role credentials and plugs into the one
`session_credentials` path, so start, refresh, change and chained parents work as for the other
types. "Set region for all" is one `change_sessions` call. `Config` gets an `Opener` (URLs), a
`Sleeper` (the poll wait) and the `sso`/`sso_oidc` endpoints. The device code is a `Prompter`
question that core drops when the login ends. The app adds a sidebar with integrations, an
integration dialog, a device-code dialog, a status bar and a "Set region for all" dialog.

**Tech Stack:** Rust 2024 (toolchain 1.100), tokio, `aws-sdk-sts` 1 (Query), new `aws-sdk-sso`
1 and `aws-sdk-ssooidc` 1 (REST-JSON; checked: `aws-sdk-sso` 1.123.0 and `aws-sdk-ssooidc`
1.125.0 need `aws-smithy-runtime` 1.16.4 and `aws-smithy-json` 0.65.1, the versions in
`Cargo.lock`; MSRV 1.94.1), jiff, serde, Rune + rune-kit at rev
`3d4e2dfcecb71890f7f4d6167e82fe6db9dbb695`, `fake-aws` (axum).

**Spec:** docs/superpowers/specs/2026-12-01-leapp-rs-f4-f5-sso-design.md (on top of docs/superpowers/specs/2026-11-23-leapp-rs-design.md)

Read also: base spec sections 6, 9.2, 9.4, 10, 11.3, 11.4, 12, 14.1, 14.2, 14.5, 14.6, 14.7, 15,
16 (F4, F5); `leapp-rs/CLAUDE.md`; the F2, F3 and F4 sections of
`docs/superpowers/plans/2026-11-24-leapp-rs-f0-carry-forward.md`. Leapp references (relative to
the repo root): `packages/core/src/services/aws-sso-oidc.service.ts`,
`packages/core/src/services/integration/aws-sso-integration-service.ts`,
`packages/core/src/services/session/aws/aws-sso-role-service.ts`. Layout reference:
`docs/images/screens/newuxui/aws-sso.png`, `main-window.png`.

## Global Constraints

- Run all commands in `leapp-rs/`. Done means `cargo test --workspace` passes, and
  `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` are clean.
- Branch `f4-f5-sso` (made from `master` at `ab5751a4`). Never stage `.nvmrc` (the owner's own
  change).
- **Commits.** Implementer and fixer subagents never commit. The commit step of each task is: "The
  main agent verifies; a separate Sonnet commit subagent commits the listed files (signed, one new
  commit, message given)". One new commit per task and per fix. No amend, no squash. The message
  ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. If signing fails
  (1Password locked), the commit subagent stops and reports; signing is never bypassed. Never
  `git push --force` (use `git fp` after a rebase).
- **Reviews.** A Sonnet reviewer reviews each task and also runs the `rust-review` skill. After
  the last task, one reviewer checks the whole branch.
- **E2E first.** Core behavior is tested through the public `Leapp` API in
  `crates/leapp-core/tests/` against `fake-aws`, a `TempDir` home and `MemoryStore` (or
  `FlakyStore`). UI behavior is tested with `AppHarness` in `crates/leapp-app/tests/`. Each task
  runs red-green at that level: write the failing test, run it and see it fail, implement, run it
  and see it pass, then run the three workspace commands.
- **Units alone.** If a unit must be tested alone, the task first lists its failure modes for the
  owner to review, before any test is written (Task 5 Step 1 does this for the throttle and the
  poll loop; both are then tested through the public API).
- **No tautological tests.** Each test must fail if its behavior breaks. Assert real outputs: the
  text of `<home>/.aws/credentials`, `workspace.json`, `MemoryStore` contents, the `fake-aws`
  request log (with times), the prompter and opener records, the element tree.
- Tests never touch the real home, the real keychain or real AWS, and never open a browser: the
  `Opener` in tests is a `RecordingOpener`. `Config::new` uses a `RecordingOpener` by default;
  only `main.rs` sets `SystemOpener`, and only for a run that is not headless. The app is never
  run with a window by an agent.
- **Secrets.** The SSO access token, the OIDC client secret, the device code and the role
  credentials are secrets. They never go in `workspace.json`, logs, `Debug` output, error text or
  the element tree. The access token is kept only in the `SecretStore` under
  `sso-token-<integration id>`. The client ID and secret are never stored (each login registers
  again). The user code (`ABCD-EFGH`) and the verification URL are shown to the user; they are not
  secrets. Tests for this are in Tasks 2 and 3.
- **Keychain and locks.** Never write or delete in the keychain while the core `state` lock is
  held. Where a state check and a keychain write or delete must be one step, hold
  `Leapp::token_lock` (take it before `state`, never while `state` is held), as
  `save_parent_token` does. Task 4 tests that `workspace()` returns while an SSO token write is
  blocked.
- `leapp-core` must not depend on Rune. `leapp-core` gets `aws-sdk-sso`, `aws-sdk-ssooidc` (same
  features as `aws-sdk-sts`: `default-features = false`, `rustls`, `rt-tokio`,
  `behavior-version-latest`) and `tokio` (workspace) as normal dependencies.
- `workspace.json` stays `version: 1`. A file written by F3 (no `integrations`) must load
  unchanged; new fields get `#[serde(default)]`.
- Element keys are the test contract. Keep all F0 to F3 keys (`leapp-rs/CLAUDE.md`).
- Spec values, verbatim:
  - `RegisterClient`: `clientName = "leapp-rs"`, `clientType = "public"`. `CreateToken`:
    `grantType = "urn:ietf:params:oauth:grant-type:device_code"`. Page size 30 (`maxResults` /
    query `max_result`) for `ListAccounts` and `ListAccountRoles`. `SSO_MAX_TPS = 5`.
  - Errors: `AWS SSO login cancelled`; `AWS SSO login timed out. Log in again.`
  - Role ARN of an SSO Role session: `arn:aws:iam::<account id>/<role name>` (Leapp format,
    spec 11.3), plus separate `account_id` and `role_name` fields.
  - Labels: type chooser `AWS Single Sign-On`; empty state button `Add AWS SSO integration`;
    provider chip `AWS Single Sign-On` (red); sidebar header `Integrations`; integration menu
    `Log in and sync` (offline) or `Sync` (online), `Log out`, `Set region for all sessions…`,
    `Edit`, `Delete` (in this order; `…` is U+2026); dialog fields `Alias`, `Portal URL`,
    `Portal region (IAM Identity Center region)`, `Region for new sessions (optional)` with the
    option `None (use default region)`; the help text under it, exactly: `New sessions from a sync
    get this region. To change existing sessions, use Set region for all sessions.`; the Set
    region dialog text, exactly: `This changes the region of all N sessions of <alias>, also
    sessions you changed by hand.`; device-code dialog title `Log in to <alias>`, buttons
    `Open browser again`, `Cancel`; status bar `Syncing <alias>: N of M accounts` and
    `Sync done: X added, Y removed`.
- Decisions that bind this plan (record each in the ledger at Task 0; the owner reviews them with
  the plan):
  - **F45-D1 Poll timer.** `Config.sleeper: Arc<dyn Sleeper>` does the wait between `CreateToken`
    calls (default: `tokio::time::sleep`); the login deadline (`expiresIn`) is read from
    `Config.clock`. Core tests use a `RecordingSleeper` that records each wait and moves the
    `ManualClock`, so no test waits 5 s and the tests assert the exact intervals.
  - **F45-D2 Throttle.** Real time (`tokio::time::sleep`, `std::time::Instant`), one throttle per
    sync: at most 5 `ListAccountRoles` call starts in any 1.1 s window (`SSO_THROTTLE_WINDOW`; the
    0.1 s margin keeps 6 calls out of any 1 s window at the server, where the arrival times
    jitter). On `TooManyRequestsException` it waits 200, 400, then 800 ms (`SSO_RETRY_BACKOFF`)
    and tries again; the 4th throttle error fails the sync. Each retry also passes the throttle.
    Real time, because the acceptance test reads the real arrival times in the fake's log.
  - **F45-D3 Offline logout and delete.** With no token (or an expired one), logout makes no
    `Logout` call; it still clears `access_token_expiration` and stops the integration's active
    sessions. Any error of the `Logout` call is ignored: the token is deleted locally anyway, and
    a network error must not keep a token or block a delete. Delete of an offline integration
    works the same way. Logout also stops the active chained sessions below the integration's SSO
    sessions, at each depth (owner decision 2026-12-01).
  - **F45-D4 Portal change while logged in.** An edit that changes `portal_url` or
    `portal_region` deletes the token, clears `access_token_expiration` and bumps the
    integration's login generation (a login in flight then saves nothing and fails with
    `Error::IntegrationChanged`). No `Logout` call. Active sessions stay active until their next
    refresh or start, which logs in again. An edit of `alias` or `session_region` only keeps the
    token.
  - **F45-D5 Sync and busy sessions.** A kept session gets its new `name` and `email` in place
    whatever its status (no credentials change). A session to remove goes through
    `delete_session`; if that gives `Error::ProfilePending` (the session or one below it is
    `Pending` or held by an edit), the session stays, it counts in `SyncReport.kept_back`, and the
    next sync removes it. New sessions are added in the same save as the in-place updates.
  - **F45-D6 SSO parent of a chained session.** `session_credentials` gets an `SsoRole` branch
    that calls `GetRoleCredentials` (no cache, like F23-R8); the chained session then calls
    `AssumeRole` with those keys. The parent's status and section do not change.
  - **F45-D7 Opener.** `pub trait Opener: Send + Sync { fn open_url(&self, url: &str) -> Result<()>; }`
    in `config.rs`, field `Config.opener: Arc<dyn Opener>`. `RecordingOpener` (exported; default
    of `Config::new`) records and opens nothing. `SystemOpener` runs `open <url>` (macOS
    `std::process::Command`, no new crate) and refuses a URL that does not start with `https://`.
  - **F45-D8 Device-code question.** `Prompter::show_device_code(&self, code: &DeviceCode)` is an
    `async fn` that returns only when the user cancels (or the UI drops the question). Core runs it
    in a `tokio::select!` (`biased`, cancel first) with the poll loop and drops it when the login
    ends (token, timeout, error, shutdown). Contract: a prompter closes its dialog when that
    future is dropped. `UiPrompter` does this with a drop guard that sends
    `Msg::DeviceCodeClosed { token }`. "Open browser again" calls `Leapp::open_url`.
  - **F45-D9 Re-login only on 401.** A start, refresh or chained parent logs in again one time
    only when `GetRoleCredentials` gives `UnauthorizedException`; other errors fail at once
    (a browser login does not fix `ForbiddenException` or throttling).
  - **F45-D10 Keychain key** `sso-token-<integration id>` (design 4.2; base spec 9.4 said
    `sso-<integration_id>-access-token`).
  - **F45-D11 No redirect follow.** The portal URL is used as typed (trimmed). Base spec 11.4
    step 1 (follow redirects) needs an HTTP client crate; the AWS CLI also uses the start URL as
    typed. Deferred to the carry-forward list.
  - **F45-D12 One login per integration.** A per-integration `tokio::sync::Mutex` serializes
    logins. A request that waited while a login ran and failed gets that same error
    (`SsoLoginCancelled`, `SsoLoginTimeout`, or the AWS error); it does not open a second browser
    login.
  - **F45-D13 Token margin.** A token is used while more than 60 s are left
    (`SSO_TOKEN_MARGIN`); else the action logs in first.
  - **F45-D14 Sync all.** The toolbar [⟳] syncs the online integrations one after another. An
    offline integration is skipped (no login from the toolbar). Each failure is one toast message.
    An integration that shows as online but whose token the server refuses (401) logs in one
    more time (final review fix, ruling FW-R1). Offline integrations are still skipped.
  - **F45-D15 Progress.** No `Event` channel (core has none). `sync_integration` and `sync_all`
    take `on_progress: &(dyn Fn(SyncProgress) + Send + Sync)`; the app sends
    `Msg::SyncProgress` from it.
  - **F45-D16 Copy role ARN** of an SSO session copies `arn:aws:iam::<account id>:role/<role name>`
    (a real ARN). The stored `role_arn` keeps the Leapp format.
  - **F45-D17 Role column.** Rows show the role name in `cell-role-<id>` for SSO and chained
    sessions (roles of one account share the account name). A parent option of the chained form
    for an SSO session reads `<account name> (<role name>)`.
  - **F45-D18 Field label** `Region for new sessions (optional)` (base spec 14.6 said `Region for
    all sessions (optional)`, which contradicts design 4.1).
  - **F45-D19 Delete integration.** Logout (F45-D3), then `delete_session` for each SSO session
    (its chained sessions go too). A `ProfilePending` stops the delete with that error; the
    integration stays, the sessions deleted so far stay deleted, and the user can try again.
  - **F45-D20 SSO clients.** SSO and SSO-OIDC calls use the portal region, a 10 s operation
    timeout and one attempt (`RetryConfig::standard().with_max_attempts(1)`); our own retry is
    only F45-D2.
  - **F45-D21 Set region for all** also sets `session_region` (base spec F5 "On OK: set
    `session_region`"), in the same `change_sessions` save. If every session and `session_region`
    already have the region, it does nothing.

## Tasks at a glance

| Task | Crate | What it builds |
|---|---|---|
| 1 | fake-aws | SSO-OIDC and SSO operations (REST-JSON), bearer token, times in the request log |
| 2 | core | Tracer: model, `Config` (endpoints, opener, sleeper), create integration, basic login, sync, start one SSO session |
| 3 | app | Tracer: type chooser, add-integration dialog, sidebar item with "Log in and sync", device-code dialog, SSO rows |
| 4 | core | Login complete: slow down, cancel, timeout, other errors, token reuse, one login at a time, shutdown, `token_lock` |
| 5 | core | Sync complete: failure modes for review, paging, throttle and backoff, progress, re-sync diff, busy sessions, sync all |
| 6 | core | SSO start and refresh: re-login on 401, login on expiry, refresh, SSO parent of a chained session |
| 7 | core | Logout, edit and delete of an integration; login generation |
| 8 | app | Sidebar complete: dot, menu, edit, delete, filter; empty-state button; role column; row menu of SSO rows |
| 9 | app | Toolbar sync, status bar, device-code dialog complete, refresh login |
| 10 | core | F5: `session_region`, sync uses it, `set_region_for_all` |
| 11 | app | F5: region field with help text, "Set region for all sessions…" dialog |
| 12 | docs | `CLAUDE.md`, carry-forward, headless scenes |

After Task 3 (tracer), the main agent shows the owner the headless snapshots and asks for
feedback before Task 4. After Task 12, the owner's manual check with the real work account.

## Review Focus

1. The token arrives, but the device-code dialog stays open for ever (core did not drop the
   question, or the UI missed the close). Tests `the_dialog_closes_when_the_token_arrives`
   (Task 2, core: `device_closed() == 1`) and `the_device_dialog_closes_after_the_login` (Task 3,
   app: `dlg-device-code` gone, 0 questions). (Tasks 2, 3)
2. A role is removed on the server while its session is `Active` on `default` over a section that
   the user wrote, with an active chained session below it → the sync stops both, puts the user's
   section back byte for byte, and deletes both sessions. Test
   `a_removed_active_session_is_stopped_with_its_chain`. (Task 5)
3. The token expired and "Set region for all" restarts 2 active sessions → exactly one browser
   login, and both end `Active`. Test `one_login_serves_all_restarts`. (Task 10)
4. The user logs out while the keychain write of a new token waits (a macOS prompt) → no token
   stays in the keychain and `access_token_expiration` is `None`. Test
   `a_logout_during_a_slow_token_write_leaves_no_token`. (Task 7)
5. The user clicks "Sync" twice (or the toolbar sync runs during a menu sync) → one login, and no
   session is created two times. Test `two_syncs_at_once_share_one_login_and_make_no_duplicates`.
   (Task 4)

---

### Task 0 (controller, no subagent): Branch and ledger

- [ ] Check out `f4-f5-sso` (made from `master`). `git status` shows only `.nvmrc` and the new
  docs.
- [ ] Record F45-D1 to F45-D21 in the ledger.
- [ ] Commit: The main agent verifies; a separate Sonnet commit subagent commits
  `docs/superpowers/specs/2026-12-01-leapp-rs-f4-f5-sso-design.md` and
  `docs/superpowers/plans/2026-12-01-leapp-rs-f4-f5-sso.md` (signed, one new commit, message
  `docs: F4 and F5 SSO design and plan`).

### Task 1: SSO-OIDC and SSO in fake-aws

**Files:**
- Modify: `crates/fake-aws/src/lib.rs`, `crates/fake-aws/Cargo.toml` (dev-deps `aws-sdk-sso`,
  `aws-sdk-ssooidc`; add both to `[workspace.dependencies]` in the root `Cargo.toml` with the
  features of `aws-sdk-sts`)
- Create: `crates/fake-aws/tests/sso.rs`

**Interfaces (verified in the SDK sources, `aws-sdk-sso` 1.123.0 and `aws-sdk-ssooidc` 1.125.0):**
- Routing: the handler checks method and path first, else it reads the Query `Action=` as now.

  | Op (`Recorded.action`) | HTTP | Input | Answer (JSON, `Content-Type: application/json`) |
  |---|---|---|---|
  | `RegisterClient` | `POST /client/register` | body `clientName`, `clientType` | `clientId` `fake-client-{n}`, `clientSecret` `fake-client-secret-{n}`, `clientIdIssuedAt`, `clientSecretExpiresAt` (now + 90 days, epoch s) |
  | `StartDeviceAuthorization` | `POST /device_authorization` | body `clientId`, `clientSecret`, `startUrl` | `deviceCode` `fake-device-{n}`, `userCode` `ABCD-EFGH`, `verificationUri` `<url>/device`, `verificationUriComplete` `<url>/device?user_code=ABCD-EFGH`, `expiresIn` (default 600), `interval` (default 5) |
  | `CreateToken` | `POST /token` | body `clientId`, `clientSecret`, `grantType`, `deviceCode` | `accessToken` `fake-sso-access-{n}`, `tokenType` `Bearer`, `expiresIn` (default 28800) |
  | `ListAccounts` | `GET /assignment/accounts` | query `max_result`, `next_token`; header `x-amz-sso_bearer_token` | `accountList` [`accountId`, `accountName`, `emailAddress`], `nextToken` |
  | `ListAccountRoles` | `GET /assignment/roles` | query `account_id`, `max_result`, `next_token`; bearer header | `roleList` [`roleName`, `accountId`], `nextToken` |
  | `GetRoleCredentials` | `GET /federation/credentials` | query `role_name`, `account_id`; bearer header | `roleCredentials` {`accessKeyId` `ASIASSO{n:04}`, `secretAccessKey` `fake-sso-secret-{n}`, `sessionToken` `fake-sso-token-{n}`, `expiration` now + 3600 s in epoch **ms**} |
  | `Logout` | `POST /logout` | bearer header | empty body, 200 |

- A REST-JSON error (from `fail_next`, or a check below) is: the status, header
  `x-amzn-ErrorType: <code>`, body `{"__type":"<code>","message":"<message>","error":"<code>","error_description":"<message>"}`.
  The SDK reads the code from the header and the message from `message` (`json_errors.rs`).
- Checks: the portal ops answer `401 UnauthorizedException` `Session token not found or invalid`
  for a bearer token that the fake did not issue or that `Logout` or `revoke_sso_tokens` revoked.
  `GetRoleCredentials` and `ListAccountRoles` answer `404 ResourceNotFoundException` for an
  unknown account or role.
- `Recorded` gets `bearer_token: Option<String>` (from `x-amz-sso_bearer_token`) and
  `at: std::time::Instant` (arrival time). `params` holds the query pairs and the top-level JSON
  string and number fields of the body.
- New methods: `pub fn set_sso_accounts(&self, accounts: Vec<FakeAccount>)` with
  `pub struct FakeAccount { pub id: String, pub name: String, pub email: String, pub roles: Vec<String> }`
  and `FakeAccount::new(id, name, email, &[roles])`; `set_sso_page_size(n)` (items per page; the
  smaller of it and `max_result`; default 30); `set_device_interval(secs: i32)`;
  `set_device_expires_in(secs: i32)`; `set_token_expires_in(secs: i32)`; `revoke_sso_tokens()`.
  `fail_next`, `delay_next` and `count` work with the op names above. `nextToken` is the index of
  the next item as text.

- [ ] **Step 1: Write the failing tests** in `tests/sso.rs` (real SDK clients with
  `endpoint_url(fake.url())`, region `eu-west-1`):
  - `the_device_flow_answers_in_order`: `register_client` → `client_id() == Some("fake-client-1")`;
    `start_device_authorization` → `user_code() == Some("ABCD-EFGH")`, `interval() == 5`;
    `create_token` → `access_token() == Some("fake-sso-access-1")`, `expires_in() == 28800`;
    the records have `params["clientName"]`, `params["startUrl"]`, `params["grantType"]`.
  - `a_pending_error_is_an_authorization_pending_exception`:
    `fail_next("CreateToken", 400, "AuthorizationPendingException", "pending")` → the SDK error
    `is_authorization_pending_exception()`; the next call gets a token. Same for
    `SlowDownException` → `is_slow_down_exception()`.
  - `the_portal_pages_accounts_and_roles`: 2 accounts × 2 roles, `set_sso_page_size(1)`;
    `list_accounts().max_result(30)` follows `next_token` → 2 pages, 2 accounts; the 2nd record has
    `params["next_token"] == "1"`, `bearer_token == Some(<token>)`.
  - `role_credentials_need_a_valid_token`: `get_role_credentials` with the issued token →
    `ASIASSO0001`, `expiration` within 5 s of now + 3600 s (ms); with `"bad"` →
    `is_unauthorized_exception()`; after `logout` the issued token also gets 401.
  - `throttling_is_a_too_many_requests_exception`: `fail_next("ListAccountRoles", 429,
    "TooManyRequestsException", "slow")` → `is_too_many_requests_exception()`.
  - `requests_record_their_arrival_time`: two calls → `requests()[1].at >= requests()[0].at`.
- [ ] **Step 2: Run** `cargo test -p fake-aws --test sso` → FAIL (`set_sso_accounts` not
  defined; the paths answer the Query error).
- [ ] **Step 3: Implement.** Keep the STS tests green (`cargo test -p fake-aws --test sts`).
- [ ] **Step 4: Run** `cargo test -p fake-aws` → PASS; then the three workspace commands.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files and `Cargo.lock` (signed, one new commit, message
  `feat(fake-aws): SSO-OIDC and SSO portal operations`).

### Task 2: Tracer bullet in core: integration, login, sync, start

**Files:**
- Modify: `crates/leapp-core/Cargo.toml`, `src/lib.rs`, `src/config.rs`, `src/model.rs`,
  `src/error.rs`, `src/sessions/mod.rs` (export), `src/sessions/chained.rs`
  (`session_credentials` dispatch), `src/sessions/iam_user.rs` (`aws_message` moves to a shared
  place, it is generic over `SdkError<E>`; the SSO crates use the same `SdkError` type)
- Create: `src/integrations.rs` (validation, `create_integration`), `src/sso/mod.rs`,
  `src/sso/oidc.rs` (login), `src/sso/portal.rs` (clients, list, role credentials),
  `src/sso/sync.rs`, `src/sessions/sso_role.rs`
- Test: `crates/leapp-core/tests/sso_login.rs` (new), `tests/common/mod.rs`,
  `tests/workspace_compat.rs`

**Interfaces:**
- Model: `pub type IntegrationId = Uuid;`
  `pub struct Integration { pub id, pub alias: String, pub portal_url: String, pub portal_region: String, pub session_region: Option<String>, pub access_token_expiration: Option<Timestamp> }`
  (`Serialize`, `Deserialize`, `Clone`, `Debug`, `PartialEq`; `session_region` is always `None`
  until Task 10); `Workspace.integrations: Vec<Integration>` with `#[serde(default)]`;
  `Workspace::integration(id) -> Option<&Integration>`;
  `Workspace::sessions_of(id: IntegrationId) -> Vec<SessionId>` (SSO sessions only);
  `Integration::is_online(&self, now: Timestamp) -> bool` (`now < access_token_expiration`).
- `SessionKind::SsoRole { role_arn: String, account_id: String, role_name: String, integration_id: IntegrationId, email: String }`
  (serde tag `sso_role`). `Session::account()` gives `account_id`. Every `match` on
  `SessionKind` gets the arm: `iam_user_credentials` → `WrongSessionType`, `store_account` and
  `account_missing` do nothing, `delete_session` deletes no keys for it.
- `pub struct NewIntegration { pub alias, pub portal_url, pub portal_region }` (derived `Debug`;
  Task 10 adds `session_region`).
- `pub struct SyncReport { pub added: usize, pub removed: usize, pub kept_back: usize }`;
  `pub struct SyncProgress { pub integration_id: IntegrationId, pub done: usize, pub total: usize }`.
- `pub struct DeviceCode { pub integration_alias: String, pub user_code: String, pub verification_uri_complete: String }`.
- Config: `Endpoints { sts, sso: Option<String>, sso_oidc: Option<String> }`;
  `Config.opener: Arc<dyn Opener>` (F45-D7); `Config.sleeper: Arc<dyn Sleeper>` with
  `#[async_trait] pub trait Sleeper: Send + Sync { async fn sleep(&self, d: std::time::Duration); }`
  and `pub struct TokioSleeper`; `Config::new` sets `RecordingOpener::default()` and
  `TokioSleeper`. `RecordingOpener::urls() -> Vec<String>`. `Prompter` gets
  `async fn show_device_code(&self, code: &DeviceCode);` (F45-D8).
- Facade:
  - `pub fn create_integration(&self, req: NewIntegration) -> Result<IntegrationId>`: alias
    required (`Field::Alias`); portal URL trimmed, must start with `https://` or `http://` and
    have a host (`Field::PortalUrl`, message `must start with https://`); portal region in
    `regions::REGIONS` (`Field::PortalRegion`).
  - `pub async fn sync_integration(&self, id: IntegrationId, on_progress: &(dyn Fn(SyncProgress) + Send + Sync)) -> Result<SyncReport>`:
    gets a token (logs in if needed), lists accounts and roles (page size 30, follow
    `nextToken`), then under the lock adds the new sessions (name = account name, region =
    `settings.default_region`, profile `default`). Task 5 completes the diff.
  - `pub fn open_url(&self, url: &str) -> Result<()>` (calls `config.opener`).
  - `pub fn now(&self) -> Timestamp` (the config clock; the UI dot uses it).
  - `pub const SSO_TOKEN_MARGIN`, `SSO_PAGE_SIZE: i32 = 30`, `SSO_MAX_TPS: usize = 5`.
- Crate: `pub(crate) async fn sso_token(&self, id: IntegrationId) -> Result<String>` (keychain
  token if valid, else `login`); `pub(crate) async fn login(&self, id) -> Result<String>`: 
  `RegisterClient` → `StartDeviceAuthorization` → `opener.open_url(verificationUriComplete)` →
  `select!` of `prompter.show_device_code` and the poll loop (wait `interval` with
  `config.sleeper`, then `CreateToken`; `AuthorizationPendingException` = go on) → save the token
  (`save_sso_token`, see below) and `access_token_expiration = clock.now() + expiresIn`.
  `pub(crate) fn save_sso_token(&self, id, token: &str, expiration: Timestamp, generation: u64) -> Result<()>`
  in `sso/oidc.rs`: under `token_lock`, checks under a short `state` lock that the integration
  exists and its login generation (`State.login_generation: HashMap<IntegrationId, u64>`) is
  unchanged, writes the keychain with no `state` lock, then saves the expiration under `state`.
  A changed generation returns `Error::IntegrationChanged`.
- `sessions/sso_role.rs`: `pub(crate) async fn sso_role_credentials(&self, session: &Session) -> Result<Issued>`
  (`GetRoleCredentials` in the portal region; `fresh: false`; expiration from epoch ms).
- Errors: `Error::IntegrationNotFound(Uuid)` (`"integration {0} not found"`),
  `Error::SsoLoginCancelled` (`"AWS SSO login cancelled"`), `Error::SsoLoginTimeout`
  (`"AWS SSO login timed out. Log in again."`), `Error::IntegrationChanged`
  (`"the integration changed during the login. Try again."`); `Field::{Alias, PortalUrl, PortalRegion, SessionRegion}`
  (Display `alias`, `portal_url`, `portal_region`, `session_region`).
- Test harness (`tests/common`): every `Harness` sets `endpoints.sso` and `endpoints.sso_oidc` to
  the fake, `opener` to `pub opener: Arc<RecordingOpener>`, `sleeper` to
  `pub sleeper: Arc<RecordingSleeper>` (records each wait; with a `ManualClock` it also moves the
  clock by the wait). `ScriptedPrompter` gets `device_answers(Vec<DeviceAnswer>)` with
  `pub enum DeviceAnswer { Wait, Cancel }` (empty queue = `Wait`: `std::future::pending()`),
  `device_codes() -> Vec<DeviceCode>`, and `device_closed() -> usize` (a drop guard in the
  future counts drops and returns). Helpers: `pub fn two_accounts() -> Vec<FakeAccount>`
  (`111111111111` `prod` `prod@example.com` roles `Admin`, `ReadOnly`; `222222222222` `dev`
  `dev@example.com` roles `Admin`, `Deploy`), `Harness::my_org(&self) -> IntegrationId`
  (alias `my-org`, URL `https://my-org.awsapps.com/start`, portal region `eu-west-1`),
  `no_progress()`.

- [ ] **Step 1: Write the failing tests** in `tests/sso_login.rs` (`Harness::with_manual_clock`):
  - `add_log_in_sync_and_start_one_sso_session` (tracer): `set_sso_accounts(two_accounts())`;
    `sync_integration(my_org, no_progress)` → `SyncReport { added: 4, removed: 0, kept_back: 0 }`.
    Log order: `RegisterClient` (`clientName = leapp-rs`, `clientType = public`),
    `StartDeviceAuthorization` (`startUrl = https://my-org.awsapps.com/start`,
    `clientId = fake-client-1`), `CreateToken` (`grantType = urn:ietf:params:oauth:grant-type:device_code`,
    `deviceCode = fake-device-1`), `ListAccounts` (`max_result = 30`, bearer
    `fake-sso-access-1`), 2 × `ListAccountRoles`. `opener.urls() == [<fake url>/device?user_code=ABCD-EFGH]`;
    `device_codes()[0].user_code == "ABCD-EFGH"`, `integration_alias == "my-org"`.
    `secrets["sso-token-<id>"] == "fake-sso-access-1"`; `access_token_expiration ==
    clock.now() + 28800 s` (read `clock.now()` right after the sync; the sleeper moved the clock
    by the 5 s wait before the save, and nothing moves it after). 4 sessions: names `prod`, `prod`, `dev`, `dev`; one has
    `role_arn = "arn:aws:iam::111111111111/Admin"`, `account_id = "111111111111"`,
    `role_name = "Admin"`, `email = "prod@example.com"`, region `us-east-1`, profile `default`.
    Then `start(prod/Admin)` → a `GetRoleCredentials` record with `account_id = 111111111111`,
    `role_name = Admin`, bearer `fake-sso-access-1`; `[default]` has `aws_access_key_id =
    ASIASSO0001`, `aws_session_token = fake-sso-token-1`, `region = us-east-1`; status `Active`;
    `count("StartDeviceAuthorization") == 1`.
  - `the_login_polls_until_the_token_comes` (spec F4): `fail_next("CreateToken", 400,
    "AuthorizationPendingException", "pending")` two times → `count("CreateToken") == 3`;
    `sleeper.slept() == [5 s, 5 s, 5 s]`; token saved.
  - `the_dialog_closes_when_the_token_arrives` (Review Focus 1): after the sync,
    `device_closed() == 1`.
  - `an_sso_session_round_trips_in_the_workspace_file`: sync; `reopen()`; workspace equal; the
    JSON (`serde_json`) has a session with `"type": "sso_role"` and `integrations[0].alias ==
    "my-org"`; `session.account() == Some("111111111111")`.
  - `no_sso_secret_leaves_the_keychain`: sync and start; `workspace_text()` and
    `format!("{:?}", leapp.workspace())` contain none of `fake-sso-access-`, `fake-client-secret-`,
    `fake-device-`, `fake-sso-secret-`, `fake-sso-token-`; no `MemoryStore` value equals
    `fake-client-secret-1`; only `sso-token-<id>` holds `fake-sso-access-1`; in the request log,
    `bearer_token.is_some()` only for `ListAccounts`, `ListAccountRoles`, `GetRoleCredentials`
    and `Logout`; `fail_next("GetRoleCredentials", 403, "ForbiddenException", "no access")` →
    the error text contains `no access` and not `fake-sso-access-`.
  - `integration_input_is_checked`: alias `"  "` → `Field::Alias`; URL `my-org.awsapps.com/start`
    → `Field::PortalUrl`; region `xx-nowhere-1` → `Field::PortalRegion`; `workspace_text()`
    unchanged after each.
  - In `workspace_compat.rs`, extend the F3 fixture test: `integrations` is empty.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test sso_login` → FAIL (types not defined).
- [ ] **Step 3: Implement.** Keep the poll loop small; Task 4 adds slow down, timeout and the
  other errors. `UiPrompter` gets a stub `show_device_code` that waits for ever (Task 3 replaces
  it), so the app builds. `provider_label` and `provider_color` get an `SsoRole` arm
  (`AWS Single Sign-On`, red `oklch(0.6, 0.2, 25.0)` or the Leapp SCSS value); `row_menu.rs` gives
  SSO rows no `Edit session` item.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files and `Cargo.lock` (signed, one new commit, message
  `feat(leapp-core): SSO integration, device-code login, sync and SSO Role start`).

### Task 3: Tracer bullet in the app

**Files:**
- Create: `crates/leapp-app/src/views/sidebar.rs` (moved from `main_window.rs`),
  `src/views/integration_dialog.rs`, `src/views/device_code_dialog.rs`
- Modify: `src/lib.rs`, `src/bridge.rs`, `src/main.rs`, `src/views/mod.rs`,
  `src/views/main_window.rs`, `src/views/type_chooser.rs`
- Test: `crates/leapp-app/tests/sso.rs` (new), `tests/common/mod.rs`

**Interfaces:**
- Bridge: `Msg::DeviceCode { token: u64, code: DeviceCode, reply: oneshot::Sender<()> }`,
  `Msg::DeviceCodeClosed { token: u64 }`, `Msg::IntegrationDone { token: u64, result: Result<(), Error> }`,
  `Msg::SyncDone { alias: String, result: Result<SyncReport, Error> }`. `UiPrompter::show_device_code`
  sends `DeviceCode` with a new token, waits for the reply (a dropped reply also returns), and
  holds a guard whose `Drop` sends `DeviceCodeClosed { token }`. `Question::DeviceCode { token, code, reply }`
  joins the question queue (armed like the others); `DeviceCodeClosed` removes the question with
  that token wherever it is in the queue.
- `main.rs`: a run that is not headless sets `config.opener = Arc::new(SystemOpener)`.
- Keys: `btn-type-aws-sso` (`AWS Single Sign-On`); `dlg-integration` (wrapper; rune-kit `Dialog`
  key `dlg-intg`), `fld-alias`, `fld-portal-url`, `sel-portal-region` (region `Combobox`, options
  `sel-portal-region-option-<region>`), `err-alias`, `err-portal-url`, `err-portal-region`,
  `err-integration-form`, `btn-integration-submit` (`Add`; `Save` in edit mode),
  `btn-integration-cancel`; sidebar `nav-integrations` (header `Integrations`),
  `nav-integration-<id>` (the alias), `integration-menu-<id>` (its `⋯`), `imenu-<id>` (the
  `Menu`: frame `imenu-<id>-menu`, items `imenu-<id>-item<i>`); `dlg-device-code`,
  `txt-user-code`, `btn-device-open-browser`, `btn-device-cancel`; `cell-role-<id>`.
- The submit runs `create_integration` off the render thread (token pattern of `ChainedDone`).
  "Log in and sync" runs `sync_integration` in `Ui::run`-style and sends `SyncDone`.
- AppHarness: `config.endpoints.sso` and `sso_oidc` = the fake; `pub opener: Arc<RecordingOpener>`;
  `config.sleeper` = `ShortSleeper` (real `tokio::time::sleep` of at most 10 ms);
  `tap_integration_menu_item(id, label)`; `open_integration_form()` (`btn-create`, then
  `btn-type-aws-sso`).

- [ ] **Step 1: Write the failing tests** in `tests/sso.rs`:
  - `add_an_integration_log_in_and_see_rows` (spec F4 app E2E): `set_sso_accounts(two_accounts)`,
    `delay_next("CreateToken", 1 s)`; open the form; type `my-org`, the URL; type `eu-west-1` in
    `sel-portal-region` and tap its option; tap `btn-integration-submit` → `nav-integration-<id>`
    text `my-org`; `tap_integration_menu_item(id, "Log in and sync")` → settle on
    `has("dlg-device-code")`; `text_of("txt-user-code") == "ABCD-EFGH"`; `opener.urls().len() ==
    1`; settle on 4 `row_keys()`; `cell-provider-<sid>` `AWS Single Sign-On`; `cell-role-<sid>`
    `Admin`; `!tree_contains("fake-sso-access")`.
  - `the_device_dialog_closes_after_the_login` (Review Focus 1): after the rows show,
    `!has("dlg-device-code")` and `pending_question_count() == 0`.
  - `an_sso_row_starts`: after the sync, tap `status-<sid>` → label `active`; the credentials
    file has `ASIASSO0001`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test sso` → FAIL (`btn-type-aws-sso` missing).
- [ ] **Step 3: Implement.** Layout from `docs/images/screens/newuxui/aws-sso.png` and base spec
  14.1, 14.6, 14.7 (`txt-user-code` in large text). F23-R12 ends: the chooser has three types.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-app): add an SSO integration, log in with a device code, see its sessions`).
- [ ] **Step 6 (checkpoint, main agent):** render `--snap` PNGs of the main window with SSO rows
  and of the device-code dialog (temporary scenes are fine; Task 12 makes them final), show them
  to the owner with the tracer result, and get feedback before Task 4.

### Task 4: Login complete (core)

**Files:**
- Modify: `crates/leapp-core/src/sso/oidc.rs`, `src/lib.rs` (`State.login_generation`, the login
  locks), `src/sessions/mod.rs` (no change of start; check only)
- Test: `crates/leapp-core/tests/sso_login.rs`

**Interfaces:**
- Login rules: `interval` from the answer, 5 s if it is 0 or less; `SlowDownException` adds 5 s
  to the interval for the rest of this login; deadline `clock.now() + expiresIn` (checked after
  each wait: past the deadline → `SsoLoginTimeout`); any other `CreateToken` error →
  `SsoLoginTimeout` (spec 11.4 step 5); a `RegisterClient` or `StartDeviceAuthorization` error →
  `Error::Aws(message)`; `closing` is checked before each `CreateToken` → `Error::Closing`.
- F45-D12: `Leapp.logins: Mutex<HashMap<IntegrationId, Arc<tokio::sync::Mutex<LoginSlot>>>>`
  with `struct LoginSlot { attempt: u64, last_failure: Option<LoginFailure> }` and
  `enum LoginFailure { Cancelled, TimedOut, Aws(String), Changed, Closing }` (maps back to the
  `Error`). A caller notes `attempt` before it waits for the slot; if `attempt` moved and there is
  no valid token, it returns the `last_failure` of that attempt.
- F45-D13: `pub const SSO_TOKEN_MARGIN: SignedDuration = SignedDuration::from_secs(60)`.

- [ ] **Step 1: Write the failing tests:**
  - `slow_down_adds_five_seconds`: `fail_next(CreateToken, 400, SlowDownException)` then a token
    → `slept() == [5 s, 10 s]`.
  - `the_interval_of_aws_is_used`: `set_device_interval(2)` → `slept() == [2 s]`.
  - `cancel_ends_the_login`: `device_answers([Cancel])` → `Err(SsoLoginCancelled)`, text
    `AWS SSO login cancelled`; no `sso-token-` key; `access_token_expiration == None`; 0
    sessions; `count("ListAccounts") == 0`.
  - `the_login_times_out`: `set_device_expires_in(12)`, 10 queued pending errors →
    `Err(SsoLoginTimeout)`, text `AWS SSO login timed out. Log in again.`;
    `count("CreateToken") == 2` (waits at 5 s and 10 s; the 3rd wait ends at 15 s > 12 s);
    `device_closed() == 1`; no token.
  - `another_token_error_fails_the_login`: `fail_next(CreateToken, 400, "AccessDeniedException",
    "denied")` → `Err(SsoLoginTimeout)`; `count("CreateToken") == 1`.
  - `a_register_error_shows_the_aws_message`: `fail_next(RegisterClient, 400,
    "InvalidRequestException", "bad client")` → `Err(Aws(m))`, `m` contains `bad client`;
    `opener.urls()` empty; no device question.
  - `a_valid_token_is_reused`: two syncs → `count("StartDeviceAuthorization") == 1`.
  - `a_token_near_its_end_logs_in_again`: sync; `clock.advance(28800 s - 30 s)`; sync →
    `count("StartDeviceAuthorization") == 2`, the 2nd `ListAccounts` has bearer
    `fake-sso-access-2`.
  - `a_missing_keychain_token_logs_in_again`: sync; `secrets.delete("sso-token-<id>")`; sync →
    a 2nd login.
  - `two_syncs_at_once_share_one_login_and_make_no_duplicates` (Review Focus 5):
    `delay_next(CreateToken, 300 ms)`; `tokio::join!` two `sync_integration` → both `Ok`;
    `count("StartDeviceAuthorization") == 1`; 4 sessions; `added` of the two reports sums to 4.
  - `a_waiting_sync_gets_the_cancel_of_the_first`: `device_answers([Cancel])`, delay `RegisterClient`
    100 ms; join two syncs inside a 5 s `tokio::time::timeout` (a second login would wait for
    ever) → both `Err(SsoLoginCancelled)`; `count("RegisterClient") == 1`.
  - `a_login_stops_at_shutdown`: 50 queued pending errors; run the sync on a thread; wait until
    `device_codes().len() == 1`; `shutdown()` → the sync ends with `Err(Closing)`; no token;
    `device_closed() == 1`.
  - `a_slow_sso_token_write_does_not_hold_the_workspace` (CLAUDE.md gotcha; shape of
    `a_slow_parent_token_write_does_not_hold_the_workspace`): `FlakyStore::block_set("sso-token-")`;
    sync on a scoped thread; `gate.wait_blocked()`; `workspace()` on another thread returns
    within 2 s; open the gate; the sync is `Ok` and the expiration is saved.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test sso_login` → the new tests FAIL (at least
  slow down, timeout, the shared login and shutdown).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-core): SSO login with slow down, timeout, cancel and one login per integration`).

### Task 5: Sync complete (core)

**Files:**
- Modify: `crates/leapp-core/src/sso/sync.rs`, `src/sso/portal.rs` (throttle, backoff)
- Create: `crates/leapp-core/src/sso/throttle.rs`
- Test: `crates/leapp-core/tests/sso_sync.rs` (new)

**Interfaces:**
- `pub(crate) struct Throttle { max: usize, window: Duration, starts: tokio::sync::Mutex<VecDeque<Instant>> }`
  with `async fn acquire(&self)` (F45-D2; `SSO_THROTTLE_WINDOW = 1100 ms`,
  `SSO_RETRY_BACKOFF = [200 ms, 400 ms, 800 ms]`).
- Sync diff (design 4.1, F45-D5), match key (`integration_id`, `account_id`, `role_name`):
  1. Fetch everything first. A fetch error changes nothing and is returned.
  2. One critical section: for each candidate with a match, set `name` and `email`; for each
     candidate without one, add a session (region from Task 10 rules; until then the default
     region; profile `default`); save. Note the sessions of this integration with no candidate.
  3. Outside the lock, `delete_session` each noted session: `Ok` or `BackupMissing` counts in
     `removed` (a missing backup is returned after the sync completes, F1-R8); `ProfilePending`
     counts in `kept_back`; another error is returned after the other deletes ran.
- `on_progress` gets `SyncProgress { done, total }` after each account's roles (`total` = number
  of accounts).
- `pub async fn sync_all(&self, on_progress: &(dyn Fn(SyncProgress) + Send + Sync)) -> Vec<(IntegrationId, Result<SyncReport>)>`
  (F45-D14: online ones only, in workspace order).

- [ ] **Step 1: Failure modes (owner review before tests).** Show this list to the owner and wait
  for OK. Each item has a test below or in Task 4.
  - Throttle: (T1) 6 calls start in less than 1 s; (T2) a wait of 0 or less makes a busy loop;
    (T3) every call waits 1 s (too slow); (T4) a retry after `TooManyRequestsException` skips the
    throttle; (T5) the retry never stops, or stops at the 1st throttle error; (T6) an error that is
    not throttling is retried; (T7) the 2nd page of one account's roles is not counted.
  - Poll loop (Task 4 tests): (P1) polls faster than `interval`; (P2) `SlowDownException` does not
    add 5 s, or the addition is lost at the next poll; (P3) `interval` 0 makes a busy loop; (P4)
    the loop never ends after `expiresIn`; (P5) a pending error ends the login, or another error is
    taken as pending (endless loop); (P6) a cancel is ignored while a `CreateToken` call waits;
    (P7) the login goes on after shutdown; (P8) the dialog stays after the login ends.
- [ ] **Step 2: Write the failing tests** in `tests/sso_sync.rs`:
  - `sync_follows_paging_on_both_calls` (spec F4): `set_sso_page_size(1)` → 4 sessions with names
    `prod`, `prod`, `dev`, `dev`; `count("ListAccounts") == 2`, `count("ListAccountRoles") == 4`;
    the 2nd `ListAccounts` has `next_token = "1"`; a 2nd-page `ListAccountRoles` has
    `next_token = "1"` (T7: it counts in the throttle check below).
  - `sync_reports_progress`: collected progress `[(1, 2), (2, 2)]`.
  - `a_resync_removes_a_gone_role_and_keeps_the_rest` (spec F4): sync; `change_region(prod/Admin,
    "us-west-2")`; `change_profile(prod/Admin, "ci")`; remove `Deploy` on the fake; sync →
    `SyncReport { added: 0, removed: 1, kept_back: 0 }`; no `Deploy` session; `prod/Admin` has
    the same id, `us-west-2` and profile `ci`.
  - `a_renamed_account_keeps_its_sessions`: sync; a chained session C under `prod/Admin`; rename
    account `111111111111` to `production`, email `ops@example.com` → same ids, `name ==
    "production"`, `email == "ops@example.com"`; C still there; `added == 0`, `removed == 0`.
  - `a_removed_active_session_is_stopped_with_its_chain` (Review Focus 2): user section
    `[default]` in the file; answer yes; start `prod/Admin`; chained C on `ci` under it, started;
    remove `Admin` of `111111111111` on the fake; sync → `[default]` text byte-identical to the
    user's; no `[ci]`; no C, no `prod/Admin`; `removed == 1`.
  - `a_busy_session_is_removed_at_the_next_sync` (F45-D5): `delay_next(GetRoleCredentials, 500 ms)`;
    start `dev/Deploy` on a thread; while it is `Pending`, remove `Deploy` and sync →
    `removed == 0`, `kept_back == 1`, the session is there; after the start ends, sync →
    `removed == 1`.
  - `the_throttle_keeps_five_calls_per_second` (spec F4; T1, T3): 12 accounts × 1 role; for each
    `i`, `ListAccountRoles[i + 5].at - ListAccountRoles[i].at >= 1 s`; the whole sync takes less
    than 4 s.
  - `throttling_is_retried_with_backoff` (T4, T5): `fail_next(ListAccountRoles, 429,
    "TooManyRequestsException", "slow")` two times → `Ok`, 4 sessions;
    `count("ListAccountRoles") == 4`; the gaps after the 1st and 2nd failure are at least 200 ms
    and 400 ms.
  - `endless_throttling_fails_the_sync` (T5): 4 queued throttle errors → `Err(Aws(m))`, `m`
    contains `slow`; 0 sessions (nothing changes).
  - `a_role_error_is_not_retried` (T6): `fail_next(ListAccountRoles, 403, "ForbiddenException",
    "no")` → `Err`; `count("ListAccountRoles") == 1`.
  - `sync_all_syncs_only_online_integrations` (F45-D14): integrations A (logged in by a sync) and
    B (never) → `sync_all` gives one entry for A, `Ok`; `count("StartDeviceAuthorization") == 1`.
  - `new_sessions_get_the_default_region_and_profile`: `update_settings(eu-west-1)` → new
    sessions have `eu-west-1` and the `default` profile.
- [ ] **Step 3: Run** `cargo test -p leapp-core --test sso_sync` → FAIL.
- [ ] **Step 4: Implement.**
- [ ] **Step 5: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 6: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-core): SSO sync with paging, throttle and an in-place diff`).

### Task 6: SSO start, refresh and chained parent (core)

**Files:**
- Modify: `crates/leapp-core/src/sessions/sso_role.rs`, `src/sessions/chained.rs`
- Test: `crates/leapp-core/tests/sso_sessions.rs` (new)

**Interfaces:**
- `sso_role_credentials`: token from `sso_token`; on `UnauthorizedException` it deletes that
  token (under `token_lock`, only if the keychain still holds the same token), logs in again one
  time (F45-D9) and calls again; a 2nd failure is returned. An unknown integration gives
  `IntegrationNotFound`.
- `session_credentials` uses it for an `SsoRole` session at any level of a chain (F45-D6).
- `update_iam_user` and `update_iam_role_chained` on an SSO session return
  `WrongSessionType` (spec 11.3). `change_region` and `change_profile` work.

- [ ] **Step 1: Write the failing tests:**
  - `a_failed_role_call_logs_in_again_one_time` (spec F4): sync; `revoke_sso_tokens()`;
    `start(prod/Admin)` → `count("GetRoleCredentials") == 2`, `count("StartDeviceAuthorization")
    == 2`; `secrets["sso-token-<id>"] == "fake-sso-access-2"`; `Active`.
  - `a_second_401_fails_the_start`: `fail_next(GetRoleCredentials, 401, "UnauthorizedException",
    "Session token not found or invalid")` two times → `Err(Aws(m))` with that text; `Inactive`;
    the credentials file unchanged; `count("StartDeviceAuthorization") == 2`.
  - `another_role_error_does_not_log_in`: `fail_next(GetRoleCredentials, 403,
    "ForbiddenException", "no access")` → `Err` with `no access`; `count("StartDeviceAuthorization")
    == 1`.
  - `a_start_logs_in_when_the_token_expired`: `clock.advance(28801 s)` → the start asks a device
    code and ends `Active`.
  - `an_active_sso_session_is_refreshed`: `clock.advance(1201 s)`; `refresh_tick()` →
    `refreshed == [id]`; `[default]` has `ASIASSO0002`; no 2nd login.
  - `a_refresh_logs_in_when_the_token_expired` (design 4.2): `clock.advance(28801 s)`;
    `refresh_tick()` → `device_codes().len() == 2`; refreshed.
  - `an_sso_session_can_be_a_parent` (F45-D6): chained C (role
    `arn:aws:iam::123456789012:role/deploy`, profile `ci`) with parent `prod/Admin`; `start(C)` →
    `GetRoleCredentials` then `AssumeRole` with `access_key_id == Some("ASIASSO0001")` and
    `session_token == Some("fake-sso-token-1")`; `[ci]` has `fake-chained-token-1`; the parent is
    `Inactive` and has no section.
  - `sso_sessions_cannot_be_edited`: both update functions → `Err(WrongSessionType(id))`;
    `change_region(id, "eu-west-1")` → `Ok`.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test sso_sessions` → FAIL (re-login, chained).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-core): SSO Role start, refresh, re-login and chained parent`).

### Task 7: Logout, edit and delete of an integration (core)

**Files:**
- Modify: `crates/leapp-core/src/integrations.rs`, `src/sso/oidc.rs`, `src/model.rs`
- Test: `crates/leapp-core/tests/integrations.rs` (new)

**Interfaces:**
- `pub struct IntegrationUpdate { pub alias, pub portal_url, pub portal_region }` (Task 10 adds
  `session_region`). `pub fn update_integration(&self, id, req) -> Result<()>`: validation of
  create; F45-D4 for a portal change (token delete under `token_lock`, then bump
  `login_generation` and clear the expiration under `state`).
- `pub async fn logout(&self, id) -> Result<()>`: under `token_lock`: bump `login_generation`,
  read and delete the token, clear the expiration and save; then (no lock) `Logout` with the read
  token if it was valid (errors ignored, F45-D3); then stop each `Active` session of the
  integration (a `BackupMissing` is returned after the others stopped).
- `pub async fn delete_integration(&self, id) -> Result<()>`: F45-D19; the last step removes the
  integration from the workspace and the `logins` slot.

- [ ] **Step 1: Write the failing tests:**
  - `logout_calls_aws_deletes_the_token_and_stops_sessions` (spec F4): an active SSO session on
    `default` and an active IAM User on `dev` → `logout` → one `Logout` record with bearer
    `fake-sso-access-1`; no `sso-token-` key; expiration `None`; the SSO session `Inactive`, no
    `[default]`; the IAM User still `Active`.
  - `logout_while_offline_makes_no_call`: never logged in → `Ok`; `count("Logout") == 0`.
  - `a_failed_logout_call_still_logs_out`: `fail_next(Logout, 500, "InternalServerException",
    "x")` → `Ok`; no token.
  - `a_logout_during_a_slow_token_write_leaves_no_token` (Review Focus 4): `block_set("sso-token-")`;
    sync on a thread; `wait_blocked()`; logout on a 2nd thread; sleep 300 ms; open the gate; join
    both → no `sso-token-` key; expiration `None`; `count("Logout") == 1`. (The sync result is
    not asserted: the token write ends before the logout takes `token_lock`, so the sync may go on
    and get a 401 from the revoked token.)
  - `delete_integration_removes_its_sessions_and_token` (spec F4): 2 integrations synced (the
    fake gives both the same accounts); a chained C under an SSO session of A; one SSO session of
    A active → `delete_integration(A)` → no integration A; none of A's 4 sessions; no C; no
    `sso-token-<A>`; no section of A's session; B and its 4 sessions unchanged;
    `count("Logout") == 1`.
  - `delete_of_an_offline_integration_works`: `logout` first, then delete → `Ok`, sessions gone,
    no 2nd `Logout`.
  - `delete_with_a_busy_session_keeps_the_integration`: a `Pending` SSO session (delayed
    `GetRoleCredentials`) → `Err(ProfilePending(_))`; the integration is still there.
  - `an_alias_edit_keeps_the_login`: change alias only → token and expiration kept.
  - `a_portal_edit_clears_the_login`: change `portal_url` → no token, expiration `None`; the next
    sync logs in with the new `startUrl`.
  - `a_portal_edit_during_a_login_keeps_no_token`: `delay_next(CreateToken, 500 ms)`; sync on a
    thread; wait for the device code; `update_integration` with a new portal region → the sync
    gives `Err(IntegrationChanged)`; no token.
  - `integration_edit_is_checked`: the 3 validation errors of create; an unknown id →
    `IntegrationNotFound`.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test integrations` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-core): log out, edit and delete SSO integrations`).

### Task 8: Sidebar, integration menu, edit, delete, filter (app)

**Files:**
- Create: `crates/leapp-app/src/views/integration_menu.rs`
- Modify: `src/views/sidebar.rs`, `src/views/integration_dialog.rs`, `src/views/main_window.rs`,
  `src/views/row_menu.rs`, `src/views/chained_dialog.rs` (`parent_options` label, F45-D17),
  `src/views/delete_dialog.rs`, `src/lib.rs`
- Test: `crates/leapp-app/tests/integrations.rs` (new), `tests/row_menu.rs`

**Interfaces:**
- Consumes: `update_integration`, `logout`, `delete_integration`, `Integration::is_online`,
  `Leapp::now`, `Workspace::sessions_of`, `Workspace::descendants`.
- Keys: `btn-add-integration` (the ⊕ beside `Integrations`), `dot-integration-<id>` (label
  `online, expires in N hours` (N rounded down, at least 1) or `offline`; a rune-kit `Tooltip`
  on hover is optional), menu items per Global Constraints (`Set region for all sessions…` comes
  in Task 11), `dlg-delete-integration`, `btn-delete-integration-yes`,
  `btn-delete-integration-no` (armed with `CONFIRM_ARM_SECONDS`), `btn-empty-add-integration`.
  Delete text: `Delete integration <alias>? Its N sessions will also be deleted.` (N = SSO
  sessions plus the chained sessions below them; N = 1: `Its 1 session will also be deleted.`;
  N = 0: only the first sentence).
- Filter: `Ui.filter: Option<IntegrationId>`; a tap on `nav-integration-<id>` shows only its SSO
  sessions; `nav-all-sessions` clears it; the selected item has the `layer_02` fill. A deleted
  integration clears the filter.
  The filter also shows the chained sessions below the SSO sessions of the integration, at each
  depth (owner decision 2026-12-01).
- SSO row menu: `Start session`/`Stop session`, `Change region…`, `Change named profile…`,
  `Copy account number`, `Copy role ARN` (F45-D16), `Delete session` (no `Edit session`).

- [ ] **Step 1: Write the failing tests** (helper `synced_my_org(&mut h) -> IntegrationId`:
  creates `my-org` through core, taps `Log in and sync`, and settles on 4 rows; the fake gives the
  token at the first poll, so the dialog needs no answer):
  - `the_dot_shows_online_and_offline`: after a sync, `dot-integration-<id>` label is
    `online, expires in 8 hours` (the harness clock does not move during the login); after `h.clock.advance(28801 s)` and a
    `Refreshed`, label `offline`.
  - `the_menu_label_follows_the_login`: offline → items `Log in and sync`, `Log out`, `Edit`,
    `Delete`; online → first item `Sync`.
  - `edit_changes_the_alias`: `Edit` opens `dlg-integration` with the values; change alias to
    `work`; save → `nav-integration-<id>` text `work`.
  - `an_edit_error_shows_under_the_field`: URL `nope` → `err-portal-url` text has
    `must start with https://`.
  - `delete_asks_and_removes`: `Delete` → text `Delete integration my-org? Its 4 sessions will
    also be deleted.`; `btn-delete-integration-yes` disabled until `wait_for_arming()`; yes → no
    `nav-integration-<id>`, `row_keys()` empty, `count("Logout") == 1`.
  - `log_out_stops_its_sessions`: an active SSO row → `Log out` → `status-<sid>` `inactive`;
    the dot `offline`.
  - `a_click_on_an_integration_filters_the_table` (spec F4): 2 integrations, 1 IAM User → tap
    `nav-integration-<A>` → `row_keys()` are A's 4 rows only; `nav-all-sessions` → 9 rows.
  - `the_empty_state_offers_an_integration`: no sessions → `btn-empty-add-integration` opens
    `dlg-integration`.
  - `an_sso_row_menu_has_no_edit` (in `row_menu.rs`): labels in order `Start session`,
    `Change region…`, `Change named profile…`, `Copy account number`, `Copy role ARN`,
    `Delete session`; `Copy role ARN` → clipboard `arn:aws:iam::111111111111:role/Admin`;
    `Copy account number` → `111111111111`.
  - `the_parent_select_names_the_sso_role`: the chained form lists
    `sel-parent-option-<sid>` with text `prod (Admin)`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test integrations --test row_menu` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-app): integration sidebar with menu, edit, delete and filter`).

### Task 9: Toolbar sync, status bar, device-code dialog complete (app)

**Files:**
- Create: `crates/leapp-app/src/views/status_bar.rs`
- Modify: `src/views/main_window.rs` (toolbar), `src/views/device_code_dialog.rs`,
  `src/bridge.rs`, `src/lib.rs`, `src/refresh.rs` (no change expected: a tick login uses the same
  question)
- Test: `crates/leapp-app/tests/sync.rs` (new), `tests/sso.rs`

**Interfaces:**
- Keys: `btn-sync-all` (icon ⟳, label `Sync integrations`; disabled when no integration is
  online), `status-bar` (one line at the bottom of the main pane; shown only while it has text).
- `Msg::SyncProgress { alias: String, done: usize, total: usize }`. Status text: during a sync
  `Syncing <alias>: N of M accounts`; after it `Sync done: X added, Y removed` for
  `SYNC_DONE_SECONDS = 5.0` of `poll` time (with `kept_back > 0` it adds
  ` (Z in use; the next sync removes them)`). An error goes to the toast as
  `Sync of <alias> failed: <error>`.
- Device dialog: `btn-device-open-browser` calls `Leapp::open_url` with the dialog's URL;
  `btn-device-cancel` answers the question (armed).

- [ ] **Step 1: Write the failing tests:**
  - `the_toolbar_syncs_online_integrations` (F45-D14): A online, B offline; a new role on the
    fake; tap `btn-sync-all` → a 5th row of A; `count("StartDeviceAuthorization") == 1`.
  - `sync_all_is_disabled_offline`: no online integration → `is_disabled("btn-sync-all")`.
  - `the_status_bar_shows_progress_and_the_result`: `delay_next(ListAccountRoles, 0 ms)`, then
    `delay_next(ListAccountRoles, 500 ms)` (the queue delays the 2nd account) → settle on `text_of("status-bar") == "Syncing my-org: 1 of 2 accounts"`;
    then `Sync done: 4 added, 0 removed`; after 5 s of frames, no `status-bar`.
  - `a_sync_error_shows_in_the_toast`: `fail_next(ListAccounts, 403, "ForbiddenException",
    "no")` → `toast-error` text starts with `Sync of my-org failed:`.
  - `open_browser_again_opens_the_url_again` (in `tests/sso.rs`): 300 queued pending errors; in
    the dialog, `wait_for_arming()`, tap `btn-device-open-browser` → `opener.urls().len() == 2`,
    both the `verificationUriComplete`.
  - `cancel_in_the_device_dialog_ends_the_login`: tap `btn-device-cancel` → toast
    `AWS SSO login cancelled`; no rows; no `sso-token-` key.
  - `the_dialog_title_names_the_integration`: `has_text("Log in to my-org")`.
  - `a_refresh_tick_logs_in_through_the_dialog` (design 4.2): an active SSO row;
    `h.clock.advance(28801 s)`; `delay_next(CreateToken, 1 s)`; `h.spawn_refresh_loop()` →
    `dlg-device-code` shows; the fake gives the token → the row stays `active`; the file has `ASIASSO0002`.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test sync --test sso` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-app): toolbar sync, sync status bar and the device-code dialog`).

### Task 10: F5 core: integration session region and "Set region for all"

**Files:**
- Modify: `crates/leapp-core/src/model.rs` (`NewIntegration`, `IntegrationUpdate` get
  `session_region: Option<String>`), `src/integrations.rs`, `src/sso/sync.rs`,
  `src/sessions/change.rs`
- Test: `crates/leapp-core/tests/sso_region.rs` (new)

**Interfaces:**
- `session_region`: `None` or empty after trim = not set; else it must be in `regions::REGIONS`
  (`Field::SessionRegion`). Create and update save it and change no session (design 4.1; clear is
  not a reset).
- Sync step 2: a new session gets `integration.session_region`, else `settings.default_region`.
- `pub async fn set_region_for_all(&self, id: IntegrationId, region: &str) -> Result<()>`:
  validates the region (`Field::Region`); F45-D21 no-op check; then
  `change_sessions(&ws.sessions_of(id), |ws| { integration.session_region = Some(region); each session.region = region })`.
  Only sessions of `id` (design anti-goal).

- [ ] **Step 1: Write the failing tests** (accounts: `111111111111` roles `Admin`, `ReadOnly`;
  `222222222222` role `Admin`; so 3 sessions):
  - `set_region_for_all_changes_every_session` (spec F5 test 1, design 4.1): `change_region(S1,
    "us-west-2")`; start S2 → `set_region_for_all(my_org, "eu-central-1")` → all 3 have
    `eu-central-1`; S2 `Active`; `[default]` has `region = eu-central-1`;
    `integration.session_region == Some("eu-central-1")`; `count("GetRoleCredentials")` went up
    by 1.
  - `a_later_change_of_one_session_changes_only_it` (F5 test 2): then `change_region(S3,
    "eu-west-1")` → S3 `eu-west-1`, S1 and S2 `eu-central-1`.
  - `a_sync_after_set_region_uses_it` (F5 test 3): add role `Deploy` on the fake; sync → the new
    session has `eu-central-1`; the 3 others unchanged.
  - `without_session_region_new_sessions_get_the_default_region` (F5 test 4): settings
    `ap-south-1` → a new synced session has `ap-south-1`.
  - `another_integration_does_not_change` (F5 test 5, anti-goal): integration B with 3 sessions
    in `us-east-1` → still `us-east-1` after A's set region; B's `session_region` `None`.
  - `the_integration_field_never_changes_sessions` (design 4.1): `update_integration` with
    `session_region` `Some("eu-west-2")`, then `Some("eu-west-3")`, then `None` → the sessions
    JSON (`serde_json` of `sessions`) byte-identical after each; `session_region` saved each time.
  - `one_login_serves_all_restarts` (Review Focus 3): S1, S2 active; `clock.advance(28801 s)` →
    `set_region_for_all` → `count("StartDeviceAuthorization")` up by exactly 1; S1, S2 `Active`.
  - `a_busy_session_stops_set_region_for_all`: S1 `Pending` (delayed `GetRoleCredentials`) →
    `Err(ProfilePending(_))`; no region changed; `session_region` unchanged.
  - `session_region_is_checked`: `xx-nowhere-1` in create, update and `set_region_for_all` →
    `InvalidInput` with `SessionRegion`, `SessionRegion`, `Region`.
- [ ] **Step 2: Run** `cargo test -p leapp-core --test sso_region` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-core): integration session region and set region for all sessions`).

### Task 11: F5 app: region field and "Set region for all sessions…"

**Files:**
- Create: `crates/leapp-app/src/views/set_region_dialog.rs`
- Modify: `src/views/integration_dialog.rs`, `src/views/integration_menu.rs`, `src/bridge.rs`,
  `src/lib.rs`
- Test: `crates/leapp-app/tests/set_region.rs` (new)

**Interfaces:**
- Integration dialog: `sel-session-region` (region `Combobox` with the extra first option
  `sel-session-region-option-none`, text `None (use default region)`), `err-session-region`,
  `txt-session-region-help` (the exact help text of Global Constraints).
- Menu item `Set region for all sessions…`: the 3rd item, after `Log out` (Global
  Constraints order). Dialog keys: `dlg-set-region-all`, `txt-set-region-all` (the exact
  text, N = `sessions_of(id).len()`), `sel-set-region-all` (options
  `sel-set-region-all-option-<region>`; it opens on `session_region`, else the default region),
  `btn-set-region-all-save` (`Set region`), `btn-set-region-all-cancel`.
  `Msg::SetRegionDone { token: u64, result: Result<(), Error> }`; the save runs off the render
  thread; an error goes to the toast and closes the dialog.

- [ ] **Step 1: Write the failing tests:**
  - `set_region_from_the_integration_menu` (spec F5 app E2E): 3 SSO rows, one changed by hand →
    `Set region for all sessions…` → `text_of("txt-set-region-all") == "This changes the region of
    all 3 sessions of my-org, also sessions you changed by hand."`; choose `eu-central-1`; save →
    every `cell-region-<sid>` `EU-CENTRAL-1`.
  - `the_field_has_its_help_and_a_none_option` (design 4.1): open `Edit` →
    `text_of("txt-session-region-help")` equals the help text; tap the trigger →
    `sel-session-region-option-none` text `None (use default region)`.
  - `saving_the_field_changes_no_row`: choose `eu-west-2`; save → core `session_region ==
    Some("eu-west-2")`; every `cell-region-<sid>` unchanged; then choose `None` and save →
    `session_region == None`, rows unchanged.
  - `the_labels_tell_the_regions_apart`: `has_text("Portal region (IAM Identity Center region)")`
    and `has_text("Region for new sessions (optional)")`.
  - `cancel_changes_nothing`: open the dialog, choose a region, cancel → regions unchanged.
- [ ] **Step 2: Run** `cargo test -p leapp-app --test set_region` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS; clippy and fmt clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message
  `feat(leapp-app): session region field and set region for all sessions`).

### Task 12: Docs and headless scenes

**Files:**
- Modify: `crates/leapp-app/src/lib.rs` (`SCENES`: `integration-dialog` (add mode, with the
  session region field and help), `device-code` (one integration and a `Question::DeviceCode`
  with a dummy reply), `sso-sessions` (one integration with 4 SSO rows written straight to the
  workspace through core, the sidebar item and a status bar text), `set-region-all`),
  `leapp-rs/CLAUDE.md`, `docs/superpowers/plans/2026-11-24-leapp-rs-f0-carry-forward.md`
- Test: `cargo run -p leapp-app -- --list-scenes` lists the 4 new scenes; `--snap
  target/shots/<scene>.png --scene <scene>` writes each PNG (not committed). Compare by eye with
  `docs/images/screens/newuxui/aws-sso.png` and `main-window.png`; report big differences.

- [ ] **Step 1:** Add the scenes (they need no AWS: they write the workspace through core
  functions or set UI state). Run `--list-scenes` and `--snap` each.
- [ ] **Step 2:** `CLAUDE.md`: the F4 and F5 keys (Tasks 3, 8, 9, 11, with `imenu-<id>` and its
  items, `sel-session-region-option-none`); the new scenes in the scenes line; Rules: the SSO
  token, client secret and device code are secrets, the key `sso-token-<id>`; Gotchas:
  `aws-sdk-sso` and `aws-sdk-ssooidc` use REST-JSON (fake-aws routes by method and path; errors use
  `x-amzn-ErrorType`); `Config::new` uses a `RecordingOpener` and only `main.rs` sets
  `SystemOpener`; the device-code question closes when core drops its future; core tests use
  `RecordingSleeper` and the app harness a 10 ms `ShortSleeper`; the throttle uses real time;
  `save_sso_token` and logout hold `token_lock` (F4 now follows the rule).
- [ ] **Step 3:** Carry-forward: mark the F4 item "Empty state: Add AWS SSO integration button"
  done (commit and `the_empty_state_offers_an_integration`); add an "F4 and F5" section with the
  items this plan deferred: portal URL redirects (F45-D11); the device-code question waits behind
  another question in the queue; an F8 note that a login in a refresh tick blocks the tick (with
  the MFA item); `sync_all` runs integrations one after another; anything the reviews defer.
- [ ] **Step 4:** `cargo test --workspace`, clippy and fmt → clean.
- [ ] **Step 5: Commit.** The main agent verifies; a separate Sonnet commit subagent commits the
  listed files (signed, one new commit, message `docs: F4 and F5 keys, scenes and carry-forward`).

### After Task 12

- [ ] The final whole-branch review on the most capable model, with `rust-review`, then one fix
  wave (each fix one commit, by the commit subagent).
- [ ] **Owner's manual check with the real work account (not a test).** The owner runs
  `cargo run -p leapp-app` and:
  1. Adds the work integration (`btn-create` → `AWS Single Sign-On`, or the ⊕ in the sidebar):
     alias, portal URL, portal region.
  2. Chooses `Log in and sync`, compares the code in the browser with the dialog, and approves.
  3. Sees the accounts and roles as rows (provider `AWS Single Sign-On`, role names), the green
     dot and `Sync done: X added, 0 removed`.
  4. Chooses `Set region for all sessions…`, picks the work region, and sees every region chip
     change.
  5. Starts one session, then runs `aws sts get-caller-identity --profile <p>` (for `default`:
     `--profile default`) and sees the assumed SSO role ARN of the right account.
  6. Optional: `Log out` (the session stops and the dot is grey), then `Sync` again (a new
     browser login).
- [ ] The finish menu (superpowers:finishing-a-development-branch).
