# Plan 010: Three small backend de-duplications (fake-data clock, fl-db test setup, REST paging)

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-fake/src crates/fl-db/tests crates/fl-sync/src/sync.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P3
- **Effort**: S
- **Risk**: LOW
- **Depends on**: plans/008-settings-save-helper.md (008 adds a test to `fl-db/tests/schema.rs` that calls `fresh()`; part B moves `fresh()`. Run 008 first.)
- **Category**: tech-debt
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

Three small copies in the backend crates. Each part is independent; do them
in order, one commit each.

- **A.** The fake-data generator defines its clock `NOW` three times. Change
  one and the fake repos, PRs and issues disagree on "now", which breaks the
  fixture data the bench depends on.
- **B.** Six fl-db integration test files each define the same temp-DB setup.
- **C.** fl-sync's REST page loop is written twice, and the notifications
  page cap is an unnamed `3`.

## Current state

### A. fl-fake clock

```rust
// crates/fl-fake/src/main.rs:15, crates/fl-fake/src/pr.rs:7, crates/fl-fake/src/repo.rs:7
const NOW: i64 = 1_798_000_000;
```

`main.rs` calls `repo::seed(&tx)?` (`:62`), `pr::seed(&tx)?` (`:64`) and
`explore::seed(&tx, NOW)?` (`:65`). The pattern to follow is
`crates/fl-fake/src/explore.rs:13`:
`pub fn seed(tx: &Transaction<'_>, now: i64) -> rusqlite::Result<()>`.
`pr::seed` is `pub fn seed(tx: &Transaction<'_>) -> Result<()>` (`pr.rs:39`);
`repo::seed` is the same shape (`repo.rs:13`). Uses of `NOW` inside them:
`pr.rs:114, 131, 132, 152, 191, 208`; `repo.rs:44, 52, 63`.

### B. fl-db test setup

Each of `crates/fl-db/tests/{explore,pr,queue,repo,schema,views}.rs` opens a
temp database the same way:

```rust
// queue.rs:4-8 and schema.rs:5-9
fn fresh() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    (dir, db)
}
```

`explore.rs:4`, `pr.rs:4`, `repo.rs:4` have `fn seeded()` that starts with
the same two lines and then runs a file-specific seed. `views.rs:6-7`
inlines the two lines in its test. `schema.rs:13` has another
`tempdir()` (read it; it may open the same file twice on purpose — if so,
leave it). The pattern for shared test code already exists in
`crates/fl-sync/tests/common/mod.rs` (each test file has `mod common;`).

### C. fl-sync REST paging

```rust
// crates/fl-sync/src/sync.rs:88-94 (list_cached)
if resp.status != 304 {
    for _ in 0..MAX_PAGES {
        items.extend(resp.body.as_array().cloned().unwrap_or_default());
        let Some(next) = resp.next_link() else { break };
        resp = gh.rest(token, Method::GET, &next, None, &[]).await?;
    }
}
// crates/fl-sync/src/sync.rs:377-383 (notifications)
if resp.status != 304 {
    for _ in 0..3 {
        threads.extend(resp.body.as_array().cloned().unwrap_or_default());
        let Some(url) = resp.next_link() else { break };
        resp = gh.rest(token, Method::GET, &url, None, &[]).await?;
    }
}
```

`MAX_PAGES` is `pub const MAX_PAGES: usize = 30;` (`sync.rs:30`). The
response type is `Resp` in `crates/fl-sync/src/github.rs:26` (`status`,
`body`, `header()`, `next_link()`). `list_cached` reads `resp.status == 304`
**after** the loop (`sync.rs:96`); since only the first response can be a
304, that equals checking it before the loop.

Do **not** change the notifications cap value: 3 pages × 50 = 150
notifications per poll, a deliberate small poll. Only name it.

Conventions: no `rustfmt.toml`; do **not** run `cargo fmt`. One `///` doc
line per new item.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| A | `cargo build -p fl-fake` | exit 0 |
| B | `cargo test -p fl-db` | all pass |
| C | `cargo test -p fl-sync` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

Note the fl-db and fl-sync test counts before you start.

## Scope

**In scope**:
- `crates/fl-fake/src/main.rs`, `pr.rs`, `repo.rs`
- `crates/fl-db/tests/*.rs` and `crates/fl-db/tests/common/mod.rs` (create)
- `crates/fl-sync/src/sync.rs` (the two loops and one new const only)

**Out of scope**:
- The explore-stars request (`sync.rs:296-340`): one page only, state saved
  in the same transaction as the data. Not a copy.
- The git test runners in `fl-fake/src/git.rs`, `fl-git/tests/git.rs`,
  `fl-app/src/views/reading/files/tests.rs`: sharing them needs a new crate
  for ~45 lines. Not worth it.
