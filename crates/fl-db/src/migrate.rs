//! Migrations keyed by `PRAGMA user_version`.

use rusqlite::Connection;

/// Index = version - 1. Append only; never edit a shipped migration.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_search_docs_inbox.sql"),
    include_str!("../migrations/0003_phase1_shared.sql"),
    include_str!("../migrations/0004_sync.sql"),
    include_str!("../migrations/0005_lists_inbox_issue.sql"),
    include_str!("../migrations/0006_pr.sql"),
    include_str!("../migrations/0007_review_body_md.sql"),
    include_str!("../migrations/0008_explore.sql"),
    include_str!("../migrations/0009_triage.sql"),
    include_str!("../migrations/0010_saved_views.sql"),
    include_str!("../migrations/0011_merge_method.sql"),
    include_str!("../migrations/0012_repo_color.sql"),
    include_str!("../migrations/0013_search_hits.sql"),
    include_str!("../migrations/0014_reread_labels.sql"),
    include_str!("../migrations/0015_source_state.sql"),
    include_str!("../migrations/0016_fetched_at.sql"),
    include_str!("../migrations/0017_subject_number.sql"),
    include_str!("../migrations/0018_sent_after.sql"),
];

pub const LATEST: i64 = MIGRATIONS.len() as i64;

pub fn run(conn: &mut Connection) -> rusqlite::Result<()> {
    run_to(conn, LATEST)
}

/// Stop at `version`, so a test can put rows in an older database and then
/// migrate them.
pub fn run_to(conn: &mut Connection, version: i64) -> rusqlite::Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().take(version as usize).skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
}
