# Handoff: G5 code reuse (2026-12-13)

Current state only. The full log of Phases 0-1, G0-G4, G5 step 1 and the own
icons (bench tables, per-step notes, older open decisions) is in
`docs/handoff/archive/2026-12-10.md`.

## Done

All on `main`, except G5 step 4 (its PR is not merged yet).

- G0-G4 (last: PR #25, G4 step 5, frame-rate gap inconclusive).
- G5 step 1, shared time text, empty states, `Load<T>`, fading hovers (PR #26).
- G5 step 2, fl-db query helpers, `crates/fl-db/tests/common/mod.rs` (PR #27).
- Rail polish (PR #23) and own icon set with two list styles (PR #28; drawing
  rules in `DESIGN.md`, "Icons").
- Plan 011 (PR #30): GitHub links and row menus, panes that fit narrow
  windows, faint text at 4.5:1, a 6 s undo for Approve. Benched 2026-12-13
  against `0366714`, 12 alternated rounds: median `diff_scroll_fps` 225 and
  229 in the two sets of six. One round missed the fps budgets in the slow
  mode (see "Not investigated").
- G5 step 3 (PR #31): typed data-change scopes
  (`fl_types::Scope`, a bit set shared with fl-sync) and one subscription
  helper, `store::on_change`, at all 12 sites. No behaviour change. Benched
  2026-12-13 against `08de34e`, 6 alternated rounds, app in the foreground:
  no budget missed, median `diff_scroll_fps` 240 on both.
- G5 step 4 (branch `g5-step4-rows`): the Queue (Home, Inbox, PRs, Issues,
  Reviews) pages, reloads and filters through the shared `Rows`. Any view
  with a `Rows` implements `HasRows`; flat lists also `FlatList`. The Queue's
  drawing code is in `views/queue/render.rs`. Also plans 001 (one set of UI
  test helpers) and 002 (the Queue shows read failures). Benched
  2026-12-13 against `18c0121`, 8 alternated rounds: median `app_startup_ms`
  45.6 (base 44.0), `launch_ms` 258 (258), `diff_scroll_fps` 240 (240). Every
  budget miss was a slow launch or a round with the app window not in front
  (see "Not investigated"), on both builds. Read a first frame's rows and
  totals on one connection (`Rows::load_now_with`): two `db.read` calls use
  two readers, and startup was 6-10 ms slower.

## Next

1. G5 step 4: merge its PR.
2. G5 steps 5-6 (fl-sync paging, `fl-ui` crate), one branch and PR per step.
3. After G5: the multi-account phase. Plan it before code (schema change).

## Open decisions

None.

## Not investigated

- UI tests that wait for the engine (`test_support::wait_for`, 2 s limit) can
  time out when the machine is slow: on 2026-12-13, a different test each
  time, only in fl-app runs of 19 s or more (normal: 7-10 s).
- Slow launch in the G5 step 1 bench (2026-12-07): 1.17-1.69 s on both the
  base and the new build; earlier notes had 243-292 ms.
- The bench's slow mode (30 fps, sometimes search p95 about 65 ms). Likely
  cause, not proven: GPUI caps an inactive window at 33.3 ms per frame
  (`inactive_frame_interval`). On 2026-12-13 it hit 3 of 6 base and 1 of 6 new
  rounds while the foreground window was not recorded, and 0 of 14 runs with
  the app window in the foreground. Have `fl-bench` record or require that.
  The step 4 bench agrees: 30 fps only in rounds that lost the foreground
  (1 base, 1 new).
- Slow launches again in the step 4 benches (0.8-1.3 s; 2 of 14 measured base
  runs, 3 of 14 new): `app_startup_ms` is then 180-196 as well.

Decided 2026-12-10: plan 003 rejected (G5 step 3 replaces it); plan 002 is
G5 step 4's first commit; the 100-rows paging rule stays (now in AGENTS.md).

Decided 2026-12-13: when a reload drops the selected row, every list selects
the row that took its place (the last row if none did).

## Gotchas

- Stack: GPUI via `gpui-kit =0.9.0` (pins gpui-pre); see
  `docs/adr/0001-gpui.md`. Do not change the stack without asking.
- Migrations (`crates/fl-db/migrations/`, 0001-0013) are additive. Never edit
  a shipped one.
- Keep fake fixtures and SQLite files out of Git. Use `--data-dir` to keep
  fixture DBs away from the real user DB.
- Each feature's reads live in its `fl_db::queries` module; every list query
  must use an index (the `query_plans` test checks it). After a
  write, emit its `Scope` (`Store::emit_changed`) so views reload; views
  subscribe with `store::on_change`.
- Never rename `ViewRef` variants (`crates/fl-app/src/view_ref.rs`): saved
  layouts (settings key `gpui_layout`) hold them.
- Notification ids in test seeds must be numeric: the action queue parses them.
- Git runs with credential helpers off and the token only in `GIT_CONFIG_*`
  env vars (`crates/fl-git/src/lib.rs`). Git for Windows is required.
- Bench: `fl-fake --data-dir <seed>`, copy the seed per run, then
  `fl-bench gpui --app <exe> --data-dir <copy>` from the repo root (it reads
  `bench/budgets-gpui.json` by relative path). An empty data dir hangs it.
- Bench conditions: AC power checked per run, no other `forkline*` /
  `fl-bench` process and no other build running, at least 5 alternated rounds
  against a base build. The first run of a new exe can miss launch; rerun.
- 120 fps or more is good enough (user, 2026-12-01). Do not chase gaps above it.
- On the dev machine, older builds and bench reports live outside the repo in
  `cargo-target/` under the user profile on C: (D: was full in November;
  303 GB free on 2026-12-10). Build into `target/` now, per AGENTS.md.

## Read first

- `AGENTS.md` (Checks)
- `docs/design/g5-reuse-plan.md`
- `docs/adr/0001-gpui.md`
- `crates/fl-sync/src/sync.rs` and `github.rs` (step 5)