- `fl-sync/tests/*` mock mounts.

## Git workflow

- Branch: `advisor/010-backend-small-dedups`
- One commit per part, e.g. `fl-fake: one clock, passed to each seed`,
  `fl-db tests: one fresh() in tests/common`, `Sync: one REST page loop; name the notifications cap`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step A: one clock in fl-fake

1. Change `pr::seed` and `repo::seed` to take `now: i64` (like `explore::seed`).
2. Replace `NOW` with `now` inside them; delete their `const NOW`.
3. In `main.rs` pass `NOW`: `repo::seed(&tx, NOW)?`, `pr::seed(&tx, NOW)?`.
   Keep `const NOW` in `main.rs` only.

**Verify**: `grep -n "const NOW" crates/fl-fake/src/*.rs` → only `main.rs`.
**Verify**: `cargo build -p fl-fake` → exit 0.

### Step B: one `fresh()` in fl-db tests

> Done in G5 step 2 (`68343e7`, PR #27): `crates/fl-db/tests/common/mod.rs`
> exists. Skip this step.

1. Create `crates/fl-db/tests/common/mod.rs`:
   ```rust
   //! Setup shared by the fl-db integration tests.

   use fl_db::Db;

   /// An empty, migrated database in a temp directory. Keep the directory alive.
   pub fn fresh() -> (tempfile::TempDir, Db) {
       let dir = tempfile::tempdir().unwrap();
       let db = Db::open(&dir.path().join("t.db")).unwrap();
       (dir, db)
   }
   ```
2. In each of the six files add `mod common;`. Delete local `fresh()` and use
   `common::fresh()`. In `seeded()` replace the first two lines with
   `let (dir, db) = common::fresh();`. In `views.rs` replace the two inline lines.
3. Leave `schema.rs:13` if it does something different (see Current state).

**Verify**: `grep -rn "fn fresh" crates/fl-db/tests` → only `common/mod.rs`.
**Verify**: `cargo test -p fl-db` → same count as before.

### Step C: one REST page loop in fl-sync

1. Add near `MAX_PAGES`:
   ```rust
   /// Notification pages per poll (50 each).
   const NOTIFICATION_PAGES: usize = 3;
   ```
2. Add:
   ```rust
   /// The items of `resp` and of the next pages from its Link header, at most `max` pages in all.
   async fn all_pages(gh: &Github, token: &str, mut resp: Resp, max: usize) -> Result<Vec<Value>> {
       let mut items = Vec::new();
       for _ in 0..max {
           items.extend(resp.body.as_array().cloned().unwrap_or_default());
           let Some(next) = resp.next_link() else { break };
           resp = gh.rest(token, Method::GET, &next, None, &[]).await?;
       }
       Ok(items)
   }
   ```
   (Import `Resp` from `crate::github` if needed; use the crate's `Result`.)
3. `list_cached`: compute `let not_modified = resp.status == 304;` right
   after the first request, then
   `let items = if not_modified { Vec::new() } else { all_pages(gh, token, resp, MAX_PAGES).await? };`.
   Keep the `etag` read before `resp` is moved.
4. `notifications`: read the headers into `next` first (already the case),
   then `let threads = if resp.status == 304 { Vec::new() } else { all_pages(gh, token, resp, NOTIFICATION_PAGES).await? };`.

**Verify**: `grep -n "next_link()" crates/fl-sync/src/sync.rs` → only inside `all_pages` (plus any other site you did not touch — list them in your report).
**Verify**: `cargo test -p fl-sync` → same count as before.

### Step D: full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

No new tests. fl-sync tests in `crates/fl-sync/tests/sync.rs` cover 304
handling, paging and notifications; fl-db test counts must not change.
For part A, `cargo build -p fl-fake` is the check (the generator has no tests).

## Done criteria

- [ ] `grep -n "const NOW" crates/fl-fake/src/*.rs` → only `main.rs`
- [ ] `grep -rn "fn fresh" crates/fl-db/tests` → only `common/mod.rs`
- [ ] `grep -n "0\.\.3" crates/fl-sync/src/sync.rs` → nothing
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0, fl-db and fl-sync counts unchanged
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- `clippy -D warnings` flags `common::fresh` as dead code in a test file
  that does not call it. Every one of the six files should call it; if one
  does not, do not add `#[allow]` — report it.
- A fl-sync 304 test fails after step C (the 304 check moved). Report.
- `pr::seed` or `repo::seed` is called from anywhere besides `main.rs`.

## Maintenance notes

- New fl-db test files: `mod common;` and `common::fresh()`.
- New REST list endpoints: use `all_pages` with a named page cap.
