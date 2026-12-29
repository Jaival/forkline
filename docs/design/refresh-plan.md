# Plan 1 of 3: visual refresh

Date: 2026-12-24. Status: steps 1-8 are built and benched, each with an "As
built" note.
Followed by `sync-plan.md` (2) and `motion-plan.md` (3), in that order.

Mockups (generated files, do not edit by hand):

- `prototypes/palettes.html`: the proposed colour set next to today's eight.
- `prototypes/inbox-refresh.html`: Inbox with a pull request open.
- `prototypes/screens-refresh.html`: diff view, repository page, empty inbox.

## Goal

Forkline works well but looks dated: many hairlines, boxes in boxes, flat
panels of nearly the same colour, a status bar, eight themes of mixed quality.
After this phase it has one raised sheet on a darker frame, no divider lines,
and a small set of modern palettes. The views it touches are also easier to
change afterwards: see "Code quality".

**No new features.** Every command, key and piece of information that exists
today still exists. Things may move.

Not in this phase: changes to how sync works or what its status says (plan 2);
new animation (plan 3; what moves today keeps moving).

## Decisions

Agreed with the mockups:

- One rounded **sheet** on the darker **frame**. The frame holds the title bar,
  navigation and lists; the sheet holds what you read.
- No divider lines. Space, the sheet and the row fill separate things. High
  contrast is the exception: it keeps visible edges.
- No footer. Its parts move (step 2).
- The logo's stem and branch is the timeline of a pull request.
- Diff: the file list takes the place of the inbox list. Comments sit under
  their line; the Threads side panel goes.

Decided by the user, 2026-12-24:

| | Question | Decision |
|---|---|---|
| D1 | Which themes stay? | Keep Midnight, Graphite, Daylight, Paper, High contrast and the custom colour. Remove Fjord, Forest and Rosé. |
| D2 | New accents for Graphite and Paper? | Graphite: white on neutral grey (was amber on brown-grey). Paper: black ink on near-white (was teal on cream). Colour then only means state: open, merged, failed. |
| D3 | Windows Mica behind the frame? | Try it for a limited time in step 2; keep it only if it passes the checks there. |

Why these three themes go: Fjord is a pale blue-grey with little depth.
Forest's green accent looks the same as "open" and "passed". Rosé's plum tint
makes the greys muddy, and its pink is close to "closed". The custom colour
still has Cyan, Green and Pink presets, so nobody loses the hue. The eight
themes were chosen to match Tidemail (`themes-plan.md`); after D1 the two apps
no longer have the same list.

## The palettes

Today eight palettes are written by hand in HSL, and only the custom accent is
computed (in OKLCH). After step 1 **all but High contrast are
computed by one function** from the same lightness ladder, so every theme has
the same depth and the same contrast.

Ladder (OKLCH lightness, measured from the approved mockup):

| Token | Use | Dark | Light |
|---|---|---|---|
| `surface` | the frame | .165 | .952 |
| `code` (new) | code blocks | .188 | .965 |
| `hover` | row under the mouse | .205 | .930 |
| `bg` | the sheet | .222 | .998 |
| `selected` | selected row | .261 | .998 |
| `raised` | reply bar, menus, pressed toggle | .262 | .965 |
| `border` | input edges, High contrast lines | .299 | .900 |
| `stem` (new) | the timeline line | .452 | .769 |
| `edge` (new) | 1 px rim of the sheet | white 5 % | ink 8 % |
| `shadow` (new) | reply bar, menus, dialogs | black 45 % | ink 14 % |

The field names stay (`bg` becomes the sheet, `surface` the frame), so views
do not have to be renamed.

What differs per theme:

| Theme | Grey tint (chroma, hue) | Accent (L, C, H) |
|---|---|---|
| Midnight | .009, 275 | .68 .165 277 |
| Graphite | 0 | .93 0 0 |
| Daylight | .010, 275 | .53 .20 277 |
| Paper | .006, 85 | .25 .004 85 |
| Custom, dark / light | .015, the user's hue | .70 .16 / .55 .17 at the user's hue |
| High contrast | written by hand, as today, plus the new tokens | yellow |

State colours (open, merged, closed, pending), diff and syntax colours are one
set per mode, the same in every theme. The mockup's values are the target.

