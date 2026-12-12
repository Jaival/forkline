# Plan 002: Queue shows read failures and uses the shared list helpers

> **Rejected (2026-12-10):** folded into G5 step 4
> (`docs/design/g5-reuse-plan.md`) as its first commit. Do not run this plan
> on its own; use it as the spec for that commit.

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/views/queue.rs crates/fl-app/src/views/queue/tests.rs crates/fl-app/src/views/rows.rs crates/fl-app/src/views/mod.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: plans/001-shared-ui-test-helpers.md
- **Category**: tech-debt (with a small bug fix)
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

The queue lists (Inbox, Pulls, Issues, Reviews) are built in
`views/queue.rs`. The other lists (Repositories, Starred, Explore, Search,
Home) share `views/rows.rs` and `views/mod.rs`. Queue copies three things
from those shared files instead of calling them. One copy has a bug: when the
SQLite read fails, Queue shows "Nothing here", so a broken database looks
like an empty inbox. Every other list shows a "Could not read ..." message.
After this plan, Queue reports failures like the other lists and calls the
shared `step`, `empty` and `LOAD_AHEAD`.

## Current state

Files:
- `crates/fl-app/src/views/queue.rs` — the queue list (grouped rows, filter, counts).
- `crates/fl-app/src/views/rows.rs` — paged rows for the flat lists; has `failed`.
- `crates/fl-app/src/views/mod.rs` — `step()` and `empty()` helpers.

**1. Failures are dropped.** `queue.rs:141-145` (`Queue::new`):

```rust
let db = Store::global(cx).read(cx).db().clone();
let snap = db.read(|c| snapshot(c, &query, "", 1)).ok();
```

and later (`queue.rs:~186-192`): `if let Some(snap) = snap { this.rows = snap.rows; ... }`.
`reload` (`queue.rs:440-461`), `change_filter` (`queue.rs:~320-347`) and
`load_more` (`queue.rs:408-437`) all do `if let Ok(page) = ...` and ignore
`Err`. Rows, for comparison (`rows.rs:165-173`):

```rust
match result {
    Ok((items, next)) => { /* ... */ rows.failed = false; }
    Err(_) => rows.failed = true,
}
```

and a view renders the failure (`repos.rs:221-223`):

```rust
let body = if self.rows.items.is_empty() {
    let text = if self.rows.failed {
        "Could not read the local repository cache."
```

**2. Empty state is copied.** `queue.rs:813-821`:

```rust
let body = if self.rows.is_empty() {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_color(p.text_muted)
        .child("Nothing here")
        .into_any_element()
```

is the body of `views/mod.rs:134-144` `fn empty(text: &'static str, cx: &Context<V>) -> AnyElement`.

**3. `step` is copied.** `queue.rs:221-226`:

```rust
fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
    let Some(last) = self.rows.len().checked_sub(1) else { return };
    let ix = match self.selected {
        None => 0,
        Some(ix) => ix.saturating_add_signed(step).min(last),
    };
    self.select(Some(ix), cx);
```

`views/mod.rs:46-52` `pub(super) fn step(selected, len, step) -> Option<usize>`
computes the same thing (returns `None` when `len == 0`).

**4. `LOAD_AHEAD` is copied.** `queue.rs:38` and `rows.rs:30` both define
`const LOAD_AHEAD: usize = 20;`.

