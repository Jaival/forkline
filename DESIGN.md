# Design

## Product identity

- **What and for whom:** a local-first GitHub client for Windows 11, for people
  who work through many issues, pull requests and notifications each day.
- **Feel:** fast, calm, precise. (Inferred from the docs and the app on
  2026-12-12; not confirmed by the owner.)
- **Anchor:** the logo "Branch F": an upright stem and an accent branch that
  bends off it and ends in a dot. The commit graph is the same idea drawn over
  a whole list.
- **Constraints:** GPUI and gpui-kit (`docs/adr/0001-gpui.md`); the contrast
  tests in `fl-app`; Windows 11 window conventions; state colours keep GitHub's
  meaning (green open, purple merged or done, red closed, grey draft).

## Layout and colour

Decision, 2026-12-24: one rounded sheet on a darker frame, no divider lines,
and one ladder of lightness for every theme. The reasons, the numbers and what
was built: `docs/design/refresh-plan.md`.

### Frame and sheet

- The **frame** (`surface`) holds the title bar, the navigation and the lists.
  The **sheet** (`bg`, `parts::sheet`) holds what you read: an item, a
  repository, Settings.
- The sheet has round corners and a margin of frame to the right and below. It
  clips to a rectangle, so its content must not fill its own corners.
- Dialogs, menus, the reply bar and other parts over the page float: `raised`,
  `edge` and `shadow`, from `parts::Floating`.

### No lines

- Space, the sheet and the fill of a row separate things. Do not draw a line
  between two parts of a page or a dialog.
- A box with its own fill has a border in `edge`: a faint rim in most themes,
  a clear line in High contrast. High contrast always keeps visible edges.
- `border` and `border_strong` are for what has no other fill: a text field on
  the sheet, an outline button, a picture of a theme.
- The line of the logo is not a divider. It joins things that follow each
  other: the thread, the commits, the file list. Beside an empty pane it is
  the picture.

### Colours

Views read tokens from `Palette` and never mix a colour themselves.
`theme/derive.rs` makes each theme from a grey tint and an accent; only High
contrast is written by hand.

| Token | Use |
|---|---|
| `surface`, `bg`, `raised` | frame, sheet, floating |
| `hover`, `selected` | rows on the frame and the sheet |
| `highlight` | the hovered or picked row on `raised`, and buttons |
| `code` | code blocks |
| `stem` | the line of the logo, a switch that is off |

- **Colour means state:** open is green, merged or done is purple, closed or
  failed is red, pending is amber. These are the same in every theme of a mode.
- **The accent** marks where you are, what is unread, and the main button of a
  view.
- A repository has a dot in its own colour, which the user can pick. The dots
  stay away from the accent, so the two are not mixed up.
- Contrast is tested for every theme and every hue: text 7:1, quiet text and
  states 4.5:1, accent 3:1. If a test fails, change the palette, not the test.

### Sizes

Text sizes are `fl_ui::scale` (`TextScale`), and what has to grow with the text
uses `scaled`. Shared heights and margins are constants in `theme.rs`; shared
parts are in `parts.rs`. A shared part needs two real users.

## Icons

Decision, 2026-12-12: Forkline draws all its icons itself: navigation, GitHub
states, and general actions such as copy, close and settings. Prototype with all options: `docs/design/prototypes/icons.html`.

| Option | Result |
|---|---|
| A. Tabler for everything | Rejected: correct, but any app can have it. |
| B. GitHub's Octicons | Rejected: looks like GitHub, not like Forkline. |
| C. Branch (own) | Built. The default list style, and all navigation icons. |
| D. Commit graph (own) | Built. The second list style. |

The list style is a setting (Appearance, Icons; key `list_icons`). It changes
lists, tabs and the reading header. Navigation icons are the same in both.

### Drawing rules

- 16 px grid, 1.5 px lines, round caps and joins.
- Two parts: the **stem** is the object (house, tray, book), the **branch** is
  one part that bends off and ends in a solid dot. Exceptions: Explore has a
  compass needle, Starred a filled star.
- General actions keep the shape everyone knows. They get the dot only where it
  means something: the origin of an external link, a slider's knob, the marked
  day, the star beside the moon.
- Collapse and expand the sidebar: the stem with an arrow to or from it. Theme:
  a solid sun, or a moon with the dot.
- One colour at rest. A selected navigation icon has the logo's two: stem in
  the text colour, branch in the accent.
- Commit graph: a square is a pull request, a circle is an issue. Solid is
  merged or done; a dashed outline is a draft; a cross is closed without a
  merge. Shape carries the state, so colour is never the only sign.
- The line joins rows of one group and stops at a group heading.

To change a drawing: edit `crates/fl-app/assets/icons/draw.py` and run it. Do
not edit the SVG files it writes.

## Navigation and pull request view

Decision, 2026-12-15: remove workspace tabs, split panes, and the 4-tab bar
inside pull requests. Use a single active view with navigation history, a
`Ctrl+Tab` recent-item switcher, and a unified PR stream with a `Thread | Diff`
toggle. Prototype with all directions: `docs/design/prototypes/tabs.html`.

