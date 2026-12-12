# Plan 005: Reading-pane boxes share one text-box builder and one return-focus rule

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/views/reading.rs crates/fl-app/src/views/reading/action_bar.rs crates/fl-app/src/views/reading/files.rs crates/fl-app/src/views/reading/pickers.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P2
- **Effort**: M
- **Risk**: MED (focus behaviour is user-visible; tests cover it)
- **Depends on**: plans/001-shared-ui-test-helpers.md
- **Category**: tech-debt
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

The reading pane opens four kinds of input: the item reply box (`R`), the
thread reply box and the inline comment box in the Files tab, and the
label / assignee picker. Each one copies the same two pieces of code: build an
auto-growing textarea, and remember which element had focus so focus goes
back there on close. The copies already differ in how they restore focus,
and a fifth box would copy them again. After this plan there is one builder
and one `ReturnFocus` type with the rule written down once.

## Current state

All four live under `crates/fl-app/src/views/reading/`. `reading.rs` is the
parent module; `action_bar.rs`, `files.rs`, `pickers.rs` are its child
modules, so a private item in `reading.rs` is visible to all of them.

**Save focus on open** — the same 3 lines in 4 places:

```rust
// action_bar.rs:173-175, files.rs:228-230, files.rs:280-282, pickers.rs:94-96
if self.return_focus.is_none() {
    self.return_focus = window.focused(cx);
}
```

**Restore focus on close** — two variants:

```rust
// action_bar.rs:219-225 (ReadingPane::close_reply): falls back to the pane
let focus = self.return_focus.take().unwrap_or_else(|| self.focus.clone());
window.focus(&focus, cx);

// pickers.rs:120-129 (ReadingPane::close_picker): same fallback, but only when no reply box is open
if self.reply.is_none() {
    let focus = self.return_focus.take().unwrap_or_else(|| self.focus.clone());
    window.focus(&focus, cx);
}

// files.rs:250-257 (FilesTab::close_reply) and files.rs:305-312 (close_composer): no fallback
if let Some(focus) = self.return_focus.take() {
    window.focus(&focus, cx);
}
```

The difference is not a bug: `FilesTab` has no focus handle of its own (it
has no `focus` field), so it has nothing to fall back to. The shared type
must keep both behaviours.

**Build the textarea** — 3 copies:

```rust
// action_bar.rs:153-157 (placeholder "Reply", rows 3..12)
// files.rs:213-217 (placeholder "Reply", rows 2..8)
// files.rs:265-269 (placeholder "Leave a comment", rows 2..10)
let state = cx.new(|cx| {
    let mut state = TextareaState::new(window, cx).placeholder("Reply");
    state.set_auto_grow(3, 12, cx);
    state
});
```

Each is followed by a `cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| ...)`
whose `PressEnter { secondary: true }` arm calls a different method. Leave
the subscriptions at the call sites.

Fields: `ReadingPane.return_focus: Option<FocusHandle>` (`reading.rs:125`,
initialised `:161`, reset to `None` on item switch `:199`);
`FilesTab.return_focus: Option<FocusHandle>` (`files.rs:79`, init `:118`).

Conventions: one `///` doc line per item. No `rustfmt.toml`; do **not** run
`cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-app views::reading` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

Run `cargo test -p fl-app views::reading` first and note the pass count.

## Scope

**In scope**:
- `crates/fl-app/src/views/reading.rs`
- `crates/fl-app/src/views/reading/action_bar.rs`
- `crates/fl-app/src/views/reading/files.rs`
- `crates/fl-app/src/views/reading/pickers.rs`

**Out of scope**:
- `files.rs` `reload_threads` (plan 004).
- The picker's search input (`pickers.rs`, an `InputState`, not a textarea).
- Any change to which element gets focus. Behaviour must stay identical.
- Test files: none should need to change. If one does, STOP.

## Git workflow

- Branch: `advisor/005-reading-text-box-return-focus`
- Commit message style: e.g. `Reading pane: one text-box builder and ReturnFocus`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add `ReturnFocus` and `text_box` in `reading.rs`

Add near the top of `reading.rs` (private items; child modules can use them
as `super::ReturnFocus` / `super::text_box`):