Conventions: test-only accessors use `#[cfg(test)] pub(super) fn ...`, see
`repos.rs` `names()`. Error text style: "Could not read the local <thing> cache."
There is no `rustfmt.toml`; do **not** run `cargo fmt`. Match the
surrounding style by hand.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow tests | `cargo test -p fl-app views::queue` | all pass |
| All fl-app tests | `cargo test -p fl-app` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full tests | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-app/src/views/queue.rs`
- `crates/fl-app/src/views/queue/tests.rs`
- `crates/fl-app/src/views/rows.rs` (only to make `LOAD_AHEAD` `pub(super)`)

**Out of scope**:
- Moving Queue onto `Rows<T>`. Queue has string row keys (`Rows.key` is
  `fn(&T) -> i64`), group headers in a variable-height `v_virtual_list`
  (Rows uses `uniform_list`), group counts, and a different keep-selection
  rule. That is a larger redesign; see Maintenance notes.
- The keep-selection rule in `Queue::apply` (`queue.rs:470-477`). Queue
  passes the selection to the neighbour row on purpose (triage). Do not change it.
- `read_counts` (`queue.rs:~350-370`): a failed counts read leaves
  `counts_ready` false, so no numbers show. That is fine.

## Git workflow

- Branch: `advisor/002-queue-shared-list-helpers`
- Commit message style: e.g. `Queue: show read failures; use the shared step and empty`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Share `LOAD_AHEAD`

In `rows.rs:30` make it `pub(super) const LOAD_AHEAD`. In `queue.rs`,
delete the local const (line 38) and `use super::rows::LOAD_AHEAD;`.

**Verify**: `cargo test -p fl-app views::queue` → all pass.

### Step 2: Use `super::step` in `move_selection`

Replace the first lines of `move_selection` with:

```rust
let Some(ix) = super::step(self.selected, self.rows.len(), step) else { return };
```

Keep the `self.select(Some(ix), cx);` and the scroll code after it.

**Verify**: `cargo test -p fl-app views::queue` → all pass.

### Step 3: Add a `failed` flag

1. Add a field `failed: bool` to `struct Queue` (with a `///` doc: `/// The last read of rows failed.`), initialised `false`.
2. In `Queue::new`: keep the sync read, but handle `Err`:
   `match db.read(|c| snapshot(...)) { Ok(snap) => Some(snap), Err(_) => { failed = true; None } }`
   (any equivalent shape is fine) and set `this.failed`.
3. In `reload`, `change_filter` and `load_more`: on `Ok` set
   `this.failed = false`; on `Err` set `this.failed = true` and `cx.notify()`.
   Keep the existing rows on `Err` (do not clear them). Keep
   `this.loading = false` where it is today.
4. Add `#[cfg(test)] pub(super) fn failed(&self) -> bool { self.failed }`.

**Verify**: `cargo test -p fl-app views::queue` → all pass.

### Step 4: Render the failure with the shared `empty`

Replace the inlined empty body (`queue.rs:813-821`) with:

```rust
let body = if self.rows.is_empty() {
    super::empty(if self.failed { "Could not read the local cache." } else { "Nothing here" }, cx)
```

`empty` takes `&'static str`; both strings are literals, so this compiles.

**Verify**: `cargo test -p fl-app views::queue` → all pass.

### Step 5: Add the regression test

In `views/queue/tests.rs`, add a test (pattern: any existing
`#[gpui_kit::test]` test in that file that uses `start` and `write`):

```rust
#[gpui_kit::test]
fn a_failed_read_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), "");
    let queue = queue_of(cx, handle, &ws);
    assert!(!cx.read(|cx| queue.read(cx).failed()));
    // A table the queue reads is gone: the reload fails.
    crate::test_support::write(cx, "DROP TABLE notifications;", &["inbox"]);
    assert!(cx.read(|cx| queue.read(cx).failed()));
}
```

Adjust names to what plan 001 left in the file (`start` may now come from
`test_support`). The default tab must be a queue (the existing helper
`queue_of` downcasts the active view to `ListView`; if it panics, the
default tab is not a queue — STOP).

**Verify**: `cargo test -p fl-app a_failed_read_says_so` → 1 passed.

### Step 6: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

- New: `a_failed_read_says_so` in `views/queue/tests.rs` (above).
- Existing queue tests cover `move_selection` (`j`/`k`), paging and filters;
  they must pass unchanged.

## Done criteria

- [ ] `grep -n "const LOAD_AHEAD" crates/fl-app/src/views/queue.rs` returns nothing
- [ ] `grep -n "\"Nothing here\"" crates/fl-app/src/views/queue.rs` shows only the `super::empty(...)` call
- [ ] `grep -n "saturating_add_signed" crates/fl-app/src/views/queue.rs` returns nothing
- [ ] `cargo test -p fl-app a_failed_read_says_so` → 1 passed
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- `DROP TABLE notifications` makes the workspace panic or the test hang
  (another view may `unwrap` that read). Report which code panicked; do not
  remove the `unwrap` yourself.
- An existing queue test fails after step 2 (that would mean `step` differs
  from the old code in a case the plan missed).
- The fix seems to need changes to `Queue::apply` or the selection rule.

## Maintenance notes

- Deferred: moving Queue onto `Rows<T>` removes ~80 more lines (the paging
  loop and generation guard in `load_more` / `reload`). It needs: a generic
  key type in `Rows` (Queue keys are `String`), a hook for group counts, a
  variable-height list, and a chosen keep-selection rule (Rows drops the
  selection when the row leaves; Queue moves it to the neighbour). Decide the
  selection rule first; it is user-visible.
- Reviewers: check that `Err` keeps the old rows and only sets the flag.
