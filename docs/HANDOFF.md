# Handoff: visual refresh, step 8 is next (2026-12-24)

Current state only. Older notes: `docs/handoff/archive/2026-12-17.md` (G0-G5,
multi-account steps 1-4, full "Not investigated" bench notes) and
`docs/handoff/archive/2026-12-10.md`.

## Done

The multi-account phase, `docs/design/multi-account-plan.md` steps 1-6, is all
merged on `main` (PRs #35, #36, #37, #39, #41, #42; the last two on
2026-12-19). Each step's "As built" note is in the plan. ADR:
`docs/adr/0002-one-database-per-account.md`.

Merged since then:

- PR #43: full CPU speed at launch (see "Slow launch").
- PR #44: CI checks and review rules.
- PR #45: the cleanup plans that were still open, `plans/README.md`.
- PR #46: the only account can be removed.

## Next

Three phases, in this order, one thread each.
Each plan also has a "Code quality" part: clean-up happens in the step that
changes the code anyway, not as a phase of its own.

1. `docs/design/refresh-plan.md`: new look and colours. Agreed. **Steps 1
   (Colours), 2 (Window frame), 3 (Lists), 4 (Thread), 5 (Diff), 6
   (Repository page and empty panes) and 7 (Everything else) are done**, each
   step on its own branch on top of the one before (`refresh-frame`,
   `refresh-lists`, `refresh-thread`, `refresh-diff`, `refresh-comments`,
   `refresh-repo` and `refresh-rest`); what differs from the plan is in their
   "As built" notes. **Step 8 (Close) is next.**
2. `docs/design/sync-plan.md`: sync, engine and interface. Draft; S1-S3 are open.
3. `docs/design/motion-plan.md`: animations. Draft; starts with a prototype.

## Not tested: two accounts on real GitHub

Only the tests cover adding, switching and removing accounts. The user has no
second GitHub account, so this is not a task for them. If one becomes
available:

1. Add the second account, switch between the two, sign out of each.
2. Remove one account, add it again, then remove the other, so that the root
   (first) account is removed once too. Last, remove the only account left:
   an empty, signed-out one shows.
3. After each removal, check that its `dev.forkline.app` / `github:<id>` entry
   is gone from Credential Manager.

## Slow launch (PR #43, 2026-12-19)

1. Done: `fl-bench` prints whether the app window had the foreground, and the
   CPU speed a new process gets against full speed.
2. Done: the cause was the CPU, not the window activation. Windows ran the
   app on the efficiency cores (logical CPUs 16-27 of the i7-14700HX) for the
   whole launch when it was started from a background process, such as a bench
   run by an agent. Evidence:
   - In the old bench logs every phase of a slow launch is 3-4 times slower,
     also `main`, which runs before there is a window.
   - Of fresh test processes, 22 of 22 default ones ran on efficiency cores,
     22 of 22 that opted out of power throttling on performance cores.
   - The fix (`fl_win::set_full_speed` from `main` to the first frame), 5
     alternated rounds: median `launch_ms` 1300 -> 451, `app_startup_ms`
     190 -> 59; the other budget values did not change.
   Not tested: whether a launch by hand (Start menu, Explorer) was ever slow.
   The time before `main` (about 115 ms, 35 in a fast run) stays slow; the app
   cannot change it.
3. Done: the `test_support::wait_for` timeouts come with the same slow cores.
   With the old 2 s limit put back, the fl-app tests timed out in 3 of 8 runs
   on the efficiency cores (21-24 s a run) and in 0 of 12 at full speed
   (16-18 s). The 10 s limit stays; no timeout occurred with it. Not
   explained: full-speed runs were 7-10 s on 2026-12-13.

The 30 fps rounds: not seen in these runs; the app was in front in all of
them. If one occurs, the `foreground:` line now shows whether it was not.

## Open decisions

- None. Decided 2026-12-24: the only account can be removed (built, see the
  plan's step 6), and the untracked `audit/` and `ui/` are deleted.

## Gotchas

- Remove account: `Db::close` (`crates/fl-db/src/lib.rs`) swaps each
  connection for an empty in-memory one, because old views may still hold
  the store. Reads after it fail; that is expected.
- `Store::stop` (`crates/fl-app/src/store.rs`) is the only way the engine
  loops end; stop them before `Engine::sign_out`, which waits on the
  identity lock a running `verified_token` holds.
- `--offline` and bench runs never write `accounts.json`, so they hide
  "Remove account…" (`Accounts::can_remove`). Tests call `Accounts::persist`.
- Stack, migrations, bench rules, `ViewRef` names: see "Gotchas" in the
  2026-12-17 archive; all still hold. Read the bench conditions there before
  any bench run.

## Read first

- `AGENTS.md` (Checks)
- `docs/handoff/archive/2026-12-17.md` (Not investigated, Gotchas)
- `crates/fl-bench/src/main.rs`, `bench/budgets-gpui.json`
