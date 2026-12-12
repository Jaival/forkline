# Plan 001: fl-app UI tests use one set of helpers from `test_support.rs`

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/test_support.rs crates/fl-app/src/views/queue/tests.rs crates/fl-app/src/views/reading/tests.rs crates/fl-app/src/views/reading/files/tests.rs crates/fl-app/src/palette/tests.rs crates/fl-app/src/appearance/tests.rs crates/fl-app/src/signin/tests.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: tests
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

`crates/fl-app/src/test_support.rs` already has shared UI-test helpers
(`press`, `type_text`, `tabs`, `active`, `start_on`), but six test files
re-define their own copies. The copies have drifted: some `press` copies wait
for background reads (`run_until_parked`), others do not, and nobody can tell
from the name which one a test uses. Every later plan in `plans/` refactors
UI code and relies on these tests, so the helpers must be one set with
explicit names first.

## Current state

Shared helpers, `crates/fl-app/src/test_support.rs`:

```rust
// test_support.rs:94-104
/// Press `key`, draw a frame, and let background reads finish.
pub fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press(key, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
}
```

`type_text` (`:107-115`) has the same shape (input, frame, park, frame).
`tabs` (`:118-120`) and `active::<T>` (`:89-92`) also exist.

Local copies (all private `fn` in the test file):

| File | Helper | Body differs from shared how |
|---|---|---|
| `views/queue/tests.rs:42-47` | `start(cx, dir, sql)` | open_seeded + park + one frame. No shared equivalent. |
| `views/queue/tests.rs:49-54` | `list(cx, handle, ws) -> Entity<ListView>` | same as `active::<ListView>` |
| `views/queue/tests.rs:61-67` | `press` | **no** `run_until_parked`, no 2nd frame |
| `views/queue/tests.rs:73-75` | `tabs` | identical to shared |
| `views/queue/tests.rs:304-311` | `type_text` | parks, but **no** 2nd frame |
| `views/reading/tests.rs:39-44` | `pub(super) start(cx, dir)` | open_seeded(SEED) + park + frame |
| `views/reading/tests.rs:46-51` | `pub(super) list` | same as `active::<ListView>` |
| `views/reading/tests.rs:58-63` | `pub(super) press` | **no** `run_until_parked` |
| `views/reading/files/tests.rs:58-70` | `start(cx, dir)` | builds its own SQL, then the same open+park+frame |
| `views/reading/files/tests.rs:253-261` | `click` | frame, click, frame; **no** park |
| `views/reading/tests.rs:565` | `click` | (read it; compare) |
| `palette/tests.rs:28-36` | `press` | identical to shared |
| `palette/tests.rs:38-46` | `type_text` | identical to shared |
| `palette/tests.rs:56-58` | `tabs` | identical to shared |
| `appearance/tests.rs:17-26` | `click` | click, frame, park, frame |
| `signin/tests.rs:45-53` | `click(id: &'static str)` | frame, click, frame, park; no 2nd frame |

Example of a non-parking copy (`views/queue/tests.rs:61-67`):

```rust
fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press(key, cx);
        window.render_frame(cx);
    })
    .unwrap();
}
```

Tests that call a non-parking `press` may depend on **not** parking (they
check state before a background read finishes). So this plan keeps both
behaviours, under two explicit names. It does not change what any test does.

Conventions: helpers in `test_support.rs` are `pub fn` with a one-line `///`
doc comment saying what they do. Match that. There is no `rustfmt.toml`; the
code uses long lines (up to ~120 chars). Do **not** run `cargo fmt` on the
crate — it would reformat unrelated code. Match the surrounding style by hand.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow tests | `cargo test -p fl-app` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full tests | `cargo test --workspace` | all pass |

Run `cargo test -p fl-app` once **before** any change and note the pass
count. This is the baseline. Every later run must show the same count.

## Scope

**In scope** (the only files you should modify):
- `crates/fl-app/src/test_support.rs`
- `crates/fl-app/src/views/queue/tests.rs`
- `crates/fl-app/src/views/reading/tests.rs`
- `crates/fl-app/src/views/reading/files/tests.rs`
- `crates/fl-app/src/palette/tests.rs`
- `crates/fl-app/src/appearance/tests.rs`
- `crates/fl-app/src/signin/tests.rs`

**Out of scope**:
- Any non-test source file. This plan changes tests only.
- The `SEED` SQL constants. They differ per file on purpose (different rows).
- The ~120 `let dir = tempfile::tempdir().unwrap();` lines. Moving the
  `TempDir` into the helpers touches every test; deferred.
- Helpers that exist in one file only (`queue_of`, `panes`, `selected`,
  `focus_of`, `labels`, ...). They are not duplicates.

