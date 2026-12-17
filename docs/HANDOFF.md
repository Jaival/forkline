# Handoff: multi-account phase done (2026-12-17)

Current state only. The earlier note (G0-G5, multi-account steps 1-4,
"Not investigated" bench notes, older decisions) is in
`docs/handoff/archive/2026-12-17.md`; the one before in
`docs/handoff/archive/2026-12-10.md`.

## Done

The multi-account phase, `docs/design/multi-account-plan.md` steps 1-6
(each step's "As built" note is in the plan). ADR:
`docs/adr/0002-one-database-per-account.md`.

- Steps 1-4 merged on `main` (PRs #35, #36, #37, #39).
- Step 5, account menu, palette commands, sign-out switches account (D6):
  branch `multi-step5-ui`, commit `d849e55`. Not pushed. Written by Gemini 4
  Neon; its Opus cross-check never ran (rate limit).
- Step 6, Remove account and ADR 0002: branch `multi-step6-remove`, commit
  `d95fad6`, on top of step 5. Not pushed. Neon cross-check: 2 reviews,
  every finding fixed.
- Checks on `d95fad6`: workspace clippy and `cargo test --workspace` pass.

## Next

1. Run the Opus cross-check on step 5 (`git diff 838d8f8 d849e55`), fix what
   holds up on `multi-step5-ui`, rebase `multi-step6-remove` on it.
2. Push both and open two PRs (step 6 based on step 5), or one PR with both
   commits if the user prefers.
3. Try it by hand on real GitHub: add a second account, switch, sign out,
   remove each (the root one too). Check Credential Manager entries
   `dev.forkline.app` / `github:<id>` go with the account.
4. Pick the next phase with the user. Candidates: the "Not investigated"
   items in the archived note (slow launch, bench foreground check, slow
   UI-test waits).

## Open decisions

- Removing the only account: left out (the window needs one; sign out keeps
  the cache). About 30 lines. See the plan's "Left out, ask first".
- Step 6 has no bench: it adds no work at launch or while drawing.

## Gotchas

- Remove account: `Db::close` (`crates/fl-db/src/lib.rs`) swaps each
  connection for an empty in-memory one, because old views may still hold
  the store. Reads after it fail; that is expected.
- `Store::stop` (`crates/fl-app/src/store.rs`) is the only way the engine
  loops end; stop them before `Engine::sign_out`, which waits on the
  identity lock a running `verified_token` holds.
- `--offline` and bench runs never write `accounts.json`, so they hide
  "Remove account…" (`Accounts::can_remove`). Tests call `Accounts::persist`.
- UI tests that wait for the engine can time out on a slow machine (archived
  note, "Not investigated").
- Stack, migrations, bench rules, `ViewRef` names: see "Gotchas" in the
  archived note; all still hold.
- Untracked `audit/` and `ui/` in the repo root are not this phase's; leave
  them.

## Read first

- `AGENTS.md` (Checks)
- `docs/design/multi-account-plan.md`
- `docs/adr/0002-one-database-per-account.md`
- `crates/fl-app/src/accounts.rs`, `crates/fl-app/src/accounts/tests.rs`
- `docs/handoff/archive/2026-12-17.md` (Gotchas, Not investigated)
