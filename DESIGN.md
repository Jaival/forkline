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
