# Plan 011: Links to GitHub, panes that fit, readable small text

> **Executor instructions**: Follow the steps in order. Run each **Verify**
> before the next step. If a STOP condition occurs, stop and report. When
> done, update the row in `plans/README.md`.
>
> **Drift check (run first)**: `git diff --stat 68343e7 -- crates/fl-app/src`
> PRs #23, #26, #27 and #28 change these files; that diff is expected. Find code by
> the function names below, not by line number. If a named function is gone,
> that is a STOP condition.

## Status

- **Priority**: P1 (steps 1, 2, 4, 5), P2 (steps 3, 6), P3 (step 7)
- **Effort**: M
- **Risk**: LOW, except step 3 (MED: pane widths, saved layouts)
- **Depends on**: PRs #23, #26 and #27 (all merged 2026-12-12). Run before G5 step 3, or after
  G5 step 4; not between them (both edit `views/queue.rs`).
- **Category**: UX
- **Planned at**: commit `68343e7`, 2026-12-12, from a `ui-pass` audit

**How it was audited**: from the code, contrast computed from the palettes in
`theme.rs`, and PrintWindow captures of the 2026-12-07 release build on fake
data (Home, Inbox, a PR, Settings; dark and light; 800x500 to 1400x900; text at
100 % and 140 %; display scale 125 %). Captures:
`C:/Users/saija/cargo-target/shots/uipass/`. `cap.ps1` and `run.sh` there
repeat them; they send no input. Findings marked (code) were not seen on screen.

## Why this matters

| # | Finding | Where |
|---|---------|-------|
| A | No way to open an issue, PR, repo or failed check on GitHub, and no way to copy a link or branch name (code). A failed check shows its name and stops there; `PrCheck.url` is read from the database and never used. | `views/reading/tabs.rs` `checks`, `views/reading/header.rs` |
| B | Right-click on a row does nothing (code). | `views/queue.rs` `row_element`, `views/rows.rs` `row_shell` |
| C | At 800x500 the sidebar keeps 228 px, so list and reading pane get about 280 px each. Titles and repo names are cut in every row. | `workspace.rs` (nav), `views/list_view.rs` `list_width` |
| D | The Inbox list cuts off the item number at the default text size in a 1400x900 window ("forkline-demo/project-", no "#125"). The repo name is clipped without an ellipsis. The filter field shows "Filter: is:oper"; at 800 px "Fil"; at 140 % text nothing but "/". | `views/queue.rs` `row_element`, `query_bar` |
| I | The Inbox header does not fit its pane. "All repos" crosses the pane border at 1400x900 and is drawn over the reading pane at 800x500. At 140 % text it sits fully inside the reading pane. | `views/queue.rs` `render` (header) |
| E | `text_faint` fails 4.5:1 in seven of the eight themes, but is used for text that must be read: the footer note, key hints, the "Pin repositories..." help, sidebar headings and counts, authors and blocked rows in the batch merge dialog. | `theme.rs`, call sites below |
| F | `A` sends an approval to GitHub at once from any list, with no undo (code). "Done all" already waits 6 s with Undo. | `views/reading/action_bar.rs` `approve` |
| G | Settings opens only from Ctrl+K. Assignees, Merge, and the Conversation, Commits and Checks tabs have no key; Merge and these three tabs are not in Ctrl+K either. | `rail.rs` `theme_menu`, `palette.rs` |
| H | An empty list says "Nothing here", also when a filter hides everything. | `views/queue.rs` `empty_text` |

Measured contrast of `text_faint` (needs 4.5):

| Theme | on `bg` | on `surface` | on `control` |
|---|---|---|---|
| Midnight | 3.93 | 4.15 | 3.62 |
| Daylight | 3.40 | 3.16 | 3.40 |
| Graphite | 4.17 | 4.42 | 3.83 |
| Fjord | 4.48 | 4.89 | 4.06 |
| Forest | 4.36 | 4.63 | 4.00 |
| Rosé | 4.25 | 4.49 | 3.92 |
| Paper | 3.52 | 3.24 | 3.59 |
| High contrast | 9.96 | 9.96 | 8.71 |

## Commands

| Purpose | Command |
|---|---|
| Narrow tests | `cargo test -p fl-app` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Full tests | `cargo test --workspace` |
| Build | `cargo build --release -p fl-app` |

Captures: ask the user before starting the app. Use `cap.ps1` (see above): PrintWindow on a copy of
a fake database with `--offline --data-dir <copy>`. Never send keystrokes.
Test keys with `#[gpui_kit::test]` (see `views/reading/tests.rs`).

## Scope

