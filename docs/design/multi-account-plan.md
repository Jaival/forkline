# Multi-account plan

Status: agreed, 2026-12-14 (D1-D7, each as recommended).

Goal: sign in to more than one github.com account (for example work and
personal), switch between them in the app, and never mix their data, tokens
or queued actions.

Not in this phase: GitHub Enterprise hosts, two accounts on screen at once, a
combined inbox.

## What is true today

- One database, `<data_dir>/forkline.db`. The signed-in user is one settings
  row, `viewer` (`{id, login}`); the SQL in `fl_db::queries` and `fl-search`
  reads it for `@me`. No table has an account column.
- User-specific state sits in shared tables: `notifications`, `search_hits`,
  `action_queue`, `sync_state`, `saved_views`, `following`, `explore_stars`,
  and columns such as `repos.pinned`, `repos.member`, `issues.last_viewed_at`.
- One token, Credential Manager entry `dev.forkline.app` / `github`, shared by
  all data directories. Lookup order: `FORKLINE_GITHUB_TOKEN`, that entry,
  `gh auth token` (`fl_sync::auth::token`).
- The `Store` global (`fl-app/src/store.rs`) owns the database, engine, git
  clones and tokio runtime. Views look it up when they need it
  (`Store::global`), not when they are built.

Two bugs in this, both fixed by step 1 (`crates/fl-sync/tests/identity.rs`):

- **Queued actions can change owner.** Nothing checks that the token belongs
  to `viewer`: `GET /user` runs only when the row is missing, and
  `run_actions` never reads it. Sign out and in as someone else, or run
  `gh auth switch` and restart, and the worker sends the first user's
  comments, approvals and merges with the second user's token. The cached
  inbox and pins mix too.
- **Sign out does nothing for `gh` users.** It deletes the stored token; the
  next lookup falls through to `gh auth token` and the user is signed in
  again.

## Decisions

### D1. One database per account, no SQL migration

| Option | For | Against |
|---|---|---|
| **A. One database file per account** (recommended) | No migration. Every query, index and bench number stays. A query cannot leak across accounts. | A repo that both accounts use is cached and cloned twice. A combined inbox would need to merge two databases in Rust. |
| B. `account_id` in one database | A combined inbox is one query. | New primary keys on about 10 tables, so table rebuilds, not additive migrations. Every query, index, sync cursor and optimistic rollback changes. One missed `WHERE` shows or sends the wrong account's data. |
| C. One process per account (`--data-dir`) | Almost works today. | The credential is shared by all data directories. Two windows, no switcher. |

The handoff expected a schema change. With A there is none.

### D2. Files

```
<data_dir>/
  accounts.json            which accounts exist, and the active one
  forkline.db, git/        the first account, left where it is
  accounts/<user id>/
    forkline.db, git/      every later account
```

`accounts.json`:

```json
{ "version": 1, "active": 583231,
  "accounts": [ { "id": 583231, "login": "octocat", "dir": ".", "signed_out": false } ] }
```

- The key is GitHub's numeric user id. A login can be renamed.
- The existing database does not move: no risky file renames at upgrade.
- No `accounts.json`: the root database is the only account, taken from its
  `viewer` row. No `viewer` row: it is unclaimed, and the first verified token
  claims it. That includes a `gh` token, which never opens the sign-in dialog.
- Sign-out keeps the `viewer` row (today it deletes it), so each database
  names its owner.
- Written to a temporary file, then renamed over the old one. Bench and
  `--offline` runs never write it.
- JSON and not a second SQLite file because startup has little room: median
  `app_startup_ms` is 44-61 against a budget of 70, and the last bench missed
  it in 2 of 6 rounds on both builds.

### D3. A token is used only for the user it belongs to

- **Identity check.** Once per launch, and after each sign-in, the engine
  calls `GET /user` with its token before anything else. Until the id matches
  the database's `viewer`, it sends no action and writes no sync data. A
  mismatch shows an error in the footer. Cost: one request per account and
  launch.
- This one rule covers the old credential entry, `gh` and
  `FORKLINE_GITHUB_TOKEN`. For developers it is a change: an env token of
  another user now refuses to sync instead of mixing data.
- One Credential Manager entry per account: `dev.forkline.app` /
  `github:<user id>`.
- The root account also reads the old `github` entry, so an upgrade does not
  ask for a new sign-in. Once the check matches, the token is copied to the
  new entry and the old one is deleted. On a mismatch the old entry stays: it
  may belong to another data directory.
- `gh` is asked for a named user first: `gh auth token --user <login>`, then
  for its active account (an old `gh` has no `--user`). The identity check
  decides whether either may be used.
- `signed_out` blocks every source except the env token until the user signs
  in again in this data directory.

### D4. All signed-in accounts sync, not only the one on screen

Recommended, because a queued approve or merge must reach GitHub after a
switch, and the account menu can then show each account's unread count. Each
account has its own GitHub rate limit. Inactive accounts open on a background
thread after the first frame, so launch does not pay for them.

Cheaper option: only the active account syncs. Then its queued actions wait
until the user switches back.