Checked with a script on every theme above: text at least 7:1, read, muted and
faint text at least 4.5:1, state colours at least 4.5:1, accent at least 3:1,
button text at least 4.5:1, on frame, sheet, hover and selected row. No misses.
Not checked yet: pills, diff and syntax colours and repository dots on the new
surfaces. The existing tests cover those in step 1.

## Code quality

The refresh rewrites most `render` functions anyway, so the clean-up is done
there and not as a phase of its own.

Rules:

- **Move first, then change.** Each step starts with commits that only move or
  split code. The app looks the same and the existing tests pass unchanged
  after them. The new look comes in later commits of the same pull request.
- Only code that the step touches. Anything else goes on a list in the pull
  request.
- A shared part needs two real users today. No part "for later".
- A `render` reads like a table of contents: it lists its parts, and each part
  is a function with a name. Aim for 100 lines at most.
- A size that two places must agree on is a named constant. A one-off gap of
  8 px stays a plain number.
- An ignored result (`let _ =`) is fine for a view that is gone. A failed
  database write is not; it is shown or logged.

Measured before the refresh (without tests; script
`target/ui-review/fnlen.py`, not in git):

| | Before | Goal after step 8 | Measured in step 8 |
|---|---|---|---|
| Functions over 100 lines, all crates | 26 of 1,015 | none in a view | 8 of 1,174, none draws a view |
| Longest view function | 276 (`appearance.rs` `render`) | about 100 | 97 (`rail.rs` `account_menu`) |
| Largest view file | 1,446 (`workspace.rs`) | about 1,000 | 1,031 (`workspace.rs`) |
| Overlays with their own open, close and focus code | 5 | 0 | 0 |

The 8 that are left, not split just to reach the number:

- `Palette::new` (145): the list of all commands, one after the other.
- `main` (142) and the bench's `run` (109): start-up and measuring in order.
- `search` (169), `write_pr` (162), `pr::get` (117): search, sync and database
  code that the refresh did not touch.
- the two `seed` functions of `fl-fake` (176, 113): test data.

Shared parts, in a new `fl-app/src/parts.rs` (they need the palette, so not in
`fl-ui`). Each is added in the first step that needs it:

| Part | Replaces | Step |
|---|---|---|
| `Overlay<T>` | Palette, recents, sign-in, Appearance and merge dialog each have the same four fields in `Workspace`, their own close function and their own drawing block (`workspace.rs:1322-1429`). The new type holds the view, the focus to give back, the subscription and the exit animation. | 2 |
| `floating(p)` | `raised`, `edge` and `shadow` for menus, dialogs, toast, reply bar, selection bar. Grows out of `DialogSurface` in `overlay.rs`; the footer draws its own today. | 2 |
| `icon_button` | Five hand-made variants: `sidebar.rs:71` and `:107`, `rail.rs:37` and `:119`, `titlebar.rs:38`. | 2 |
| `row_shell` (exists in `rows.rs:363`) | The queue draws its own copy of click, double-click, right-click, hover and menu (`queue/render.rs:276-297`). Only the shell is shared; the queue keeps its own rows. | 3 |
| `pill` | Six pills, each with its own padding: `action_bar.rs:444`, `:538`, `:551`, `queue/render.rs:248`, `:362`, `sidebar.rs:150`. | 3 |
| `dot(size, color)` | 12 dots in 8 files, in 4, 6, 7, 8 and 10 px. Two sizes are enough, plus the 4 px one in the theme picker's pictures. | 3 |
| `line_counts(added, removed)` | `header.rs:101` uses the diff colours, `files.rs:501` the "open" colour for the same number. | 4 |
| `segment` | The toggle in Appearance (`appearance.rs:469`, 28 px) and in the action bar (`action_bar.rs:502`, 24 px). | 4 |
| `composer` | Text field, hint, Cancel and main button: `action_bar.rs:666`, `files.rs:672` and `:876`. | 4, used again in 5 |
| `stem` | The timeline line and its branches: Thread (step 4) and the empty panes (step 6). Plan 3 animates this one. | 4 |
| `kbd(text)` | The same function in `palette.rs:328` and `recents.rs:123`. The empty pane is the third user. | 6 |

Problems found while reading the code for this plan. They are not reproduced
yet. Each gets its own commit with a test that fails first, in the step that
touches the file:

| | Problem | Step |
|---|---|---|
| B1 | A new filter does not scroll the queue to the top: `Rows::reset_then` scrolls `Rows::scroll`, the queue draws with `Queue::scroll` (`rows.rs:224`, `queue/render.rs:134`). | 3 |
| B2 | A repository added while a queue is open is missing from its filter menu: `Queue::repos` is read once (`queue.rs:167`). | 3 |
| B3 | "Save view" and "Delete view" show nothing when the write fails (`queue.rs:505`, `workspace.rs:894`). | 3, 2 |
| B4 | A failed read when a pull request opens leaves a blank pane (`reading.rs:312`, `:585`). | 4 |
| B5 | "Done all" does nothing when its read fails (`queue.rs:278`); a failed "load more" is silent too (`rows.rs:323`). | 3 |
| B6 | The Back and Forward tooltips can read the database on the UI thread on every frame, when that page is no longer cached (`workspace.rs:317`). Keep the label in the history entry. | 2 |
| B7 | A failed "Viewed" change goes back without a message (`files.rs:424`). | 5 |

Looked at and left alone: everything in `plans/README.md`, "Findings considered and
rejected" (a shared view root, one handler for the pin toggle, splitting
`theme.rs`); a length limit in Clippy, because it forces splits that do not
help; replacing all 424 plain `px(..)` numbers.

## Steps

One pull request per step, in this order. Each step leaves an app that looks
finished, so `main` is always usable. `cargo test -p fl-app` during a step,
the full checks once at its end, then the cross-check, then the commit.

### 1. Colours

Files: `theme.rs`, `theme/derive.rs`, `theme/tests.rs`, `appearance.rs`.

- `derive` takes a `Look { dark, tint, accent }`; the custom accent and the
  four computed themes are values of it. Compute each palette once
  (`LazyLock`): the picker draws every card on each frame.
- Add `stem`, `edge`, `code`, `shadow`. Delete the hand-written palettes
  except High contrast.
- `write_kit`: menus and dialogs use `raised`, `edge` and `shadow`; code
  blocks use `code`.
- Graphite and Paper have no accent hue, so a link in a comment needs an
  underline. Find out whether the kit's markdown draws one; if not, set it
  through its text style.
- A saved name that no longer exists already falls back to Midnight or
  Daylight (`Choices::from_settings`). Keep that; add a test for `fjord`.
- The picker shows Midnight, Graphite, High contrast / Daylight, Paper, and
  the custom colour. Its little pictures get the sheet layout.
- Tests that name removed themes move to kept ones. The rule "repository dots
  stay 15° away from the accent" skips accents without a hue.

**Code quality:** the hand-written palettes go; one function makes them all.
`write_kit` (101 lines) becomes one function per kit area. The picker changes
here, so `appearance.rs` `render` (276 lines, the longest) is split here too:
one function for each of its three tabs and one for the bottom row.

**Verify:** the contrast tests pass for all themes and all 360 hues; captures
of the Inbox in each theme.

**As built (2026-12-24):**

- One more token, `highlight` (dark .299, light .930): the hovered or picked
  row on `raised`, so in menus, dialogs and on buttons. `hover` is darker than
  `raised` in dark mode and could not do that job.
- A pressed toggle on the frame takes `selected`, not `raised`: in light mode
  `raised` is almost the frame's grey.
- The lists (Inbox, Pulls, Issues, Repositories, Explore, Search) have the
  frame colour already. In light mode `selected` is the sheet's white, so a
  selected row could not be seen on `bg`. Only the fill changed, no layout.
- The window itself is filled with `surface`, and the sheet pages (reading
  pane, repository, Settings) paint `bg`. Before, a list faded in over the
  sheet's white in light mode and flashed.
- A switch that is off takes `stem`: the knob is near-black in dark mode now
  and could not be seen on `border_strong`.
- The kit draws the ring and the shadow of its own menus and gives no way to
  set them. Menus take `raised`; dialogs and the footer's boxes also take
  `edge` and `shadow`. The error toast takes the menu fill and keeps the kit's
  shadow.
- The kit's markdown already underlines links; nothing to set.
- The tests are stricter than the plan: GitHub states, syntax colours and the
  `+N` / `-N` counts reach 4.5:1 on every fill they can stand on, also on a
  diff line tinted by a review thread. Two values of High contrast missed that
  and moved: the selected row is the mockup's darker yellow (`#332f00`), and the
  red is a little lighter.

### 2. Window frame

Files: `workspace.rs`, `titlebar.rs`, `sidebar.rs`, `rail.rs`, `footer.rs`,
`views/list_view.rs`, `main.rs`.

First move the state, then change the look:

- Split `footer.rs`. `SyncWatch` (new, not drawn) keeps status, sign-in state,
  the other accounts, failed actions, notices and the `SignIn` / `Switch`
  events. Move the logic as it is; its tests move with it. The workspace and
  the account menus call `SyncWatch` where they call the footer today.
- Where the footer's parts go:

  | Today in the footer | New place |
  |---|---|
  | "Synced 12 s ago", "Syncing repos: 2 of 5", "Sign in to sync" | second line of the account block, bottom of the sidebar; tooltip on the avatar in the rail |
  | "3 pending", "1 failed", "2 errors" | the same line; a coloured dot on the avatar in the rail. Click opens the list or the message |
  | failed list and error toast | above the account block |
  | muted note (Explore) | the same line, when nothing else is there |
  | key hints | the empty reading pane (step 6) |

- Title bar 44 px on the frame, without the kit's bottom line. Sidebar 212 px,
  rail 56 px.
- The sheet: `bg`, radius 14, 8 px margin right and bottom, 1 px `edge`. Lists
  sit on the frame.
- The list / sheet resize handle has no line; it shows on hover.
  `fit_list()` must subtract the sheet's margins.
- Mica trial, at most half a day: `window_background: MicaAltBackdrop`, the
  frame drawn at 85 % or more. Keep it only if (a) text on the frame is as
  sharp as before, (b) text on the frame still reads over a white and a black
  wallpaper, (c) `launch_ms` and `animation_fps` stay within budget. High
  contrast and Windows older than 22H2 always get the solid frame.

**Code quality**, before the new look:

- `SyncWatch` out of `footer.rs`, as above.
- `SingleNav` (`workspace.rs:119-375`, history and cached views) gets its own
  file, `nav.rs`.
- `Overlay<T>` for the five overlays. One check "is another overlay open"
  replaces the lists of `is_some()` in each open function.
- `Workspace::render` (223 lines) is then: title bar, navigation, sheet,
  overlays. `sidebar.rs` `render` (200) is split into entries, pinned list,
  drafts row and account block.
- The list-width tests use the plain numbers 52 and 228
  (`list_view.rs:355-361`, `:387`). They take the constants, so that the new
  widths do not break them. The sheet's margin is a constant too, used by
  `fit_list()` and by the sheet.
- The failed list and the toast stand on a plain 30 px (`footer.rs:453`,
  `:577`) while the footer grows with the text size. They now stand on the
  account block itself.
- B3 (Delete view), B6.

**Verify:** all former footer tests pass against `SyncWatch`; list view tests
at 800, 1000 and 1400 px; captures at the same widths in dark, light and High
contrast.

**As built (2026-12-24):**

- `footer.rs` is gone: `sync_watch.rs` holds the state, `account_block.rs`
  draws it. The line below the name shows errors, failed, pending and "Sign in
  to sync"; the last sync shows only when none of them does, and the note
  replaces it. The tooltip always has everything.
- In the rail the dot on the avatar opens the most urgent thing only: errors,
  then failed changes, then sign-in.
- "Syncing repos: 2 of 5" is "Syncing 2 of 5", to fit the line.
- The collapse / expand button and the recent items are icon buttons in the
  title bar, as in the prototype; the app name is gone from it.
- Repository, issue, pull request and Settings pages fill one sheet. The sheet
  clips to a rectangle, so its content must not fill its own corners.
- **No Mica (D3).** GPUI turns ClearType off for the whole window as soon as
  its background is not opaque (`Window::should_use_subpixel_rendering`), so
  text would be less sharp than before: (a) fails. (b) and (c) were not
  measured.
- `Appearance` now also waits for an open merge dialog: the five overlays
  share one check.
- The key hints are gone until step 6.

### 3. Lists

Files: `views/queue/render.rs`, `views/rows.rs`, `views/queue.rs`,
`search` / `repos` / `explore` list headers.

- Rows 57 px at 110 % size, radius 10, no line between rows. Unread: bold
  title and a dot. Read: normal weight, quieter text.
- List title 23 px, count beside it. Filter field without a box line.
- Group headings 32 px: repository name and count, no band.
- Selection bar and undo strip as floating bars with `shadow`.
- `measure()` and the tests with fixed row heights change with it.