**In**: `crates/fl-app/src`.
**Out**: icons (own set since PR #28, see `DESIGN.md`), theme hues, fonts, the sidebar's
design, database schema, sync, G5 refactors.

## Steps

One branch, one commit per step.

### Step 1: Open on GitHub, copy link (A)

- One function `github_url(repo: &str, number: Option<i64>, is_pr: bool)`:
  `https://github.com/{repo}`, `/pull/{n}` or `/issues/{n}`. Match the number
  type of `IssueRow`. Unit test all three.
- Actions `OpenOnGitHub` (key `o`, context `TRIAGE`) and `CopyLink` (no key) on
  the reading pane. Forward both in `ListView` like `approve`.
- Reading header: an icon button with the tooltip "Open on GitHub (O)" at the
  right end of the repo / number line.
- PR header: a click on the base branch does nothing today. Show
  `head_ref` beside it, and copy the head branch name on click, with a tooltip.
- Checks tab: a row with a `url` opens it on click, with the pointer cursor, the
  row hover and an external-link icon. A row without one stays as it is.
- Repo page: the same "Open on GitHub" button.
- Palette: "Open on GitHub" (`O`) and "Copy link" in the Actions group.

`PrCheck.url` is outside data: open it only when it starts with `https://`.

**Verify**: `cargo test -p fl-app`, with new tests: the URL function; the
palette lists both commands when an item is on show.

### Step 2: Right-click menu on rows (B)

- Use the kit's `ContextMenuExt::context_menu` on the rows in `row_element` and
  `row_shell`. Right mouse down selects the row first.
- Queue rows: Open in new tab, Open on GitHub, Copy link | Approve (open PR),
  Reply, Labels..., Assignees..., Close or Reopen | Done, Snooze (Inbox only).
  Show the key beside each item. Dispatch the existing actions; add no new
  handlers.
- Repository rows: Open, Open on GitHub, Copy link, Pin or Unpin.
- The menu acts on the clicked row. The details load after the selection, so an
  action must not run on the item that was on show before.

**Verify**: a UI test: right-click on row 2 while row 1 is selected, pick Close;
the queued action holds row 2's id.

### Step 3: Narrow windows keep a usable reading pane (C)

- Below 1000 px window width, show the icon rail instead of the sidebar. Do not
  write the `sidebar` setting: the sidebar returns when the window is wide.
  Ctrl+B still works; below 1000 px it opens the sidebar until the next resize.
- Today the panes shrink in proportion when the window shrinks (seen: Home's
  520 px list becomes 280). Put the starting list width in one function with a test:
  `(window - nav - 420).clamp(280, wanted)`. Expected with the rail (52 px):
  800 -> 328. With the sidebar (228 px) and Home (520): 1400 -> 520,
  1100 -> 452.
- A width the user dragged wins while it leaves 320 px for the reading pane.

**Verify**: the function's test. Captures at 800x500, 1000x700 and 1400x900, Home
and Inbox.

### Step 4: Inbox header, rows and filter fit their pane (D, I)

- Inbox header: keep the title, the count and "All repos" on the first line. Move
  "Done: merged / closed" to the "Views" line or a "..." menu in the header, so the
  header fits 280 px at 140 % text. Give the header `overflow_hidden` as well:
  no control may draw over the reading pane.
- `row_element`: split the repo name and the number. The name truncates
  (`min_w_0().truncate()`); `#123` is `flex_none`. The author gives way first.
- `query_bar`: the filter field gets a minimum width of 160 px (scaled). When it
  does not fit beside Grouped, Unread and Views, those move to a second line.

**Verify**: capture Inbox at 100 % and 140 % text, at 1400x900, 1000x700 and
800x500. Every row shows its number; every header control is inside the list pane.

### Step 5: Faint text reaches 4.5:1 (E)

- Add to `text_passes_on_every_surface` in `theme/tests.rs`: `text_faint` at 4.5
  on `bg`, `surface` and `control`. It fails first, as in the table above.
- Change the lightness only (not the hue) of `text_faint` in the seven palettes
  until it passes. In `theme/derive.rs`, fit it against the same three surfaces
  at 4.5 instead of `bg` at 3.0.
- Use `text_muted` where the fill can be `raised` (pinned row counts on hover:
  `sidebar.rs`).
- Update the comment on the `text_faint` field: "Not for text that must be read"
  no longer holds.

**Verify**: `cargo test -p fl-app theme`.

### Step 6: Undo for Approve (F)

- `A` and the Approve button wait 6 s before the review is queued. The action bar
  shows "Approved - Undo" in that time. Reuse the timing constant of "Done all".
- Selecting another item, closing the tab or closing the app sends it at once; it
  must never be lost. Undo puts inline drafts back.
- Approve from the review box and "Merge all green" keep sending at once: both
  already take a second, explicit click.

**Verify**: UI tests: undo sends nothing; the timer sends once; moving to the next
row sends once, for the first PR.

### Step 7: Small gaps (G, H)

- `theme_menu`: add "Settings" under "Appearance...".
- Palette Actions: "Merge..." (opens the confirm step, does not merge), "Show
  conversation", "Show commits", "Show checks".
- `empty_text`: with a filter, "No items match this filter." and a "Clear filter"
  button. Without one, name the list: "No open pull requests", "No issues",
  "Inbox is empty".
- Conversation: cards fill the pane, so a line holds about 150 characters in a
  1400 px window. Limit the column to 860 px (scaled), left-aligned.
- Code blocks in comments are drawn larger than the body text. Use `TEXT_CODE`.
- Radius: 8 different pixel values are in use (2 to 10). Use `RADIUS` (6) for
  rows, buttons and inputs, `RADIUS_LG` (10) for dialogs and a new
  `RADIUS_SM` (4) for chips and key boxes. Leave dots and pills.

**Verify**: `cargo test -p fl-app`.

### Close

Clippy, full tests, release build. Run `fl-bench gpui` against a base build for
steps 2 to 4 (they touch the row and the list layout), under the conditions in
`docs/HANDOFF.md`. Update `docs/HANDOFF.md`.

## STOP conditions

- The kit's resizable panel does not accept a new width after the first layout
  (step 3). Report the options; do not patch the kit.
- The context menu on every row lowers scroll fps below 120 or misses a budget.
- A saved `gpui_layout` no longer restores.

## Decided by the user (2026-12-12)

1. Step 6: Approve gets a 6 s undo.
2. Key `o` is "Open on GitHub".

## Looked at and left as is

- The look: own palettes, own icons, a colour per repository, rows without
  cards or shadows. No redesign is needed.
- Queue read failures are not shown: already in plan 002, part of G5 step 4.
- Exact dates: only "4d" is shown. A local date needs a time zone source, and the
  app has no date crate. Ask before adding one.
- Not checked: hover, pressed and keyboard-focus looks, screen readers, Windows
  high contrast mode, the Files tab, sign-in, Appearance in a small window.
