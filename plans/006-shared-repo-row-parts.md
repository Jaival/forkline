# Plan 006: Repositories and Explore rows share their repo parts

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-app/src/views/repos.rs crates/fl-app/src/views/explore.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P3
- **Effort**: S
- **Risk**: LOW
- **Depends on**: plans/001-shared-ui-test-helpers.md
- **Category**: tech-debt
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

The Repositories / Starred list (`views/repos.rs`) and the Explore list
(`views/explore.rs`) draw a repo row the same way: icon, `owner / name` with
star and pin marks, description, language, star count and a Pin button.
About 45 lines are copied between `ReposView::row` and `ExploreView::row`. A
style change (e.g. a new pin icon) must be made twice today. After this plan
the shared parts are four small functions in `repos.rs`; each row keeps only
what is its own (PR / issue counts in Repositories; "starred by" in Explore).

## Current state

`crates/fl-app/src/views/repos.rs:110-166` (`ReposView::row`) and
`crates/fl-app/src/views/explore.rs:67-131` (`ExploreView::row`). Both start:

```rust
let theme = *cx.palette();
let r = &self.rows.items[ix];
let (id, pinned) = (r.id, r.pinned);          // explore: (r.repo_id, r.pinned)
let muted = theme.text_muted;
rows::row_shell("repos-row", ix, ROW_HEIGHT, self, cx)   // explore: "explore-row"
    .child(Icon::new(IconName::BookMarked).with_size(px(14.)).text_color(muted))
    .child(
        v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_body()
                    .child(div().text_color(muted).child(format!("{} /", r.owner)))
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(r.name.clone()))
                    .when(r.starred, |d| d.child(Icon::new(IconName::Star).with_size(px(12.)).text_color(theme.pending.fg)))
                    .when(r.pinned, |d| d.child(Icon::new(IconName::Pin).with_size(px(12.)).text_color(muted))),
            )
            .child(
                div()
                    .truncate()
                    .text_small()
                    .text_color(muted)
                    .child(r.description.clone().unwrap_or_else(|| "No description.".into())),
            ),
            // explore only: a third line, "<starred by> · <age>"
    )
```

Then a right-hand `h_flex` (`gap 16`, `text_small`, muted):
repos adds `format!("{} PRs \u{b7} {} issues", ...)` first; both add
language (`div().w(px(72.)).truncate()`) and stars
(`h_flex().w(px(64.)).justify_end().gap(px(4.))` with a 12 px Star icon).
Last, the Pin button (identical except the id prefix):

```rust
Button::new(("repo-pin", ix))      // explore: ("explore-pin", ix)
    .ghost()
    .xsmall()
    .w(px(52.))
    .label(if pinned { "Unpin" } else { "Pin" })
    .on_click(move |_, _, cx| set_pinned(id, !pinned, cx)),
```

`explore.rs` already imports `super::repos::set_pinned`
(`explore.rs:17`), so `repos.rs` is the natural home for the shared parts.
Row types: `RepoRow` (repos) and `ExploreRow` (explore), both in `fl-types`;
both have `owner`, `name`, `starred`, `pinned`, `description`, `language`,
`stars`.

Element ids `repo-pin` / `explore-pin` / `repos-row` / `explore-row` are used
by tests (`pin_button_pins_its_row`, `the_pin_button_pins_its_row`). Keep
them exactly.

Conventions: no `rustfmt.toml`; do **not** run `cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-app views::repos views::explore` (run as two commands if cargo rejects two filters: `cargo test -p fl-app views::repos` then `cargo test -p fl-app views::explore`) | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-app/src/views/repos.rs`
- `crates/fl-app/src/views/explore.rs`

**Out of scope**:
- `views/repo.rs` (the single-repo overview). Its `toggle_pin` is 3 lines;
  not worth sharing.
- The `toggle_pin` action handlers in repos / explore (3 lines each).
- Any visual change. Sizes, colours and text must stay identical.

## Git workflow

- Branch: `advisor/006-shared-repo-row-parts`
- Commit message style: e.g. `Repos, Explore: share the repo row parts`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: Add the shared parts to `repos.rs`

Add `pub(super)` functions (each with a `///` doc line). Take plain values,
not the row types, so both rows can call them:

```rust
/// `owner / name` with the starred and pinned marks.
pub(super) fn repo_title(owner: &str, name: &str, starred: bool, pinned: bool, p: &Palette) -> impl IntoElement
/// The description line, or "No description.".
pub(super) fn repo_description(description: Option<&str>, p: &Palette) -> impl IntoElement
/// Language and star count, the right-hand columns.
pub(super) fn repo_language_and_stars(language: Option<&str>, stars: u32 /* match the field type */, p: &Palette) -> [AnyElement; 2]
/// The Pin / Unpin button of row `ix`.
pub(super) fn pin_button(id: &'static str, ix: usize, repo_id: i64, pinned: bool) -> Button
```

Bodies: move the code from `ReposView::row` verbatim. `Palette` is the type
of `*cx.palette()` (`crate::theme::Palette`). Use the field types from
`RepoRow` for `stars` (check `crates/fl-types/src/repo.rs`). Returning an
array for the two right-hand cells lets the repos row put its PR / issue
cell first; any equivalent shape is fine.

**Verify**: `cargo build -p fl-app` → exit 0.

### Step 2: Use them in `ReposView::row`

Replace the copied code with the four calls. Keep the PR / issue cell.

**Verify**: `cargo test -p fl-app views::repos` → all pass.

### Step 3: Use them in `ExploreView::row`

Replace the copied code. Keep the "starred by · age" third line and pass
`"explore-pin"` to `pin_button`.

**Verify**: `cargo test -p fl-app views::explore` → all pass.
**Verify**: `grep -c "No description." crates/fl-app/src/views/repos.rs crates/fl-app/src/views/explore.rs` → `repos.rs:1`, `explore.rs:0`.
**Verify**: `grep -c "Unpin" crates/fl-app/src/views/explore.rs` → `0`.

### Step 4: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

No new tests. The pin and list tests in `views/repos/tests.rs` and
`views/explore/tests.rs` click `repo-pin` / `explore-pin` and read row
names; they must pass unchanged.

## Done criteria

- [ ] `grep -c "No description." crates/fl-app/src/views/explore.rs` → 0
- [ ] `grep -c "Unpin" crates/fl-app/src/views/explore.rs` → 0
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- The two rows differ in a detail this plan does not list (a size, colour or
  text). Keep the difference (add a parameter) only if it is one value;
  otherwise report it.
- A gpui-kit type makes `impl IntoElement` returns fail to compile in a way a
  `.into_any_element()` does not fix. Report the error.

## Maintenance notes

- A third repo list (e.g. "Following") should use these four parts.
- Reviewers: compare a screenshot of Repositories and Explore before and
  after if a reviewer can run the app; otherwise check the moved code is
  byte-for-byte the same styling calls.