**Code quality:** `row_element` (169 lines, 12 levels deep) becomes one
function each for the leading mark, the title line, the facts line and the
hover buttons. `query_bar` (107) loses its filter field to a function that
Search and the pickers also use. Search, Explore and Repositories have rows of
52, 62 and 48 px in their own files: put those heights next to `ROW_HEIGHT`.
The branch mark of a row sits at a plain 28 px (`queue/render.rs:384`), which
is really padding plus half the mark: compute it. B1, B2, B3 (Save view), B5.

**Verify:** queue tests; 10,000-row list still scrolls at the display rate
(one bench run at the end of the step).

**As built (2026-12-24):**

- The sizes above are at 110 %; in the code they are 52 (row), 21 (title) and
  29 (group heading, plus a 7 px gap above it). A dialog title keeps the old
  17 px as a style of its own.
- "Mark done: merged and closed", "Grouped", the saved views and "Clear
  filter" are in one "..." menu in the list header, for every list.
- A row shows the repository without its owner, as the sidebar does; the
  tooltip has both. The author has no avatar.
- "Checks failed" replaces the check icon; other reasons stand beside it.
- The app has no selection bar, so only the undo strip floats.
- Repositories and Explore show no count: they never read a total.
- Search has its field in place of a title.
- After a failed next page, a list asks for no more rows until it reloads.
- Bench against `refresh-frame`, 5 alternated rounds, medians (base, new):
  `launch_ms` 315, 303; `app_startup_ms` 48, 49; `diff_scroll_fps` 240, 240;
  `inbox_conversation_scroll_fps` 240, 240; `search_p95_ms` 11.8, 14.4 (budget
  30). The new build missed budgets in one round, the base in three; in the
  new build's round and two of the base's, the window was not in front. The
  bench has no value for scrolling the list by itself.

### 4. Pull request and issue: Thread

Files: `views/reading.rs`, `reading/{header,action_bar,tabs,conversation}.rs`.

- One quiet path line, title 25 px, one line of facts (state, author,
  branches, lines). Labels, reviewers and assignees on one row below.
- The timeline is one line. An event is a branch off it; its dot has the state
  colour. Comments are plain text on the sheet, not cards. Column 760 px.
- Checks and commits are branches of the same line, still expandable. The
  checks list shows only here.
- Reply is a floating bar at the bottom with the review button in it. The
  thread needs bottom padding so that the last comment is never covered.
- `Thread | Diff` stays in the action bar.

**Code quality:** `header.rs` `render` (148) is split into path, title, facts
and people. `action_bar.rs` (732 lines) keeps the buttons; the reply bar and
the merge button with its menu get their own files. `checks_strip` (106) moves
next to the timeline, which is now its only user. `ReadingPane::show()` resets
about 15 fields by hand that `new()` also sets: the fields of one item become
one struct that is replaced as a whole. "Queue an action and show its error"
is written four times (`files.rs:341`, `action_bar.rs:131`, `:355`,
`queue.rs:333`): one helper. B4.

**Verify:** reading tests; keys `r a x e h l o d` and Esc; a long pull request
(200 events) scrolls at the display rate; captures with failed checks, a
draft, a merged pull request and an issue.

**As built (2026-12-24):**

- Sizes in the code are the mockup's divided by 1.1: column 690, title 23.
- `Thread | Diff`, Done, Snooze and open on GitHub are on the path line.
  Labels, Assignees and Close / Reopen are in its "..." menu; their keys did
  not change. In a window under 1150 px, Done and Snooze are icons only.
- Failed checks do not open the list by themselves any more. The closed row
  names up to two of them, with links.
- Commits and checks scroll with the thread. The result of the checks beside
  Merge is an icon with a tooltip.
- A review without a text is an event on the line.
- While a merge waits for its confirm, the bar shows only that. In a narrow
  pane the bar's buttons wrap. In Diff the bar takes its own room.
- `segment` is not a shared part: the two toggles have different sizes and
  looks. `composer` waits for its second user in step 5.
- A thread that cannot be read says so (B4).
- Bench, one run on a pull request with 220 comments: both conversation
  scroll values 240 fps, the display's rate.

### 5. Diff

Files: `reading/files.rs`, `views/list_view.rs`, `vendor` only if the kit's
`Diff` gives no option for its header line.

- `D` or `Diff` swaps the inbox list for the file list; `D`, Esc or
  "← Inbox" swaps back. The list keeps its scroll place and selection.
- The Threads panel goes. Open comments sit under their line. Resolved and
  outdated ones collapse to one row under the line (outdated: under the file
  header) that opens on click. `n` files without a diff show their notice at
  the file, because the panel showed it before.
