# Handoff: the sync phase is built, the stack waits for its merge (2026-12-26)

Current state only. Older notes: `docs/handoff/archive/2026-12-24.md` (slow
launch, the refresh), `2026-12-17.md` (bench conditions, gotchas) and
`2026-12-10.md`.

## Done

- Plan 1, `docs/design/refresh-plan.md`: merged. Its bench run is done.
- Plan 2, `docs/design/sync-plan.md`: steps 1-8 are built, in the open stack.
- On top of it: the faults of #66-#70 and #75, four more (#80-#83), version
  0.2.0 with an installer, and the icon in the system tray.
- The stack was reviewed as a whole and the installer was tested, see below.

## Next

1. Merge the stack.
2. Update the installed copy.
3. Plan 3, `docs/design/motion-plan.md`: a draft; it starts with a prototype.
   New thread, after the merge.

## Merge order

Bottom to top, each with "Create a merge commit", like the stacks before:

#58, #59, #61, #62, #63, #64, #65, #71, #72, #73, #74, #76, #77, #78, #79,
#80, #81, #82, #83, and last the pull request of `stack-review`.

- Change the base of each one to `main` just before its merge. #58 still points
  to `sync-decisions`, which is merged (#57).
- Delete the branches after the last merge. A deleted base can close the pull
  request above it.
- "Closes #…" works only in a merge to `main`. #71-#77 close #66-#70 and #75.
- Do not squash: each branch contains the commits of those below it.

## For the user to check

1. **Close Forkline before the first update.** The installed copy is from before
   #79 and does not tell Setup that it runs. Setup then stops at "DeleteFile
   failed; code 5": close Forkline and choose "Try again". Later updates say
   "Forkline is running".
2. After the merge, build the app and the installer (README, "Installer") and
   install it over the old one.
3. With the real account: close and reopen an issue, comment, mark a
   notification as done and undo it. Look at the tray (`Ctrl+J`) while they go
   out.
4. A click on the icon in the system tray, "Show Forkline" and "Quit" with the
   mouse.

## Tested on 2026-12-26

**Bench** (`main` before the stack against its top): no budget missed, no
measurable difference. Table: step 8 of `refresh-plan.md`.

**Installer**, with a copy of `installer/forkline.iss` that had its own AppId,
name, folder and Start menu entry: fresh install, install of 0.2.0 over 0.1.0
while the old version ran, the message while the app runs (window open, hidden
in the tray, and in the uninstaller), uninstall. The new version opened a
database of the old one (migrations 0014-0017): all 639,059 rows were kept. Not
covered: the real AppId and entry, a start from that entry or from "Launch
Forkline", SmartScreen, a PC without the Visual C++ runtime.

## Known faults, not fixed

- **A comment or review can be sent twice.** If GitHub took it but the answer
  was lost (network, timeout, a crash in between), the queue sends it again.
  This is older than the stack. A fix changes the queue, so ask first.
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

## Open decisions

- Whether the queue may change to keep a comment from being sent twice.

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
- Migrations 0014-0017 are in the installed copy: never edit them.
- Stack, bench rules, `ViewRef` names: see "Gotchas" in the 2026-12-17 archive;
  all still hold.

## Read first

- `AGENTS.md` (Checks)
- `DESIGN.md` (Navigation rules, Sync and activity)
- `docs/design/motion-plan.md`, `docs/research/gpui-animation.md`