### D5. Look is shared, work is per account

- Shared: theme, colours, fonts, font size, icon style, secret mask, sidebar
  state, "open Home at launch". These stay in each database's `settings`. A
  switch copies them to the account it opens, so the look does not change. The
  copy also deletes keys the source does not have: a missing `theme` row means
  "system", a missing `sidebar` row means "open".
- Per account: tabs and panes, pins, repo colours, saved views, sync scope,
  unsent inline drafts.

### D6. Sign out and remove are two commands

- **Sign out**: deletes the token and stops sync and the action worker.
  Cached data and unsent actions stay, and only that account can send them
  later. If another account is signed in, the app switches to it.
- **Remove account…**: asks first, naming any unsent actions and drafts. Then
  it deletes the token, the database and the clones.

### D7. Views keep the store they were built with

`Workspace` and every view hold their `Entity<Store>` and use it for every
read and write. `Store::global` is only for code that builds a workspace.

The alternative, dropping the old views before the global changes, does not
hold: click handlers in the last drawn frame keep the old `Workspace` alive
until the next draw, and GPUI's test mode draws earlier than the real app, so
a test would pass while the app fails.

## The switch

`Accounts::switch`, run deferred (menu and palette handlers run inside a
`Workspace` update):

1. Flush the old workspace: send the approve that waits for Undo
   (`send_approval_now`), send a waiting "Done all" (`flush_done`), save the
   layout now.
2. Make the new store active. Copy the shared settings, load its repo colours.
3. Replace the window root with a new `Workspace` inside the kit's `Root`
   (`Window::replace_root`). It restores that account's tabs.

Work that outlives its view and must keep its first store:

| Where | Today |
|---|---|
| `merge_batch.rs` `report` | Looks up `Store::global` on each poll for the first account's action ids |
| `reading/action_bar.rs` `Approval::failed` | Puts drafts back in `Drafts::global` |
| `reading/action_bar.rs` `submit_review` | Puts drafts back only if the pane still exists, so a rejected review after a switch loses them |
| `workspace.rs` `schedule_save`, `signin.rs` `poll`, `list_view.rs` mark-read timer | Look up `Store::global` after a wait, while the view lives |

Issue ids are GitHub's, so both accounts can cache the same PR under the same
id. `Drafts` must therefore be per account, and the quit warning counts all of
them.

## Steps

One branch and PR per step. Each ends with
`cargo clippy --workspace --all-targets -- -D warnings` and
`cargo test --workspace`.

1. **A token bound to its user** (D3). Done 2026-12-14. Make the token sources injectable so
   tests can cover them; the identity check; entries per user id; `gh --user`;
   sign-out that holds (the flag is a settings row until step 3) and keeps
   `viewer`. Until step 3, signing in as another user than `viewer` is refused
   with a message that names the owner.
   - Check, fl-sync against the mock GitHub: A queues a comment and the token
     becomes B's. No request carries A's comment. A's token returns: it is
     sent.
   - Check: after sign-out with a `gh` token available, the app stays signed
     out, also after a restart.
   - Check: the old `github` entry moves on a match and stays on a mismatch.
2. **One `Store` per account, no visible change** (D7). Done 2026-12-15.
   New `accounts.rs` in
   fl-app: an `Accounts` global that owns the runtime and the stores. Views
   keep their store; `Drafts` moves into it. Fix the table above.
   - Check: existing tests pass (only `test_support.rs` setup changes). New
     tests with two stores: a merge report and a rejected review stay with
     store 1 after store 2 becomes active.
   - As built: `Store::global` and `Drafts::global` are gone.
     `Accounts::active` is read only where a workspace is built or its tabs
     restored, by the app-level bench and in tests. Each view, `Rows` and
     dialog keeps its `Entity<Store>`; `on_change`, `Store::emit_changed` and
     `Store::notice` take it. The colour menu reads the workspace's store when
     it opens, not while the workspace draws.
   - For step 3: a `Notice` (merge report, "Done all", failed approve) goes
     to the store it was made in, so after a switch no footer shows it. Show
     notices of every account in the active footer, naming the account.
3. **Second account and switch** (D2). Done 2026-12-16. `accounts.json`. Sign-in's network part
   returns `(id, login, token)` and stores nothing; only a live dialog commits
   it, so Cancel cancels. Signing in as a second user opens `accounts/<id>/`
   and switches to it.
   - Check: a data directory from before this step opens with the same viewer,
     pins and layout.
   - Check: approve, then switch within the Undo time. The action is in A's
     queue, not in B's.
   - Check: shared settings follow the switch, deleted keys included.
   - As built (2026-12-16): `Engine::check_token` and `Engine::auth_poll`
     return an `fl_sync::Identity` and store nothing; `Engine::sign_in`
     stores it. The dialog owns the check task, so a closed dialog drops it;
     it hands the identity to `Accounts::sign_in`, which picks or opens the
     account and resolves to the store to switch to. A new account's
     database gets its `viewer` row before its engine starts, so a `gh`
     token of another user cannot claim it first. `Workspace::switch_to`
     flushes, saves the layout, then (deferred) `Accounts::activate` and
     `Window::replace_root`. The step 1 refusal stays in the engine as a
     guard. `signed_out` is still the settings row the engine reads;
     `accounts.json` mirrors it for step 4. An account opened in a session
     keeps syncing after a switch away; after a restart only the active one
     opens (step 4).
