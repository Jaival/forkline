# Handoff: 0.2.1 is released, motion is in progress (2027-01-01)

Current state only. Older notes: `docs/handoff/archive/2026-12-26.md` (the sync
stack, installer test), `2026-12-24.md` (slow launch, the refresh),
`2026-12-17.md` (bench conditions, gotchas) and `2026-12-10.md`.

## Done

- Plans 1 and 2 (`refresh-plan.md`, `sync-plan.md`) are merged, and so is the
  whole stack.
- `docs/design/release-plan.md`, step 1: a tag `v*` builds, tests and drafts
  the Windows installer. 0.2.1 is published. A release stays a draft until the
  user publishes it.
- Plan 3, `docs/design/motion-plan.md`, step 1: the prototype. The user keeps
  all 20 animations; the plan has the chosen versions and durations.
- Step 2: the tools in `crates/fl-ui/src/motion.rs` (durations, `play`,
  `stage`, `Line`, `Collapse`) and the bench steps `anim_line`, `anim_row` and
  `anim_swap`.
- Step 3: the line (A1 to A6) in the timeline, the empty page and the first
  sync page. "As built" in the plan has the details.
- Step 4: the lists (B1 to B5), in `views/queue/moving.rs` and `views/rows.rs`,
  and the bench step `hold_j`.

## Next

1. `motion-plan.md` from step 5 (places and small ones).
2. After motion: `release-plan.md` from step 2 (CI on Windows, macOS, Linux).
3. The merged branches on GitHub are not deleted yet.

## Known faults, not fixed

- A comment, review or reply whose answer was lost is looked up on GitHub
  before it goes out again (`queue::lookup`, `queue::find`). Undo in that wait
  still gives the text back although GitHub may have it.
- The sync of a repository or a search can also write an answer that is older
  than a change the user just sent. From reading the code; the next pass (up to
  5 minutes) repairs it. For the item on show it is fixed.
- `Github::pause` can replace a longer pause with a shorter one.
- A change this version cannot read, first in a group made in one go, hides the
  group in the tray until its turn comes.
- "Try again" on a label change is refused when one of its labels was deleted
  since; only "Discard" is left (#82).
- The window from the tray is rarely behind other windows (#83).

From the refresh:

- A background reload that fails while rows are on show is silent:
  `Rows::read` only sets `failed`.
- Pinned rows in the sidebar shrink in a very low window (no `flex_none`).
- `fl_ui::Toast` draws its own box, not `parts::Floating`.
- `fl-db` is an unused dependency of `fl-bench` and `fl-git`.
- The kit draws lines without an option for them: around a comment in the
  diff, under a file header, and under the palette's text field. It also
  scrolls the first file header out of view when split and unified are
  switched at the top of the diff.

## Not tested: two accounts on real GitHub

Only the tests cover adding, switching and removing accounts. The user has no
second GitHub account, so this is not a task for them. The steps, if one
becomes available, are in the 2026-12-24 archive.

## Gotchas

- `--data-dir` separates the database, not the sign-in: the app still reads
  Credential Manager (`dev.forkline.app`) and `gh`, also with `--offline`. Set
  `FORKLINE_GITHUB_TOKEN` to a dummy value for a test start; then it is the only
  source. The lock `ForklineRunning` is shared too.
- `fl-fake` writes a fake database. It is not a server; the fake GitHub exists
  only in the tests.
- Closing the window only hides the app. A script ends it by its process ID.
- Remove account: `Db::close` (`crates/fl-db/src/lib.rs`) swaps each
  connection for an empty in-memory one, because old views may still hold
  the store. Reads after it fail; that is expected.
- `Store::stop` (`crates/fl-app/src/store.rs`) is the only way the engine
  loops end; stop them before `Engine::sign_out`, which waits on the
  identity lock a running `verified_token` holds.
- `--offline` and bench runs never write `accounts.json`, so they hide
  "Remove account…" (`Accounts::can_remove`). Tests call `Accounts::persist`.
- Migrations 0014-0018 are in the installed copy: never edit them.
- Stack, bench rules, `ViewRef` names: see "Gotchas" in the 2026-12-17 archive;
  all still hold.

## Read first

- `AGENTS.md` (Checks)
- `DESIGN.md` (Navigation rules, Sync and activity)
- `docs/design/motion-plan.md`, `docs/design/prototypes/motion.html`,
  `docs/research/gpui-animation.md`