| Option | Result |
|---|---|
| Classic workspace tabs + splits + 4 PR sub-tabs | Removed. |
| Direction 1: Branch Stream | Adopted as the base shell and unified PR stream (sidebar/rail navigation, `Alt+Left`/`Alt+Right` history, inline collapsible Checks and Commits strips). |
| Direction 2: `Thread \| Diff` toggle | Adopted for switching between the PR stream and file diff (`D` shortcut + segmented control in the PR action bar). |
| Direction 3: `Ctrl+Tab` recent-item switcher | Adopted for fast switching between recent views and PRs with unsent draft badges. |

### Navigation rules

Changed on 2026-12-24 by the visual refresh.

- **No tab strip or split panes:** the sidebar holds the primary views. Under
  1000 px, or when it is collapsed, a rail of icons takes its place. The title
  bar holds collapse, `Back` (`Alt+Left`), `Forward` (`Alt+Right`), `Recent`
  (`Ctrl+Tab`) and the command field (`Ctrl+K`).
- **No footer:** the account block at the bottom of the sidebar says what sync
  does. A click on the avatar or the name opens the account menu; a click on
  the line under the name opens the activity tray. In the rail a ring round the
  avatar stands for that line. See "Sync and activity".
- **Closing the window hides it:** Forkline stays in the system tray and goes on
  syncing. "Quit" is in the menu of the tray icon, and asks first when inline
  comments or replies are not sent. Without the icon, closing the window quits.
- **History and breadcrumb:** opening a pull request or an issue in its own
  view pushes onto the history and shows `← <Back label> /` on the path line;
  `Esc` (when reply and pickers are closed) returns to the previous view.
- **Recent switcher (`Ctrl+Tab`):** a dialog with the recent views and items,
  the last one first, with the previous one picked, so `Ctrl+Tab` then `Enter`
  goes back and forth. A pull request with unsent review drafts has an amber
  badge and stays in the list; the sidebar also has a line for them.
- **Thread:** one line from top to bottom. Comments are text on the sheet;
  events, commits and checks are branches of the line. Commits and checks stay
  closed until opened; the closed row of the checks names up to two that
  failed. The reply bar floats over the end of the thread.
- **Diff (`D`):** the list of files takes the place of the list the item came
  from; `D`, `Esc` or the back link brings that list back as it was. Under
  1000 px the files open over the diff. A comment is under its line; a resolved
  or outdated thread is one row until opened.
- **Nothing selected:** the reading pane says what is in the list beside it and
  which keys work there.

## Sync and activity

Decision, 2026-12-24: one line says how sync is doing, and each change the user
waits for shows on its own. The reasons and what was built:
`docs/design/sync-plan.md`, steps 2 and 7. Mockup:
`docs/design/mockups/activity-tray.html`. The words are in
`crates/fl-app/src/activity.rs` and `sync_text.rs`.

### The line under the name

It shows one state, the first of this list that is true. The tray, when it is
open, says the same as a sentence.

| State | Words, for example | Colour |
|---|---|---|
| Signed out | "Sign in to sync" | red |
| A change was refused | "2 not saved" | red |
| Sync stopped | "Sync stopped" | amber |
| A source failed | "1 not synced" | amber |
| Another account has a problem | "bob needs you" | amber |
| GitHub's limit | "Paused until 14:30" | amber |
| Offline | "Offline", "Offline, 3 waiting" | grey |
| Changes go out | "Sending 2 changes" | quiet |
| First sync | "Syncing 2 of 5" | quiet |
| Something else runs | "Updating relay", "2 tasks left" | quiet |
| Nothing to say | "Loading…", "Not synced yet", "Up to date" | quiet |

- **Red is for the user's own changes and for signing in.** A source that did
  not sync is amber: the saved data still shows.
- The ring in the rail is full and in the colour of the state when the user has
  to know. It turns while something runs, fills up during the first sync, and
  is absent when there is nothing to say.
- An error stays until that source syncs again. Explore never counts as failed
  in the line; its own row in the tray says why it did not sync.

### The tray

- Tasks are branches on a line that rises from the avatar, the most urgent next
  to it: refused, failed, can be undone, runs, is over (for 3 seconds), waits.
  It shows three and "2 more"; four when there are exactly four.
- What the user did in one go is one task. The routine sync is no task; the
  first sync, "Sync now" and a failure are.
- A click on the line or the tray, `Ctrl+J`, or "Activity" in the account menu
  opens it: the sentence, `Sync now` (`F5`), the tasks with their actions, the
  last three that ended, and every source with its age.

### Words of a task

- Each kind of change has one text for each stage: waits, runs, over, refused.
  "Merge", "Merging", "Merged", "Not merged". Use the same verb in all four.
- The actions are `Undo` (it has not gone out yet), `Cancel` (it waits),
  `Try again` and `Discard` (GitHub refused it).
- A refused change says why, that it was undone here, and what the user can do.