4. **Background accounts** (D4). Done 2026-12-16. Open the other signed-in accounts on a
   background thread and run their engines. The footer names an inactive
   account that was rejected or has failed actions.
   - Check: an action queued on an inactive account is sent, also after a
     restart. An inactive account's change does not reload the active views.
   - Bench with one account and with two, at least 5 alternated rounds
     against a base build: every budget in `bench/budgets-gpui.json` passes.
     Report the time of a switch as well.
   - As built: `Accounts::open_background` runs after the first frame
     (`main.rs`); `Store::open_db` on a background thread, then
     `Store::with_db`. Signed-out accounts stay closed. The footer watches
     `Accounts::others` (signed-in, committed accounts only) and names one
     that is signed out (rejected token, or none) or has failed actions;
     their notices show with the login in front.
   - Bench 2026-12-16 against `8648fb8` (main), 6 alternated rounds each,
     seed with one account and seed with two (the second a copy of the
     first database): in rounds with the app window in front, every fps and
     latency budget passed on both builds (median `diff_scroll_fps` 240,
     `animation_fps` 211-215, `search_p95_ms` 11-14, `open_cached_item_ms`
     8-9). `launch_ms` (about 1.2 s) and `app_startup_ms` (about 185)
     missed in every round on both builds by the same amount: the known
     slow launch, not this step. Three new rounds lost the foreground and
     ran at 30 fps. `account_switch_ms` (switch -> first frame of the new
     workspace): median 9.8.
5. **UI.** Done 2026-12-16. The account menu (sidebar and rail) lists the accounts with unread
   counts and the active one checked, then "Add account…" and "Sign out". The
   palette gets "Switch to <login>", "Add account…" and "Sign out".
   - Check: gpui-kit tests for menu, palette and Cancel. Screenshots of both
     menus in a dark and a light theme.
   - As built: `Accounts::list` reads the known accounts and (for open,
     signed-in ones) their unread inbox counts on menu/palette open;
     `Accounts::open_account` opens a closed account on demand when switched
     to; `Accounts::next_signed_in` picks the next signed-in account after
     sign-out (D6), triggered via `FooterEvent::Switch` while suppressing the
     sign-in prompt during the handoff. `SignIn` titles itself "Add account"
     with a "Cancel" button when already signed in. `--open-menu account`
     opens signed-in accounts synchronously for menu screenshots. Checked by
     eye (PrintWindow, sidebar and rail, dark and light themes).
6. **Remove account** (D6), ADR 0002 (one database per account), handoff.
   Done 2026-12-17.
   - The engine loops never end today and hold the database open, and Windows
     does not delete open files. Stop both loops, wait for running tasks, drop
     the store, then delete. The root account deletes a list of files
     (`forkline.db`, `-wal`, `-shm`, `git/`), never its folder: that also
     holds `accounts.json` and `accounts/`.
   - Check: files and credentials are gone, the other account is untouched,
     also when the root account is the one removed.
   - As built: "Remove account…" (account menu and palette) acts on the
     account on screen and shows only when another account exists. A
     prompt names the unsent actions (`fl_sync::queue::unsent`) and inline
     drafts. Remove activates another account (a signed-in one first),
     then `Accounts::remove`, then builds the new workspace, all in one
     deferred step, with no flush or layout save into the removed account.
     `Accounts::remove` takes the account out of the open list and
     `accounts.json` at once (so no menu offers it and no footer watches
     it), then `Store::stop` (aborts both loops and awaits them, which frees
     the engine's identity lock), `Engine::sign_out` (deletes the token),
     `Db::close`, and deletes the files. A failed token deletion is reported
     after the files are gone. Not offered in `--offline` and bench runs,
     which never write `accounts.json`. Views of
     the old workspace may still hold the store: `Db::close` swaps each
     connection for an empty in-memory one instead of waiting for the last
     `Arc` to drop. ADR: `docs/adr/0002-one-database-per-account.md`.
   - Removing the only account, added 2026-12-24: `Accounts::remove` accepts
     the account on screen if it is the only one. After its files are gone it
     opens the data directory's own database, empty and signed out, with the
     look (D5) of the removed account; then the new workspace is built. Until
     then the old workspace stays on screen over its closed database, and
     nobody can sign in. If the database file cannot be deleted, its user
     stays listed, signed out, so that the removal can be tried again.

Every step can merge alone. Step 4 comes before step 5 because a switcher
without background accounts would strand queued actions after a restart.

## Left out, ask first

| Case | Likely? | Cost | What happens without it |
|---|---|---|---|
| Already signed out at upgrade (so `viewer` is gone), then a different user signs in | Rare, once | About 15 lines and a question to the user | They claim the old cache and its unsent actions, as today |
| Two accounts share clones of one repo | Some users | Reference counts on removal | The repo is cloned twice |