- Unified / split becomes one icon button.
- Settle in this step: folders in long file lists, and the narrow window
  (under 1000 px), where the file list opens over the diff.

**Code quality:** `files.rs` (926 lines) becomes `files.rs` (loading and
state), `files/list.rs` (the file list) and `files/comments.rs` (comments,
drafts, composer). `rail()` (167 lines, 11 levels deep) is not split: it goes
with the panel, and with it the second constant called `RAIL_WIDTH`: here it is 240,
in `theme.rs` it is 52 and means the navigation. The file list builds a row for
every changed file on each frame (`files.rs:468`): draw only the visible ones,
with the same list element as the inbox. B7.

**Verify:** files tests; `diff_scroll_fps` on the 10,000-line diff stays at
120 or more (one bench run).

**As built (2026-12-24):** in two pull requests, the file list and the comments.

- No folder rows in the file list: the folder stands beside each name, and the
  files keep the order of the patch, so a folder's files are together. With
  one row height the list can draw only the rows in view.
- While the file list stands in for the queue, `j` / `k` and the arrow keys
  step through the files.
- Under 1000 px a button in the action bar opens the list over the diff. A
  click on a file, on the diff or Esc closes it. An item's own tab has the
  list beside the diff, with "Thread" as the way back.
- The toolbar over the diff is gone. Viewed is in the header of each file, the
  split button is in the action bar, and Comment is there only while lines are
  selected.
- A thread also folds to one row when the patch does not have its line. A
  thread on a file that is not in the patch is above the diff, with failed
  changes and "More threads on GitHub."
- The checks are in the thread only.
- The bar to undo "Done all" belongs to the queue, so it is out of sight
  while the diff is open. Its time still runs.
- `composer` is shared by the reply bar, the reply to a thread and the box of
  a new comment.
- What the kit's `Diff` does not let us change (no change in `vendor/`): the
  thin line above and below a comment; the line under a file header; no gap
  after a file and no space under the last one; its own notice at a binary or
  empty file. Its rows are as wide as the longest line, so headers and cards
  are limited to the pane, and in split view the right half of a long diff
  (with the comments in it) has to be scrolled to. The branch of a comment
  starts at a fixed place, because the width of the line numbers is private.
- Bench against `refresh-thread`, 4 runs each, medians (base, new):
  `diff_scroll_fps` 213 / 240, `search_p95_ms` 15.8 / 14.9, `launch_ms`
  402 / 441. `app_startup_ms` passes with both builds in the first run of a
  series (59 / 55) and can miss its budget of 70 with both in a warm run
  (69-72 / 75-81); the CPU probe is slower in the same runs.

### 6. Repository page and empty panes

Files: `views/repo.rs`, `views/mod.rs` (`empty_state`).

- Repository: one sheet with two columns and no cards. The colour picker moves
  into `⋯`. Languages use GitHub's language colours.
- Empty reading pane: the logo's line, one sentence and the key hints.
- "Inbox is empty": the branch joins the stem. The 14 users of `empty_state`
  get the new look; their texts stay.

**Code quality:** `overview_element` (120) becomes the two columns, each a list
of `section`s. A colour that cannot be saved is reported: `repo_color.rs:27`
ignores the failed write today.

**Verify:** repo tests; captures of every empty state.

**As built (2026-12-24):**

- The commits are the left column, on the line of the logo. Growth, languages,
  releases and contributors are the right one; it goes under the commits when
  there is no room beside them.
- The open pull requests and issues are two links at the top ("doors") that
  open the lists filtered to the repository.
- The top row stays while the page scrolls: what sync gets, Pin, Open on
  GitHub, and `⋯` with the colour.
- The language colours are a table in `views/repo/languages.rs`, from GitHub's
  linguist. A language that is not in it is grey.
- The pinned repository is lit in the sidebar while its page is open. The
  mockup has this; the plan did not say it.
- Empty panes are in `views/empty.rs`. The line has four forms: it turns to
  the text (every plain empty state), a second branch goes to the key hints
  (nothing selected), a branch joins it (Inbox is empty), or it only runs
  through (beside a list that has nothing for its filter).
- Beside a list the reading pane says why the list is empty, and the list
  column stays blank. Only a filter without a result is said in the list,
  with its "Clear filter" button.
