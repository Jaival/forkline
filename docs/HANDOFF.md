# Handoff: slow launch is next (2026-12-19)

Current state only. Older notes: `docs/handoff/archive/2026-12-17.md` (G0-G5,
multi-account steps 1-4, full "Not investigated" bench notes) and
`docs/handoff/archive/2026-12-10.md`.

## Done

The multi-account phase, `docs/design/multi-account-plan.md` steps 1-6, is all
merged on `main` (PRs #35, #36, #37, #39, #41, #42; the last two on
2026-12-19). Each step's "As built" note is in the plan. ADR:
`docs/adr/0002-one-database-per-account.md`.

Not yet confirmed: the try by hand on real GitHub (see "Next", A).

## Next

A. By hand, the user (needs a second GitHub account):

1. Add the second account, switch between the two, sign out of each.
2. Remove one account, add it again, then remove the other, so that the root
   (first) account is removed once too. The only account cannot be removed.
3. After each removal, check that its `dev.forkline.app` / `github:<id>` entry
   is gone from Credential Manager.

B. The next phase, slow launch (agreed 2026-12-19, not started):

1. Make `fl-bench` (`crates/fl-bench/src/main.rs`) record whether the app
   window is in the foreground during a run. This also tests the likely cause
   of the 30 fps rounds: GPUI caps an inactive window at 33.3 ms per frame.
2. Find the cause of the slow launches, then fix it.
3. Find why UI tests that wait for the engine (`test_support::wait_for`) time
   out on a slow machine. The limit went from 2 s to 10 s on 2026-12-15; the
   cause is not known.

What is known about the slow launches (details in the 2026-12-17 archive, "Not
investigated"):

- Slow: `launch_ms` 0.8-1.7 s and, where noted, `app_startup_ms` 180-196
  (budgets 600 and 70). Other benches: `launch_ms` about 245-340,
  `app_startup_ms` about 45-60.
- Base and new builds both have them, in some benches in every round, so no
  single change is the suspect. First seen in the bench of 2026-12-07.
- Lead, not proven: the one fast round of the 2026-12-16 bench was a round in
  which the app window never got the foreground. The slow launch may come with
  the window activation.

## Open decisions

- Removing the only account: left out (the window needs one; sign out keeps
  the cache). About 30 lines. See the plan's "Left out, ask first".
- Untracked `audit/` and `ui/` in the repo root: keep, commit or delete is the
  user's choice. Leave them until then.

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
