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

- **No tab strip or split panes:** the sidebar/rail holds primary views; the
  title bar holds `Back` (`Alt+Left`), `Forward` (`Alt+Right`), and `Recent`
  (`Ctrl+Tab`).
- **History and breadcrumb:** opening a standalone PR or issue from a list
  pushes onto the history stack and shows a quiet `← <Back label> /` breadcrumb
  on the path line; `Esc` (when reply/pickers are closed) returns to the
  previous view.
- **Recent switcher (`Ctrl+Tab`):** opens a centered modal listing recent views
  and PRs in MRU order, pre-selecting the previous item so `Ctrl+Tab` then
  `Enter` bounces back. PRs with unsent inline review drafts show an amber
  draft badge and stay pinned in the list; the sidebar also shows a subtle
  unsent-draft indicator.
- **PR stream and `Thread | Diff`:** in Thread mode, Checks and Commits sit as
  inline collapsible strips aligned with the conversation column (`24 px` left
  inset, `860 px` max width). Checks auto-expand when any check fails and stay
  collapsed when passing; Commits stay collapsed until opened. `Diff` switches
  to the full file diff view (`D` toggles Thread and Diff).

