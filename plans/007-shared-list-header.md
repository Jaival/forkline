# Plan 007: The flat lists share one header bar

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/views/rows.rs crates/fl-app/src/views/repos.rs crates/fl-app/src/views/explore.rs crates/fl-app/src/views/home.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P3
- **Effort**: S
- **Risk**: LOW
- **Depends on**: plans/006-shared-repo-row-parts.md (both edit `repos.rs` / `explore.rs`; run 006 first to avoid conflicts)
- **Category**: tech-debt
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

Repositories / Starred, Explore and Home each build the same 36 px header bar
with the same eight styling calls. The look of a list header is a design
decision that should live in one place; today a change means editing three
files and hoping they stay equal. After this plan, `views/rows.rs` has a
`header()` function and the three views call it.

## Current state

The same block in three files:

```rust
// views/repos.rs:201-208, views/explore.rs:161-168, views/home.rs:143-150
let theme = *cx.palette();
let header = h_flex()
    .flex_none()
    .h(px(36.))
    .px(px(12.))
    .gap(px(8.))
    .items_center()
    .border_b_1()
    .border_color(theme.border)
    .child(/* title; then each view adds its own children */)
```

`views/search.rs:231-242` uses a **40 px** bar with an input inside, its own
key context (`SearchBar`) and an action listener. That is a query bar, not a
title header: **leave Search alone**.

`views/rows.rs` holds the shared pieces of the flat lists (`row_shell`,
`list`, `list_keys`); it is the home for `header`. Its imports include
`gpui_kit::{Div, Styled as _, ...}` and `crate::theme::ActivePalette as _`.

Conventions: one `///` doc line per pub item. No `rustfmt.toml`; do **not**
run `cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-app views::` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-app/src/views/rows.rs`
- `crates/fl-app/src/views/repos.rs`
- `crates/fl-app/src/views/explore.rs`
- `crates/fl-app/src/views/home.rs`

**Out of scope**:
- `views/search.rs` (a query bar; see above).
- `views/queue.rs` header (it uses `PANE_HEADER` height and a count; a different design).
- The view roots (`key_context("List")`, `on_action`s). Each view binds
  different actions; sharing them saves little.

## Git workflow

- Branch: `advisor/007-shared-list-header`
- Commit message style: e.g. `Lists: one header bar in rows.rs`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add `rows::header`

In `views/rows.rs`:

```rust
/// The bar above a flat list: fixed height, bottom border. Add the title and controls as children.
pub fn header<V>(cx: &Context<V>) -> gpui_kit::Div {
    gpui_kit::component::h_flex()
        .flex_none()
        .h(px(36.))
        .px(px(12.))
        .gap(px(8.))
        .items_center()
        .border_b_1()
        .border_color(cx.palette().border)
}
```

Adjust the return type if `h_flex()` returns something other than `Div`
in this gpui-kit version (the compiler will say).

**Verify**: `cargo build -p fl-app` → exit 0.

### Step 2: Use it in the three views

In `repos.rs`, `explore.rs` and `home.rs`, replace the eight styling lines
with `rows::header(cx)` and keep every `.child(...)` after them. Remove
`let theme = *cx.palette();` only if nothing else in that `render` uses it.

**Verify**: `cargo test -p fl-app views::` → all pass.
**Verify**: `grep -n "h(px(36.))" crates/fl-app/src/views/*.rs` → only `rows.rs`.

### Step 3: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

No new tests: a pure move of styling calls. The list tests in
`views/{repos,explore,home}/tests.rs` must pass unchanged.

## Done criteria

- [ ] `grep -n "h(px(36.))" crates/fl-app/src/views/*.rs` → only `rows.rs`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- One of the three headers differs from the excerpt (another height,
  padding or border). Report it; do not unify a real difference.
- `cx.palette()` is not available on `&Context<V>` for a generic `V`. Try
  `&App`; if that fails too, report.

## Maintenance notes

- A new flat list should start its header with `rows::header(cx)`.
- If Search's bar should match the others one day, that is a design change;
  ask the owner first.
