# ADR 0002: One database per GitHub account

Date: 2026-12-17. Status: accepted (decided 2026-12-14 as D1 of
`docs/design/multi-account-plan.md`; built in multi-account steps 1-6).

## Context

Forkline signs in to more than one github.com account (for example work and
personal) and switches between them. Before this, all user-specific state
sat in one database with no account column: `notifications`,
`action_queue`, `sync_state`, `saved_views`, pins and more. Nothing tied a
token to the database's user, so a token of another user could send the
first user's queued comments, approvals and merges.

Options:

- **A. One database file per account.** No migration. Every query, index and
  bench number stays, and a query cannot read another account's rows. A repo
  both accounts use is cached and cloned twice; a combined inbox would have to
  merge two databases in Rust.
- B. An `account_id` column in one database. A combined inbox is one query.
  But about 10 tables need new primary keys (table rebuilds, not additive
  migrations), and every query, index, sync cursor and optimistic rollback
  changes. One missed `WHERE` shows or sends the wrong account's data.
- C. One process per account (`--data-dir`). Almost works already, but the
  credential is shared by all data directories, and there is no switcher.

## Decision

A.

- Files: the first account stays in the data directory (`forkline.db`,
  `git/`); every later one is in `accounts/<GitHub user id>/`.
  `accounts.json` lists the accounts and the active one. It is written to a
  temporary file and renamed. Without it, the root database is the only
  account.
- The key is GitHub's numeric user id; a login can be renamed.
- A token is used only for its own user: once per launch and after each
  sign-in, the engine asks `GET /user` and sends or syncs nothing until the id
  matches the database's `viewer`. One Credential Manager entry per account,
  `dev.forkline.app` / `github:<id>`.
- In fl-app, an `Accounts` global owns the tokio runtime and one `Store` per
  open account. Every view keeps the `Entity<Store>` it was built with
  (never a global lookup), so work that ends after a switch goes to its own
  account.
- All signed-in accounts sync, not only the one on screen, so queued actions
  reach GitHub after a switch.
- The look (theme, fonts, sidebar) is copied to the account a switch opens;
  tabs, pins, saved views and drafts stay per account.
- Remove account stops the account's engine loops, closes its database
  connections (Windows cannot delete open files), deletes its token, then its
  files. The root account deletes `forkline.db`, `-wal`, `-shm` and `git/`,
  never the data directory, which also holds `accounts.json` and `accounts/`.

## Consequences

- No SQL migration; `fl_db::queries` and `fl-search` did not change.
- A combined inbox, or two accounts on screen at once, needs new work.
- A repo used by both accounts is cloned twice.
- The window always needs an account to show. Removing the only one opens an
  empty database in the data directory, marked signed out so that a `gh`
  token does not claim it. The next user to sign in gets it. (Until
  2026-12-24 the only account could not be removed.)
- An env token (`FORKLINE_GITHUB_TOKEN`) of another user than the database's
  now refuses to sync instead of mixing data.