## Git workflow

- Branch: `advisor/001-shared-ui-test-helpers`
- Commit message style (from `git log`): short sentence, capitalised, no
  prefix, e.g. `Sidebar: labelled navigation by default; Ctrl+B collapses to the rail`.
  Use e.g. `Tests: one set of UI helpers in test_support`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add the missing shared helpers

In `crates/fl-app/src/test_support.rs`, add:

1. `start(cx, dir, sql) -> (AnyWindowHandle, Entity<Workspace>)`:
   `open_seeded`, `cx.run_until_parked()`, one `render_frame`. Same body as
   `views/queue/tests.rs:42-47`.
2. `press_now(cx, handle, key)`: press + one frame, **no** park. Same body as
   `views/queue/tests.rs:61-67`. Doc: `/// Press `key` and draw a frame; background reads stay pending.`
3. `click(cx, handle, id: impl Into<gpui_kit::ElementId>)`: click, frame,
   park, frame (body of `appearance/tests.rs:17-26`).
4. `click_now(cx, handle, id: impl Into<gpui_kit::ElementId>)`: frame, click,
   frame, no park (body of `views/reading/files/tests.rs:253-261`).

Do not change the existing `press`, `type_text`, `tabs` or `active`.

**Verify**: `cargo test -p fl-app` → same pass count as the baseline (unused
new functions are fine in `cfg(test)` code; if clippy flags dead code, go on —
step 2 uses them).

### Step 2: Replace identical copies

These copies are identical to a shared helper. Delete each local copy and
import the shared one (`use crate::test_support::{...}`):

- `palette/tests.rs`: `press`, `type_text`, `tabs`.
- `views/queue/tests.rs`: `tabs`; `list` → `active::<ListView>`.
- `views/reading/tests.rs`: `list` → `active::<ListView>` (it is
  `pub(super)`; check `views/reading/files/tests.rs` for callers with
  `grep -n "super::tests::list\|tests::{" crates/fl-app/src/views/reading/files/tests.rs`
  and update them too).
- `views/queue/tests.rs`: `start` → `test_support::start`.
- `views/reading/tests.rs`: make `start(cx, dir)` a one-line wrapper:
  `test_support::start(cx, dir, SEED)`, or replace its callers; keep the
  signature if `files/tests.rs` calls it.

**Verify**: `cargo test -p fl-app` → same pass count as the baseline.

### Step 3: Replace drifted copies with the explicit-name helper

Map each drifted copy to the shared helper with the **same behaviour**:

- `views/queue/tests.rs` `press` (no park) → rename every call to
  `press_now`, delete the local fn.
- `views/reading/tests.rs` `press` (no park) → `press_now`. It is
  `pub(super)`: update callers in `views/reading/files/tests.rs` too.
- `views/reading/files/tests.rs` `click` (no park) → `click_now`.
- `appearance/tests.rs` `click` → shared `click`.
- `views/queue/tests.rs` `type_text` (park, no 2nd frame) → shared
  `type_text`. This adds one extra frame after parking. A frame draws only.
  If any queue test fails, STOP (see STOP conditions).
- `signin/tests.rs` `click` (frame, click, frame, park) and
  `views/reading/tests.rs:565` `click`: compare each body to `click` and
  `click_now`. Replace only when one matches exactly, or differs only by a
  leading `render_frame` call. Otherwise leave it and note it in your report.

**Verify**: `cargo test -p fl-app` → same pass count as the baseline.
**Verify**: `grep -rn "^fn press\|^pub(super) fn press\|^fn tabs\|^fn type_text" crates/fl-app/src` → no output.

### Step 4: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

No new tests: this plan moves test helpers. The baseline pass count from
`cargo test -p fl-app` is the safety net. It must not change.

## Done criteria

- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0, same fl-app test count as the baseline
- [ ] `grep -rn "^fn press\|^pub(super) fn press\|^fn tabs\|^fn type_text" crates/fl-app/src` returns nothing
- [ ] `test_support.rs` has `start`, `press_now`, `click`, `click_now`
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- A test fails after you swap a helper. Do not "fix" the test. Revert that
  swap, keep the local copy, and report which test and which helper.
- A local helper body matches neither the parking nor the non-parking shared
  helper. Leave it and report it.
- The fl-app test count changes (a test was lost or doubled).

## Maintenance notes

- Rule for new tests: use `press` / `click` / `type_text` when the test
  checks state after background reads. Use `press_now` / `click_now` only to
  check state before reads finish.
- Deferred: let `start_on` / `start` own the `TempDir`, to remove ~120
  `tempdir()` lines. It touches every UI test; do it as its own change.
