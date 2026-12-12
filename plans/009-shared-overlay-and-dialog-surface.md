# Plan 009: Overlays and dialogs share one backdrop base and one surface style

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/workspace.rs crates/fl-app/src/palette.rs crates/fl-app/src/signin.rs crates/fl-app/src/appearance.rs crates/fl-app/src/main.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P3
- **Effort**: S
- **Risk**: LOW-MED (overlay clicks and z-order; tests cover open/close)
- **Depends on**: plans/008-settings-save-helper.md (both edit `workspace.rs` and `appearance.rs`; run 008 first to avoid conflicts)
- **Category**: tech-debt
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

The command palette, the sign-in dialog and the Appearance dialog each draw a
full-window backdrop and a floating box. The backdrop base (5 calls) and the
box surface (5 calls) are copied in each. Their **behaviour** differs on
purpose — the palette closes on an outside click, sign-in is modal with a
dimmed backdrop, Appearance is modal without dimming so changes show live.
This plan shares only the copied base and surface, so the next dialog starts
from them and the surfaces stay equal.

## Current state

Backdrops, `crates/fl-app/src/workspace.rs:770-830`, inside `deferred(...)`:

```rust
// palette (closes on outside click), :773-780
div()
    .id("palette-backdrop")
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .occlude()
    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
    // ...
// sign-in (modal, dimmed), :795-806
div()
    .id("signin-backdrop")
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .occlude()
    .bg(cx.palette().backdrop)
    // ...
// appearance (modal, not dimmed), :812-824
div()
    .id("appearance-backdrop")
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .occlude()
    // ...
```

Box surfaces:

```rust
// palette.rs:325-334
.rounded(px(10.))
.border_1()
.border_color(theme.border)
.bg(theme.control)
.text_color(theme.text)
.shadow_lg()
// signin.rs:327-333
.rounded(px(8.))          // <- 8, not 10
.border_1()
.border_color(theme.border)
.bg(theme.control)
.text_color(theme.text)
.text_body()
.shadow_lg()
// appearance.rs:615-623
.rounded(px(10.))
.border_1()
.border_color(ui.border)
.bg(ui.control)
.text_color(ui.text)
.text_secondary()
.shadow_lg()
```

`crate::theme` has `pub const RADIUS_LG: Pixels = px(10.);` (`theme.rs:84`)
and `Palette` (`theme.rs:108`) with `border`, `control`, `text`, `backdrop`.

The footer's `popover_box` (`footer.rs:254-269`) uses `border_strong` and
6 px radius: a different design. Leave it.

Element ids (`palette-backdrop`, `signin-backdrop`, `appearance-backdrop`,
`palette`, `signin`, `appearance`) are used by tests. Keep them.

Conventions: fl-app modules are declared in `crates/fl-app/src/main.rs`
(`mod theme;` etc.). One `//!` line at the top of each module, one `///`
per pub item. No `rustfmt.toml`; do **not** run `cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-app palette` / `cargo test -p fl-app signin` / `cargo test -p fl-app appearance` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-app/src/overlay.rs` (create)
- `crates/fl-app/src/main.rs` (one `mod overlay;` line)
- `crates/fl-app/src/workspace.rs` (the three backdrops only)
- `crates/fl-app/src/palette.rs`, `signin.rs`, `appearance.rs` (the surface lines only)

**Out of scope**:
- Backdrop behaviour: click handlers, `bg`, padding, `with_priority`. Keep
  them at each call site exactly as today.
- `footer.rs` `popover_box`.
- The sign-in radius: keep `px(8.)` (see Maintenance notes).

## Git workflow

- Branch: `advisor/009-overlay-and-dialog-surface`
- Commit message style: e.g. `Overlays: one backdrop base and dialog surface`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Create `overlay.rs`

```rust
//! The shared base of full-window overlays and their floating boxes.

use gpui_kit::{Div, InteractiveElement as _, Stateful, Styled, div};

use crate::theme::Palette;

/// A full-window layer that takes the mouse. Callers add behaviour (close on click, dim, layout).
pub fn backdrop(id: &'static str) -> Stateful<Div> {
    div().id(id).absolute().top_0().left_0().size_full().occlude()
}

/// The border, fill, text colour and shadow of a floating box.
pub fn surface<E: Styled>(e: E, p: &Palette) -> E {
    e.border_1().border_color(p.border).bg(p.control).text_color(p.text).shadow_lg()
}
```

Fix imports to what the compiler wants. Add `mod overlay;` to `main.rs`
next to the other `mod` lines.

**Verify**: `cargo build -p fl-app` → exit 0.

### Step 2: Use `backdrop` in `workspace.rs`

Replace the five base calls in each backdrop with
`crate::overlay::backdrop("palette-backdrop")` (etc.) and keep everything
after them.

**Verify**: `cargo test -p fl-app palette` → all pass; same for `signin`, `appearance`.

### Step 3: Use `surface` in the three dialogs

- `palette.rs`: `.rounded(RADIUS_LG)` (was `px(10.)`), then wrap with
  `surface(...)` in place of the four border/bg/text/shadow calls.
- `appearance.rs`: same; keep `.text_secondary()`.
- `signin.rs`: keep `.rounded(px(8.))` and `.text_body()`; replace the four calls.

Because `surface` takes the element by value, a chain like
`overlay::surface(v_flex().id("palette").w(px(560.)), &theme).child(...)`
works. Any equivalent shape is fine.

**Verify**: `cargo test -p fl-app palette` → all pass; same for `signin`, `appearance`.
**Verify**: `grep -n "shadow_lg" crates/fl-app/src/palette.rs crates/fl-app/src/signin.rs crates/fl-app/src/appearance.rs` → no output.
**Verify**: `grep -c "size_full()" crates/fl-app/src/workspace.rs` → 3 fewer than before step 2 (count it before you start).

### Step 4: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

No new tests: a move of styling calls. Existing tests open and close the
palette (click outside, Esc), the sign-in dialog and the Appearance dialog
(`palette/tests.rs`, `signin/tests.rs`, `appearance/tests.rs`,
`the_dialog_fits_a_short_window_and_its_body_scrolls`). They must pass unchanged.

## Done criteria

- [ ] `crates/fl-app/src/overlay.rs` exists with `backdrop` and `surface`
- [ ] `grep -n "shadow_lg" crates/fl-app/src/palette.rs crates/fl-app/src/signin.rs crates/fl-app/src/appearance.rs` → nothing
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- A palette click-outside or Esc test fails. The `on_mouse_down` or
  `stop_propagation` order may have changed; report, do not edit tests.
- `Stateful<Div>` methods used after `backdrop(...)` (e.g. `.flex()`,
  `.bg(...)`) do not compile on `Stateful<Div>`. Report the error.

## Maintenance notes

- Owner decision (not the executor's): sign-in uses an 8 px radius, the
  palette and Appearance use 10 px (`RADIUS_LG`). Likely drift; switching
  sign-in to `RADIUS_LG` is a one-line visual change.
- A new dialog: `overlay::backdrop(id)` plus its own behaviour, and
  `overlay::surface(...)` for the box.
