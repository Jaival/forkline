# Plan 3 of 3: motion

Date: 2026-12-24. Status: approved on 2026-12-29 with the prototype
(`prototypes/motion.html`); steps 1 to 4 are done, step 5 is next. It animates the
timeline of plan 1 and the sync ring of plan 2.

Background: `docs/research/gpui-animation.md`. Current helpers:
`crates/fl-ui/src/motion.rs`, `crates/fl-app/src/motion.rs`.

## Goal

Forkline gets motion that only Forkline can have. The idea is the logo: **a
line that grows, and branches that leave it and join it again.** That is also
what a pull request does. Everything else stays short and quiet, so the line
stands out.

## Rules

- Motion explains something: where a thing came from, where it went, what
  changed. If it explains nothing, it goes.
- It never makes you wait. Input works during every animation, and a new
  action cuts the old one short.
- Things you do a hundred times a day (move with `j` / `k`, open, switch) take
  120 ms or less. The larger moments are rare: merge, approve, inbox empty.
- Nothing loops, except while something is running, and that at 30 fps at
  most.
- No motion while scrolling, and none on the diff text.
- Windows' "Animation effects: off" shows the end state at once. GPUI's own
  animation calls do this already; code that draws the line by hand must check
  `cx.reduce_motion()`.

## What GPUI can do

- It moves, fades and resizes elements. It cannot scale or rotate them, only
  icons and images. No animation here needs more.
- The line is drawn with `canvas` and `PathBuilder`. There is no "draw this
  path to 40 %", so a helper works out the part of the stem and curve to draw.
- Every animation redraws the whole window each frame. The cost is that of the
  screen below it; the budget is 120 fps (`bench/budgets-gpui.json`).
- Animation state is lost when an element leaves the screen. In a scrolled
  list an event would play again each time it comes back. So the conversation
  keeps the set of events that are new and have not played yet.

## Code quality

- Views name an animation, they do not build one: durations, easing and the
  line geometry live in `fl-ui/src/motion.rs`. A view with its own
  `Animation::new` or a plain millisecond number is a review finding.
- An overlay's exit animation goes through `Overlay` (plan 1), a floating bar
  uses `floating` (plan 1). No view keeps its own `Exiting` for these.
- An animation that needs a flag in three or more places is dropped or made
  simpler.

## The animations

Decision, 2026-12-29: all 20 stay, at the durations below. The prototype shows
each one; its source is the reference for order and overlap (`at` and `d` are
parts of the duration).

| # | Versions in the prototype | Chosen |
|---|---|---|
| A4 | From the button, only at the line | Only at the line: a stroke across the whole pane distracts |
| C1 | Short slide (40 px and a fade), full slide | Short slide: it happens often |

C2 is the one to watch: it plays on every `j` / `k`. If it reads as flicker in
the app, it goes.

**A. The line (what makes it Forkline)**

| # | When | What you see | ms |
|---|---|---|---|
| A1 | A pull request opens | The stem grows down from the title; the visible branches come out one after the other | 240 |
| A2 | Something new arrives while you read | The stem gets longer, a branch bends out, its dot lands, the text fades in | 280 |
| A3 | You merge | The branch bends back and joins the stem, which turns the merged colour from there | 420 |
| A4 | You approve | A branch grows out of the line; its dot lands and the check mark draws itself | 320 |
| A5 | The last inbox item is done | The branch joins the stem on the empty page, once | 500 |
| A6 | First sync after sign-in | The logo's line fills as repositories arrive | 260 a step |

**B. Lists**

| # | When | What you see | ms |
|---|---|---|---|
| B1 | Done, snooze | The row slides to the side and the gap closes | 140 |
| B2 | Undo | The gap opens and the row comes back | 140 |
| B3 | `j` / `k`, click | The selection glides to the next row. When you hold the key it jumps | 90 |
| B4 | A new notification | The row opens at the top. If you are scrolled down nothing moves; a count shows | 160 |
| B5 | You read an item | The dot shrinks, bold turns to normal | 120 |

**C. Places**

| # | When | What you see | ms |
|---|---|---|---|
| C1 | `D`, Thread to Diff | The inbox list leaves to the left, the file list enters from the right, 40 px with a fade; back is the reverse | 160 |
| C2 | Next or previous item | The new title and text fade in 6 px from the side you move to | 110 |
| C3 | Checks, commits, a resolved comment open | Height grows from the line | 140 |
| C4 | Reply opens | The bar grows into the text field in place | 160 |