```rust
/// Where focus goes back when a box or picker closes.
#[derive(Default)]
struct ReturnFocus(Option<FocusHandle>);

impl ReturnFocus {
    /// Remember the focused element, unless one is remembered already.
    fn save(&mut self, window: &Window, cx: &App) {
        if self.0.is_none() {
            self.0 = window.focused(cx);
        }
    }

    /// Focus the remembered element, else `fallback`, and forget it.
    fn restore(&mut self, fallback: Option<&FocusHandle>, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.0.take().or_else(|| fallback.cloned()) {
            window.focus(&focus, cx);
        }
    }

    /// Forget the remembered element.
    fn clear(&mut self) {
        self.0 = None;
    }
}

/// A textarea that grows from `min` to `max` rows.
fn text_box<V: 'static>(placeholder: &'static str, min: usize, max: usize, window: &mut Window, cx: &mut Context<V>) -> Entity<TextareaState> {
    cx.new(|cx| {
        let mut state = TextareaState::new(window, cx).placeholder(placeholder);
        state.set_auto_grow(min, max, cx);
        state
    })
}
```

Fix the parameter types to what the compiler wants (`window.focused` and
`set_auto_grow` signatures come from gpui-kit; the current call sites show
the right types). Imports: add what is missing.

**Verify**: `cargo build -p fl-app` → exit 0 (warnings about unused items are expected until step 2).

### Step 2: Use them in `ReadingPane` (action_bar.rs, pickers.rs, reading.rs)

1. Change `ReadingPane.return_focus` to `ReturnFocus` (init `ReturnFocus::default()`;
   the reset at `reading.rs:199` becomes `self.return_focus.clear();`).
2. `action_bar.rs` `reply`: use `super::text_box("Reply", 3, 12, window, cx)`
   and `self.return_focus.save(window, cx)`.
3. `action_bar.rs` `close_reply`: `self.return_focus.restore(Some(&self.focus), window, cx);`
   (clone `self.focus` first if the borrow checker objects).
4. `pickers.rs` open: `self.return_focus.save(window, cx)`.
5. `pickers.rs` `close_picker`: keep the `if self.reply.is_none()` check;
   inside it call `restore(Some(&focus), ...)`.

**Verify**: `cargo test -p fl-app views::reading` → same pass count as before.

### Step 3: Use them in `FilesTab` (files.rs)

1. Change `FilesTab.return_focus` to `super::ReturnFocus` (init default).
2. `open_reply` / `open_composer`: `super::text_box("Reply", 2, 8, ...)` and
   `super::text_box("Leave a comment", 2, 10, ...)`; `self.return_focus.save(window, cx)`.
3. `close_reply` / `close_composer`: `self.return_focus.restore(None, window, cx);`
   — `None` keeps today's no-fallback behaviour.

**Verify**: `cargo test -p fl-app views::reading` → same pass count as before.
**Verify**: `grep -n "return_focus.is_none()\|return_focus.take()" crates/fl-app/src/views/reading.rs crates/fl-app/src/views/reading/*.rs` → no output.
**Verify**: `grep -n "TextareaState::new" crates/fl-app/src/views/reading.rs crates/fl-app/src/views/reading/*.rs` → exactly one line (inside `text_box`).

### Step 4: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

No new tests: behaviour does not change. Existing tests cover it, e.g.
`files/tests.rs` `escape_cancels_a_thread_reply`,
`escape_cancels_the_box_and_remove_drops_a_draft`, and the reply / picker
tests in `views/reading/tests.rs`. Same pass count = done.

## Done criteria

- [ ] `grep -n "TextareaState::new" crates/fl-app/src/views/reading.rs crates/fl-app/src/views/reading/*.rs` → 1 line
- [ ] `grep -n "return_focus.is_none()\|return_focus.take()" crates/fl-app/src/views/reading.rs crates/fl-app/src/views/reading/*.rs` → nothing
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0, `views::reading` pass count unchanged
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- A focus test fails. Do not change the test. Compare the failing path with
  the "Restore focus on close" variants above and report which one changed.
- The borrow checker forces a restructure larger than a `clone()` of a
  `FocusHandle`. Report the error.
- You find a fifth place that saves `return_focus`. Include it only if it
  matches one of the two variants exactly; otherwise report it.

## Maintenance notes

- A new box in the reading pane: call `text_box`, `return_focus.save` on
  open and `return_focus.restore(fallback)` on close. Pass the view's own
  focus handle as the fallback when the view has one.
- Reviewers: check each `restore` call passes the same fallback as the
  code it replaced (`Some(&self.focus)` in `ReadingPane`, `None` in `FilesTab`).
