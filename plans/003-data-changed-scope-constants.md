# Plan 003: One list of data-changed scopes, and one way to test them

> **Rejected (2026-12-10):** superseded by G5 step 3
> (`docs/design/g5-reuse-plan.md`): scopes become an enum in `fl-types`, with
> one store subscription helper. Do not run this plan.

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-types/src/lib.rs crates/fl-sync/src crates/fl-app/src`
> If an in-scope line listed below changed since this plan was written,
> compare the "Current state" excerpts against the live code before
> proceeding; on a mismatch, treat it as a STOP condition.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: tech-debt
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

After a write, the sync engine and the UI emit a `DataChanged { scopes }`
event; views reload when a scope they show is in the list. Scopes are raw
strings (`"issues"`, `"pr"`, ...) typed separately at ~12 emit sites and 11
subscribe sites, with two different test idioms. A typo (`"isues"`) compiles
and silently stops a view from refreshing. After this plan, scopes are named
constants in `fl-types` and every subscriber uses one method.

## Current state

The event, `crates/fl-types/src/lib.rs:138-143`:

```rust
/// Emitted when sync or an action changed rows. The UI invalidates queries
/// whose key starts with one of `scopes` (e.g. "issues", "repos").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataChanged {
    pub scopes: Vec<String>,
}
```

Scopes in use: `issues`, `repos`, `inbox`, `pr`, `sync`, `search`, `views`.

Emit sites (raw string slices):
- `crates/fl-sync/src/engine.rs:165, 175, 234, 270, 420, 435` — `self.emit(&["sync"])`
- `crates/fl-sync/src/queue.rs:34-35` — `&["inbox", "sync"]`, `&["issues", "pr", "inbox", "sync"]`
- `crates/fl-sync/src/sync.rs:250, 360, 396, 705, 745, 756`
- `crates/fl-app/src/views/queue.rs:397`, `views/reading/action_bar.rs:252`,
  `views/reading.rs:265`, `views/repos.rs:51`, `workspace.rs:460` — `Store::emit_changed(&["..."], cx)`

Do NOT touch the other `"issues"` / `"repos"` strings in `fl-sync`: e.g.
`queue.rs:292-294, 403-471, 572-639` are SQL **table names**, and
`sync.rs:207, 708, 715` and `engine.rs:291` are sync-state keys or GraphQL
names. Only change strings passed to `emit` / `emit_changed`.

Subscribe sites — two idioms:

```rust
// views/home.rs:54-56
if ev.scopes.iter().any(|s| s == "issues" || s == "pr") {
// views/queue.rs:151-152
if ev.scopes.iter().any(|s| matches!(s.as_str(), "inbox" | "issues" | "pr")) {
```

All 11: `footer.rs:59`, `panel.rs:57-60` (two checks), `views/explore.rs:50`,
`views/home.rs:54`, `views/queue.rs:151,155` (two checks),
`views/reading/files.rs:100`, `views/reading.rs:142`, `views/repo.rs:82`,
`views/repos.rs:72`, `views/search.rs:94`, `workspace.rs:158,161` (two checks).

The doc example in `crates/fl-app/src/store.rs:8-12` shows the old idiom.

Conventions: `fl-types` holds shared DTOs; doc every pub item with `///`.
No `rustfmt.toml`; do **not** run `cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-types` | all pass |
| Narrow | `cargo test -p fl-sync` | all pass |
| Narrow | `cargo test -p fl-app` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-types/src/lib.rs`
- `crates/fl-sync/src/engine.rs`, `crates/fl-sync/src/queue.rs`, `crates/fl-sync/src/sync.rs` (emit calls only)
- The fl-app files listed under subscribe and emit sites, and `crates/fl-app/src/store.rs` (doc example)

**Out of scope**:
- Test files (`tests.rs`, `fl-sync/tests/*`). They may keep raw strings;
  changing them is churn.
- Changing `DataChanged.scopes` from `Vec<String>` to an enum. The type is
  `Serialize`/`Deserialize` and sent over a channel as strings; an enum is a
  larger change.
- SQL table names and sync-state keys (see above).

## Git workflow

- Branch: `advisor/003-scope-constants`
- Commit message style: e.g. `DataChanged: named scopes and DataChanged::touches`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add the constants and the method

In `crates/fl-types/src/lib.rs`, next to `DataChanged`:

```rust
/// The scopes of [`DataChanged`].
pub mod scope {
    /// Issue and PR rows (lists, detail, counts).
    pub const ISSUES: &str = "issues";
    /// PR-only rows (reviews, threads, checks, commits).
    pub const PR: &str = "pr";
    /// Repository rows (pins, stars, metadata).
    pub const REPOS: &str = "repos";
    /// Notification rows.
    pub const INBOX: &str = "inbox";
    /// Sync status and the action queue.
    pub const SYNC: &str = "sync";
    /// The search index.
    pub const SEARCH: &str = "search";
    /// Saved views.
    pub const VIEWS: &str = "views";
}

impl DataChanged {
    /// Whether any of `scopes` changed.
    pub fn touches(&self, scopes: &[&str]) -> bool {
        self.scopes.iter().any(|s| scopes.contains(&s.as_str()))
    }
}
```

Add a unit test in the same file (or the crate's existing test module, if
there is one):

```rust
#[test]
fn touches_matches_any_scope() {
    let ev = DataChanged { scopes: vec!["pr".into(), "sync".into()] };
    assert!(ev.touches(&[scope::ISSUES, scope::PR]));
    assert!(!ev.touches(&[scope::REPOS]));
    assert!(!ev.touches(&[]));
}
```

**Verify**: `cargo test -p fl-types touches_matches_any_scope` → 1 passed.

### Step 2: Use the constants at the emit sites

Replace each string literal inside `emit(&[...])` / `emit_changed(&[...], cx)`
with `scope::NAME` (`use fl_types::scope;`). Example:
`emit(&["issues", "pr", "search"])` → `emit(&[scope::ISSUES, scope::PR, scope::SEARCH])`.
For `fl-sync/src/queue.rs:34-35` the arms return `&'static [&'static str]`;
`&[scope::INBOX, scope::SYNC]` still has that type because the items are consts.

The grep below misses two shapes; change them by hand:
`fl-sync/src/sync.rs:396` (`emit(if changed { &["inbox", "repos", "sync"] } else { &["sync"] })`)
and the match arms in `fl-sync/src/queue.rs:34-35`.

**Verify**: `grep -rnE 'emit(_changed)?\(&?\[?"' crates/fl-sync/src crates/fl-app/src --include=*.rs | grep -v tests` → no output.
**Verify**: `grep -n '"inbox"\|"sync"' crates/fl-sync/src/sync.rs crates/fl-sync/src/queue.rs` → only lines that are not emit scopes (none expected for `"inbox"`; report any you are unsure of).
**Verify**: `cargo test -p fl-sync` → all pass.

### Step 3: Use `touches` at the subscribe sites

Replace each scope check with `ev.touches(&[...])`. Examples:

```rust
// home.rs
if ev.touches(&[scope::ISSUES, scope::PR]) {
// queue.rs
if ev.touches(&[scope::INBOX, scope::ISSUES, scope::PR]) { this.reload(cx); }
if ev.touches(&[scope::VIEWS]) { ... }
// panel.rs: keep the logic, replace only the two `any(...)` calls
let repos = this.view_ref.repo_id().is_some() && ev.touches(&[scope::REPOS]);
if repos || (item && ev.touches(&[scope::ISSUES, scope::PR])) {
```

Keep the extra conditions (`!this.q.is_empty()` in `search.rs`,
`matches!(this.load, Load::Ready)` in `files.rs`) unchanged.

Update the doc example in `store.rs:8-12` to the new idiom.

**Verify**: `grep -rn "ev.scopes" crates/fl-app/src --include=*.rs | grep -v tests` → no output.
**Verify**: `cargo test -p fl-app` → all pass.

### Step 4: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

- New: `touches_matches_any_scope` in `fl-types`.
- Existing reload tests (e.g. `views/home/tests.rs` `reload_on_issues_keeps_the_selection`,
  `views/explore/tests.rs` `a_repos_change_reloads`, `views/repo/tests.rs`
  `a_repos_change_reloads`) prove each subscription still fires.

## Done criteria

- [ ] `cargo test -p fl-types touches_matches_any_scope` → 1 passed
- [ ] `grep -rn "ev.scopes" crates/fl-app/src --include=*.rs | grep -v tests` returns nothing
- [ ] `grep -rnE 'emit(_changed)?\(&?\[?"' crates/fl-sync/src crates/fl-app/src --include=*.rs | grep -v tests` returns nothing
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- A scope string appears at an emit or subscribe site that is not in the
  seven listed. Do not invent a constant; report it.
- The `fl-sync/src/queue.rs:34-35` match does not compile with constants
  (lifetime error). Report the error; do not restructure the function.
- Any reload test fails.

## Maintenance notes

- New scopes: add a const in `fl_types::scope` with a doc line.
- Follow-up for the owner (not the executor): the old HANDOFF (`docs/handoff/archive/2026-12-10.md`) lists the
  scopes `issues`, `repos`, `inbox`, `pr`, `sync`, `search`; `views` is
  missing there. It could point at `fl_types::scope` instead.
- A reviewer should check that no SQL table name was replaced by mistake.
