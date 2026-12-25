//! Sync status for the account block.

use fl_types::{RepoId, SourceStatus, SyncError, SyncSource, SyncStatus};
use rusqlite::{Connection, OptionalExtension, Row};

use crate::sync_state::{REPO_KEY_SQL, SourceKey};

/// The sources that are always there, before the pinned repos.
const FIXED: [SyncSource; 4] = [SyncSource::Inbox, SyncSource::Searches, SyncSource::RepoList, SyncSource::Explore];

pub fn status(conn: &Connection) -> rusqlite::Result<SyncStatus> {
    let (pending_actions, failed_actions) = conn
        .prepare_cached(
            "SELECT (SELECT count(*) FROM action_queue WHERE state = 'pending'),
                    (SELECT count(*) FROM action_queue WHERE state = 'failed')",
        )?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let (repos_synced, repos_pinned) = deep_progress(conn)?;
    Ok(SyncStatus {
        last_synced_at: last_synced_at(conn)?,
        pending_actions,
        failed_actions,
        error: None,
        problem: None,
        repos_synced,
        repos_pinned,
        note: None,
        sources: sources(conn)?,
    })
}

/// The oldest success of the inbox, the searches and the pinned repos.
/// `None` until each was tried once; one that never worked does not count.
fn last_synced_at(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    let (inbox, searches) = (SourceKey::Inbox, SourceKey::Searches);
    conn.prepare_cached(&format!(
        "SELECT CASE WHEN count(*) = count(COALESCE(s.last_synced_at, s.failed_at)) THEN min(s.last_synced_at) END
         FROM (SELECT '{inbox}' AS key UNION ALL SELECT '{searches}' UNION ALL
               SELECT {REPO_KEY_SQL} FROM repos r WHERE r.pinned = 1 AND r.sync_enabled = 1) k
         LEFT JOIN sync_state s ON s.key = k.key"
    ))?
    .query_row([], |r| r.get(0))
}

pub fn repo_sources_sql() -> String {
    format!(
        "SELECT s.last_synced_at, s.error, r.id, r.owner || '/' || r.name FROM repos r
         LEFT JOIN sync_state s ON s.key = {REPO_KEY_SQL}
         WHERE r.pinned = 1 AND r.sync_enabled = 1 ORDER BY r.owner, r.name LIMIT {}",
        100 - FIXED.len()
    )
}

fn sources(conn: &Connection) -> rusqlite::Result<Vec<SourceStatus>> {
    let status = |source: SyncSource, r: &Row<'_>| {
        Ok(SourceStatus { source, last_synced_at: r.get(0)?, error: r.get::<_, Option<String>>(1)?.map(error), running: false })
    };
    let mut out = Vec::new();
    for source in FIXED {
        let row = conn
            .prepare_cached("SELECT last_synced_at, error FROM sync_state WHERE key = ?1")?
            .query_row([SourceKey::from(&source).to_string()], |r| status(source.clone(), r))
            .optional()?;
        out.push(row.unwrap_or(SourceStatus { source, last_synced_at: None, error: None, running: false }));
    }
    let mut stmt = conn.prepare_cached(&repo_sources_sql())?;
    let repos = stmt.query_map([], |r| status(SyncSource::Repo { id: r.get(2)?, name: r.get(3)? }, r))?;
    for repo in repos {
        out.push(repo?);
    }
    Ok(out)
}

/// Text this version cannot read is still the reason.
fn error(text: String) -> SyncError {
    serde_json::from_str(&text).unwrap_or(SyncError::Other(text))
}

/// Why the last sync of the pinned repo `id` failed, if it did.
pub fn repo_error(conn: &Connection, id: RepoId) -> rusqlite::Result<Option<SyncError>> {
    let text: Option<Option<String>> = conn
        .prepare_cached("SELECT error FROM sync_state WHERE key = ?1")?
        .query_row([SourceKey::Repo(id).to_string()], |r| r.get(0))
        .optional()?;
    Ok(text.flatten().map(error))
}

/// `(done, pinned)`: pinned repos whose first deep sync ended, well or not,
/// and all pinned repos.
pub fn deep_progress(conn: &Connection) -> rusqlite::Result<(u32, u32)> {
    conn.prepare_cached(&format!(
        "SELECT (SELECT count(*) FROM repos r WHERE r.pinned = 1 AND EXISTS
                   (SELECT 1 FROM sync_state s
                    WHERE s.key = {REPO_KEY_SQL} AND COALESCE(s.last_synced_at, s.failed_at) IS NOT NULL)),
                (SELECT count(*) FROM repos WHERE pinned = 1)"
    ))?
    .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))
}
