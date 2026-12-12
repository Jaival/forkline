# Plan 004: The Files tab drops out-of-date thread reads

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/views/reading/files.rs crates/fl-app/src/views/reading/files/tests.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: bug
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

In a PR's Files tab, review threads are re-read from SQLite on every `pr`
data-changed event (a sync, a reply, a resolve). Each re-read runs on a
background thread and applies its result when it finishes. Two quick events
start two reads, and nothing stops the older read from landing **after** the
newer one. Then the rail shows out-of-date threads (e.g. a thread you just
resolved shows as open) until the next sync. Every other background read in
the app uses a `generation` counter to drop stale results; this one does not.

## Current state

`crates/fl-app/src/views/reading/files.rs`:

```rust
// files.rs:100-104 — the trigger
let store = cx.subscribe(&Store::global(cx), |this: &mut Self, _, ev: &DataChanged, cx| {
    if matches!(this.load, Load::Ready) && ev.scopes.iter().any(|s| s == "pr") {
        this.reload_threads(cx);
    }
});
```

```rust
// files.rs:185-206 — no stale check
fn reload_threads(&mut self, cx: &mut Context<Self>) {
    let pr_id = self.pr_id;
    let task = Store::global(cx)
        .read(cx)
        .read(cx, move |c| pr::threads(c, pr_id, PageReq { offset: 0, limit: THREAD_LIMIT }));
    cx.spawn(async move |this, cx| {
        let Ok(page) = task.await else { return };
        let _ = this.update(cx, |this, cx| {
            let old: Vec<i64> = this.threads.iter().map(|t| t.id).collect();
            let mut threads = page.items;
            threads.sort_by_key(|t| { /* keep card order */ });
            this.threads = threads;
            this.more_threads = page.next.is_some();
            cx.notify();
        });
    })
    .detach();
}
```

The pattern to copy, `crates/fl-app/src/views/reading.rs:214-224`:

```rust
self.generation += 1;
let generation = self.generation;
let task = Store::global(cx).read(cx).read(cx, move |c| read_detail(c, id, is_pr));
cx.spawn(async move |this, cx| {
    let detail = task.await;
    let _ = this.update(cx, |this, cx| {
        if this.generation != generation {
            return;
        }
```

`struct FilesTab` is at `files.rs:62-89`; each field has a `///` doc line
where its meaning is not obvious. Tests live in
`crates/fl-app/src/views/reading/files/tests.rs` (a child module, so it can
call private methods of `FilesTab`). There is no `rustfmt.toml`; do **not**
run `cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-app views::reading::files` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-app/src/views/reading/files.rs`
- `crates/fl-app/src/views/reading/files/tests.rs`

**Out of scope**:
- `start_load` in `files.rs` (the first load): it runs once per tab.
- The data-changed subscription idiom (plan 003 changes it; if plan 003
  landed first, the check reads `ev.touches(&[scope::PR])` — that is fine).

## Git workflow

- Branch: `advisor/004-files-thread-reload-guard`
- Commit message style: e.g. `Files tab: drop stale thread reloads`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add the guard

1. Add a field to `FilesTab`:
   ```rust
   /// Bumped per thread reload; a read that finishes after a newer one is dropped.
   threads_generation: u32,
   ```
   and initialise it to `0` in `FilesTab::new`.
2. In `reload_threads`: bump it, capture it, and return early in the update
   closure when it changed — exactly the `reading.rs:214-224` shape:
   ```rust
   self.threads_generation += 1;
   let generation = self.threads_generation;
   // ...
   let _ = this.update(cx, |this, cx| {
       if this.threads_generation != generation {
           return;
       }
       // existing body
   ```

**Verify**: `cargo test -p fl-app views::reading::files` → all pass.

### Step 2: Add a test

In `files/tests.rs`, add a test that runs two reloads back to back with a
change in between and checks the rail shows the newer state. Model it on the
existing `resolve_then_unresolve_a_thread` test (it uses `start`,
`open_files`, `ready` and `thread`). Shape:

```rust
#[gpui_kit::test]
fn the_newest_thread_reload_wins(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, tab) = open_files(cx, handle, &ws);
    // first reload sees the thread open
    tab.update(cx, |tab, cx| tab.reload_threads(cx));
    // the thread is resolved, then a second reload starts
    cx.update(|cx| {
        crate::store::Store::global(cx).read(cx).db()
            .write(|c| c.execute_batch("UPDATE review_threads SET is_resolved = 1 WHERE id = 1")).unwrap();
    });
    tab.update(cx, |tab, cx| tab.reload_threads(cx));
    cx.run_until_parked();
    assert!(thread(cx, &tab).0, "the rail shows the resolved state");
}
```

Use the real helper names from the file. `thread(cx, &tab)` returns
`(bool, usize)`; read its body to confirm the `bool` is "resolved"; if it is
not, assert on the right field. Note: the GPUI test scheduler may run both
reads in order, so this test can pass without the fix. It guards the
behaviour; the guard itself is checked in review.

**Verify**: `cargo test -p fl-app the_newest_thread_reload_wins` → 1 passed.

### Step 3: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

- New: `the_newest_thread_reload_wins` (above).
- Existing: all tests in `files/tests.rs` (threads, reply, resolve) pass.

## Done criteria

- [ ] `grep -n "threads_generation" crates/fl-app/src/views/reading/files.rs` shows the field, its init, the bump and the check (4+ lines)
- [ ] `cargo test -p fl-app the_newest_thread_reload_wins` → 1 passed
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- `reload_threads` is called from somewhere other than the subscription and
  tests (`grep -rn reload_threads crates/fl-app/src`). A caller that needs
  the old behaviour would change the design; report it.
- The test cannot reach `reload_threads` (privacy error). Report; do not
  make the method `pub`.

## Maintenance notes

- Any new background read in this file that can be started twice needs the
  same guard. Plan 005 touches this file's reply / composer code but not
  this method.
