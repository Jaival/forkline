# Plan 008: Settings are saved through one helper that reports failures

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md` — unless a reviewer dispatched you and told you they
> maintain the index.
>
> **Drift check (run first)**: `git diff --stat d9ffe8c..HEAD -- crates/fl-db/src/queries/layout.rs crates/fl-app/src/store.rs crates/fl-app/src/workspace.rs crates/fl-app/src/appearance.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P2
- **Effort**: S
- **Risk**: LOW
- **Depends on**: none
- **Category**: tech-debt (with a silent-failure fix)
- **Planned at**: commit `d9ffe8c`, 2026-11-26

## Why this matters

The theme mode, the sidebar state, the Appearance dialog choices and the tab
layout are saved to the `settings` table from four places. Each one clones
the database handle, spawns a background write and throws the result away
(`let _ = db.write(...)`). If the write fails (disk full, locked file), the
user's choice is silently lost on the next launch. After this plan there is
one function that writes a list of settings in one place and logs a failure
in the app's existing style.

## Current state

The setting queries, `crates/fl-db/src/queries/layout.rs`:

```rust
pub fn set_setting(conn: &Connection, key: &str, value_json: &str) -> rusqlite::Result<()>
pub fn delete_setting(conn: &Connection, key: &str) -> rusqlite::Result<()>
```

`Db::write` (`crates/fl-db/src/lib.rs:85-88`):
`pub fn write<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> rusqlite::Result<T>`.

The four call sites:

```rust
// workspace.rs:485-492 (set_mode)
let db = Store::global(cx).read(cx).db().clone();
cx.background_spawn(async move {
    let _ = db.write(|c| match &value {
        Some(v) => layout::set_setting(c, "theme", v),
        None => layout::delete_setting(c, "theme"),
    });
})
.detach();

// workspace.rs:510-517 (toggle_sidebar)
cx.background_spawn(async move {
    let _ = db.write(|c| {
        if open { layout::delete_setting(c, SIDEBAR_KEY) } else { layout::set_setting(c, SIDEBAR_KEY, "\"closed\"") }
    });
})
.detach();

// appearance.rs:179-193 (Done in the Appearance dialog)
let mut rows = self.choices.settings().to_vec();
rows.extend(self.fonts.settings().map(|(key, value)| (key, Some(value))));
let db = Store::global(cx).read(cx).db().clone();
cx.background_spawn(async move {
    let _ = db.write(|c| {
        for (key, value) in &rows {
            match value {
                Some(v) => layout::set_setting(c, key, v)?,
                None => layout::delete_setting(c, key)?,
            }
        }
        Ok(())
    });
})
.detach();

// workspace.rs:~686-690 (schedule_save, inside a delayed task)
cx.background_executor()
    .spawn(async move {
        let _ = db.write(|c| layout::set_setting(c, LAYOUT_KEY, &json));
    })
    .await;
```

Logging style in this app (`crates/fl-app/src/main.rs:141`, `fonts.rs:165`):
`eprintln!("forkline: cannot <verb> <thing>: {e:#}");` — use the same.

Rule from the old HANDOFF (`docs/handoff/archive/2026-12-10.md`): "Keep each feature's backend implementation in
its matching query module." So the loop over rows goes in
`fl-db/src/queries/layout.rs`; the background spawn goes in fl-app.

Conventions: one `///` doc line per pub item. No `rustfmt.toml`; do **not**
run `cargo fmt`.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Narrow | `cargo test -p fl-db` | all pass |
| Narrow | `cargo test -p fl-app` | all pass |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Full | `cargo test --workspace` | all pass |

## Scope

**In scope**:
- `crates/fl-db/src/queries/layout.rs`
- `crates/fl-db/tests/schema.rs` (one new test)
- `crates/fl-app/src/store.rs`
- `crates/fl-app/src/workspace.rs` (the 3 sites above only)
- `crates/fl-app/src/appearance.rs` (the 1 site above only)

**Out of scope**:
- The `workspace.rs` tests that call `db.write(...).unwrap()` (`:997`, `:1027`).
- `load_pinned` / `load_inbox_unread` in `workspace.rs` (reads, not writes).
- `DeleteView` / `save_view` writes (`workspace.rs:456`, `queue.rs:~393`): they
  are not settings and already check the result.

## Git workflow

- Branch: `advisor/008-settings-save-helper`
- Commit message style: e.g. `Settings: one save helper; log failed writes`.
- Do NOT push or open a PR unless the operator instructed it.

## Steps

### Step 1: `layout::set_settings` in fl-db

Add to `layout.rs`:

```rust
/// Set each `(key, value_json)`; `None` deletes the key. Stops at the first error.
pub fn set_settings<K: AsRef<str>, V: AsRef<str>>(conn: &Connection, rows: &[(K, Option<V>)]) -> rusqlite::Result<()> {
    for (key, value) in rows {
        match value {
            Some(v) => set_setting(conn, key.as_ref(), v.as_ref())?,
            None => delete_setting(conn, key.as_ref())?,
        }
    }
    Ok(())
}
```

Add a test in `crates/fl-db/tests/schema.rs`, next to the existing settings
test (around line 99, it calls `queries::layout::set_setting`). That file
imports `fl_db::{Db, migrate, queries}` and has a `fresh()` helper:

```rust
#[test]
fn set_settings_sets_and_deletes() {
    let (_dir, db) = fresh();
    db.write(|c| queries::layout::set_settings(c, &[("a", Some("1")), ("b", Some("2"))])).unwrap();
    db.write(|c| queries::layout::set_settings(c, &[("a", None::<&str>), ("b", Some("3"))])).unwrap();
    assert_eq!(db.read(|c| queries::layout::setting(c, "a")).unwrap(), None);
    assert_eq!(db.read(|c| queries::layout::setting(c, "b")).unwrap().as_deref(), Some("3"));
}
```

**Verify**: `cargo test -p fl-db set_settings_sets_and_deletes` → 1 passed.

### Step 2: `Store::save_settings` in fl-app

In `crates/fl-app/src/store.rs`:

```rust
/// Save settings on a background thread (`None` deletes the key). A failed write is logged.
pub fn save_settings(&self, rows: Vec<(String, Option<String>)>, cx: &App) {
    let db = self.db.clone();
    cx.background_spawn(async move {
        if let Err(e) = db.write(|c| fl_db::queries::layout::set_settings(c, &rows)) {
            eprintln!("forkline: cannot save settings: {e:#}");
        }
    })
    .detach();
}
```

**Verify**: `cargo build -p fl-app` → exit 0.

### Step 3: Use it at the three fire-and-forget sites

- `workspace.rs` `set_mode`: `Store::global(cx).read(cx).save_settings(vec![("theme".into(), value)], cx);`
- `workspace.rs` `toggle_sidebar`:
  `save_settings(vec![(SIDEBAR_KEY.into(), (!open).then(|| "\"closed\"".to_owned()))], cx)`.
  Check: `open == true` must delete the key; `open == false` must store `"\"closed\""`.
- `appearance.rs` Done: build `rows` as `Vec<(String, Option<String>)>` from
  the same two sources and call `save_settings`. Keep the order (choices,
  then fonts).

Borrowing: `Store::global(cx).read(cx)` borrows `cx`; if the compiler
rejects passing `cx` again, clone the `Entity<Store>` first or read the
`db` and call the fl-db function directly in a local `background_spawn` —
but still log the error.

**Verify**: `cargo test -p fl-app` → all pass.

### Step 4: Log the layout save failure

In `schedule_save`, keep the delayed task, but replace `let _ = db.write(...)`
with:

```rust
if let Err(e) = db.write(|c| layout::set_setting(c, LAYOUT_KEY, &json)) {
    eprintln!("forkline: cannot save the layout: {e:#}");
}
```

**Verify**: `grep -n "let _ = db.write" crates/fl-app/src/workspace.rs crates/fl-app/src/appearance.rs` → no output.

### Step 5: Full checks

**Verify**: `cargo clippy --workspace --all-targets -- -D warnings` → exit 0.
**Verify**: `cargo test --workspace` → all pass.

## Test plan

- New: `set_settings_sets_and_deletes` in fl-db.
- Existing: `appearance/tests.rs` `done_saves_the_settings`, `done_saves_the_fonts`
  and the sidebar / theme tests in `workspace.rs` prove the saves still land.

## Done criteria

- [ ] `cargo test -p fl-db set_settings_sets_and_deletes` → 1 passed
- [ ] `grep -n "let _ = db.write" crates/fl-app/src/workspace.rs crates/fl-app/src/appearance.rs` → nothing
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `cargo test --workspace` exits 0
- [ ] `git status` shows only in-scope files modified
- [ ] `plans/README.md` status row updated

## STOP conditions

- `choices.settings()` or `fonts.settings()` yields a type that cannot be
  turned into `(String, Option<String>)` without changing those functions.
  Report; do not change `theme.rs` or `fonts.rs`.
- A settings test fails (a key saved under another name, or not deleted).
- `rusqlite::Error` does not implement `Display` with `{e:#}` — use `{e}`.

## Maintenance notes

- New settings: call `Store::save_settings`. Do not add `let _ = db.write`.
- Possible follow-up (not in this plan): show a footer notice on a failed
  save instead of only logging.
