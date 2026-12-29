# Review guide

## Always Important

A queued GitHub write (comment, approval, merge, close) that goes out under the wrong account's token. Each account has its own database (`docs/adr/0002-one-database-per-account.md`). `Engine::process_actions` sends queued actions with the token from `verified_token` (`crates/fl-sync/src/engine/actions.rs`), which rejects a token whose user id differs from the database owner (`engine/auth.rs`). A bug here can merge or comment as the wrong person, and it cannot be undone.

This is a pattern: every path that needs a token must go through `verified_token` (`process_actions` in `engine/actions.rs`, `refresh` and `try_sync` in `engine/schedule.rs`, `crates/fl-app/src/store.rs:220`). Flag a new caller that reads a token from `auth.rs` directly, or a query that crosses account databases. A claim about behavior needs a file and line.

## Check these paths

- `crates/fl-sync/src/auth.rs`: token lookup order and the credential entry per user (`user_entry`, line 26).
- `crates/fl-git/src/lib.rs`: the token goes in env as an HTTP header (line 68) and is masked in errors (line 86). A new git call must not put it in argv, a URL or a log.
- `crates/fl-db/migrations/`: applied files must not change; a schema change is a new numbered file.
- `crates/fl-db/src/queries/`: a page query returns at most 100 rows (`AGENTS.md`, Rules).
- `crates/fl-app/src/accounts.rs`: the account folder is `accounts/<id>`; a wrong folder mixes users' data.
- `vendor/gpui-pre-windows`: vendored and patched; a change needs a matching update of `vendor/gpui-pre-windows-parallel-dx.patch`.

## Skip

`Cargo.lock`, `crates/fl-app/fonts/`, `crates/fl-app/assets/`, and what clippy or `cargo test` already check.

## Nits

Style, naming and comment wording are nits. Report at most five.