**D. Small ones**

| # | When | What you see | ms |
|---|---|---|---|
| D1 | A file is marked viewed | The check mark draws itself, the progress moves | 160 |
| D2 | Checks run | The ring fills by finished checks; at the end it closes to a check mark or a cross | 200 a step |
| D3 | Sync | The avatar ring moves to the new value and fades when done | 260 a step |
| D4 | The theme changes | Colours blend | 180 |
| D5 | A number changes (unread, checks) | The new number slides in | 120 |

D4 changes every colour in the app in one step today. It is only worth doing
if blending the palette in one place is enough. If each view has to help, it
goes.

## Steps

### 1. Prototype (done)

`prototypes/motion.html`: all 20 on the approved layout, with a speed control.
The choices are under "The animations". It runs in a browser, so it says
nothing about the frame rate in GPUI.

### 2. Tools (done)

In `fl-ui/src/motion.rs`:

- Names for the new durations and the easing next to the existing ones.
- `line`: the stem and branch geometry and how much of it to draw. One
  function, used by the timeline, the empty page and the logo.
- `Collapse`: an element whose height goes to or from 0.

Bench: `anim_line`, `anim_row` and `anim_swap` next to the present steps in
`bench.rs`.

**Verify:** unit tests of the geometry (0, half, whole); reduced motion gives
the end state; `animation_fps` 120 or more.

As built: `play` runs an animation once with plain time, and `stage` /
`stage_join` cut that into the overlapping parts of the prototype. `Line` has
one curve for every branch and one for every join. The empty page still draws
its own lines; A5 moves it to `Line`. `Collapse` takes a progress from
`presence` or `ease_to`. A `list` caches the heights of its rows, so C3 has to
call `remeasure_items` on each frame. The bench draws a scene over the app
(`fl-app/src/bench/scene.rs`); a step that ships the real animation can start
that one instead.

### 3. The line (A) (done)

Order: A2 and A1 (timeline), A5, A4, A3, A6. The dot and text of A1 must be
readable from the first frame: only the line grows, the text does not wait.

**Verify:** scrolling away and back plays nothing; `open_cached_item_ms` is
not worse (the first frame already has the text).

As built: `Once` (`fl-ui/src/motion/once.rs`) is a clock for drawings that
span several rows: it starts at the first draw and never plays twice. The
conversation keeps one for the opening (A1) or for the keys of the new entries
(A2); more than 3 new entries at once do not play. The key of an event is its
kind, actor and time, because its row ID changes with each sync. An approve or
a merge is drawn from the local state, and the entry that GitHub sends later
does not play again. A merge says "Merged into main" until GitHub's event
names who did it. The first sync page (A6) shows while nothing is selected,
and goes away with the last repository.

### 4. Lists (B) (done)

The list is virtual and its rows come from the database. A removed row stays
as a copy for 140 ms while its height goes to 0. More than three rows at once
(batch done, a reload) do not animate.

**Verify:** quick `e e e` handles three different items; Undo in the middle of
B1; holding `j` on 10,000 rows stays at the display rate.

As built: `queue/moving.rs` compares the old and new list and keeps what left
(`Gone`) and what came, on one clock. A new change starts from the present
heights, so `e e e` and Undo do not jump. A scrolled list keeps what is on
screen in place: rows above it change without motion, and new notifications
count in the "N new" button, which goes to the top. The selection tint (B3) is
drawn once for the whole list, not per row, and glides in every list, not only
the inbox. A second move within 90 ms jumps. The bench step `hold_j` holds `j`
on 10,000 rows.

### 5. Places and small ones (C, D)

**Verify:** `D` pressed twice quickly ends in Thread; focus and keys work
during C1 and C4.

### 6. Close

`DESIGN.md` gets a "Motion" section: the rules and the final table. Bench run,
`docs/HANDOFF.md`.

## Risks

- **It gets in the way after a week.** That is why the frequent ones are 90 to
  160 ms and the prototype has a real-speed setting. When in doubt, shorter.
- **Frame rate on the large diff.** C1 redraws the diff on each frame. If it
  drops below 120 fps, only the list moves and the diff appears at once.
- **Wrong moment.** A3 and A4 play when the user acts, before GitHub answers.
  If GitHub refuses, the line goes back and the message from plan 2 says why.