- With nothing selected the reading pane says what is in the list: "4 unread
  of 9 in the inbox", "519 items in Pull requests", "12 items with this
  filter".
- A pane that loads shows its text without the line, which would only flash.
- `commit_row` and the file list share `stem_gap`; the empty panes share
  `kbd` with the palette and the recent items.

### 7. Everything else

Home, Search, Explore, Repositories, Settings, Appearance, command palette,
recent items, sign-in, merge dialog, menus and context menus. No new layouts:
apply the sheet, the row style, `raised` + `shadow`, and remove the lines
(`rg "border_[rblt]_1"` found 21 in 13 files before the refresh; each one left
needs a reason).

**Code quality:** split `render` in `signin.rs` (137) and `recents.rs` (119).
`merge_batch.rs:184` ignores a failed write of the merge method; report it.

**Verify:** a capture of each screen in dark and light.

**As built (2026-12-24):**

- Home, Search, Explore, Repositories, Settings and the menus had the new look
  from steps 1 to 3. What changed here are the dialogs and two bars.
- Palette and recent items have no lines around the list and share the line at
  the bottom (`popup_footer`). The line under the palette's text field is
  drawn by the kit's `Command`, which has no option for it. The picked recent
  item is a fill, as in the palette, not a ring in the accent colour.
- Appearance, sign-in and the merge dialog share `dialog_title`. The merge
  methods are the toggle of Appearance, so `segment` moved to `parts.rs` after
  all; the toggle in the action bar keeps its own size.
- The note about repositories pinned by the app, and the picker for labels and
  assignees, were bars over the full width with a line below. Both are boxes
  now; the picker is as wide as the thread.
- One `border_[rblt]_1` is left: beside the file list in an item's own tab
  (`reading.rs`). It has the colour `edge`, for High contrast.
- Not in the plan: a pin, and the choice of what is synced, also ignored a
  failed write. They are reported now, like the merge method.

### 8. Close

- `DESIGN.md`: a "Layout and colour" section (frame, sheet, ladder, state
  colours, no lines) and the changed navigation rules.
- One full bench run against the budgets.
- Measure the table in "Code quality" again and write the result there. List
  what stayed over 100 lines and why; do not split just to reach the number.
- `docs/HANDOFF.md`, then a new thread for plan 2.

**As built (2026-12-24):**

- `DESIGN.md` has "Layout and colour", and its navigation rules say what the
  app does now. The README named the footer; it names the sidebar.
- The measured table is in "Code quality".
- The full bench run is from 2026-12-26: no budget was missed. `main` at
  `93e9983` (the refresh and the sync decisions) ran against the top of the
  sync stack (`daed220`), in 6 alternated rounds on AC power, with a fresh copy
  of the seed for each run and no other build running. Medians:

  | | Budget | `main` | Top of the stack |
  |---|---|---|---|
  | `launch_ms` | 600 | 234.6 | 238.1 |
  | `app_startup_ms` | 70 | 42.0 | 42.7 |
  | `open_cached_item_ms` | 30 | 5.9 | 6.0 |
  | `switch_tab_ms` | 8 | 4.1 | 4.1 |
  | `search_p95_ms` | 30 | 11.4 | 11.2 |
  | `diff_scroll_fps` | 120 | 240.0 | 240.0 |
  | `animation_fps` | 120 | 238.1 | 232.9 |

  - The differences are smaller than the spread between rounds.
  - `app_startup_ms` was 40.3 to 47.1 in every round. The 75-81 ms seen after
    step 5 did not come back; why it was higher then is not known.
  - Not counted: a warm-up run of each new program (only `launch_ms` was over,
    695 and 785, as at each first start of a new file), and one round that
    another process disturbed (26 % CPU at its start). It was repeated.

## Risks

- **The footer owns the sign-in flow.** That is why step 2 moves the logic
  first, unchanged, with its tests. Stop if a sign-in test needs a new
  expectation.
- **Kit parts draw their own lines** (title bar, resize handle, diff header).
  Prefer an option or a colour set to transparent. Ask before changing
  anything in `vendor/`.
- **Contrast.** A failing contrast test means the palette changes, not the
  test.
- **Clean-up hides a change.** Moved code and new look in one commit cannot be
  reviewed. If a move needs a changed test, it is not a move: stop and look.
- **Size.** Steps 2, 4 and 5 are the largest. If one grows past about 1,000
  changed lines, moved lines not counted, split it. The clean-up commits can
  then go in first as their own pull request.
