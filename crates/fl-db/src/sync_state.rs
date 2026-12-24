//! What sync knows about each source: when GitHub last answered, and what to
//! send so that it only answers with changes.

use std::fmt;

use fl_types::{SyncError, SyncSource};
use rusqlite::{Connection, OptionalExtension, params};

/// SQL: the key of [`SourceKey::Repo`] for the repo row `r`.
pub const REPO_KEY_SQL: &str = "'repo:' || r.id";

/// One row of `sync_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKey {
    /// The viewer's repo lists as a whole.
    Repos,
    /// The repos the viewer owns or works on.
    Own,
    Starred,
    Following,
    /// The latest stars of a user the viewer follows.
    StarsOf(i64),
    Inbox,
    Searches,
    /// Explore as a whole.
    Explore,
    /// One pinned repo as a whole.
    Repo(i64),
    /// One list of a pinned repo.
    RepoList(i64, RepoList),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoList {
    Labels,
    Contributors,
    Issues,
    Pulls,
    /// The items that involve the viewer.
    Mine,
}

/// The text in the database.
impl fmt::Display for SourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Repos => f.write_str("repos"),
            Self::Own => f.write_str("own"),
            Self::Starred => f.write_str("starred"),
            Self::Following => f.write_str("following"),
            Self::StarsOf(user) => write!(f, "explore:{user}"),
            Self::Inbox => f.write_str("notifications"),
            Self::Searches => f.write_str("search"),
            Self::Explore => f.write_str("explore"),
            Self::Repo(id) => write!(f, "repo:{id}"),
            Self::RepoList(id, list) => {
                let list = match list {
                    RepoList::Labels => "labels",
                    RepoList::Contributors => "contributors",
                    RepoList::Issues => "issues",
                    RepoList::Pulls => "pulls",
                    RepoList::Mine => "mine",
                };
                write!(f, "repo:{id}:{list}")
            }
        }
    }
}

impl From<&SyncSource> for SourceKey {
    fn from(s: &SyncSource) -> Self {
        match s {
            SyncSource::Inbox => Self::Inbox,
            SyncSource::Searches => Self::Searches,
            SyncSource::RepoList => Self::Repos,
            SyncSource::Explore => Self::Explore,
            SyncSource::Repo { id, .. } => Self::Repo(*id),
        }
    }
}

/// After a failure a source is tried again within this many seconds.
pub const RETRY_AFTER: i64 = 5 * 60;

#[derive(Debug, Default, Clone)]
pub struct State {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cursor: Option<String>,
    pub last_synced_at: Option<i64>,
    pub poll_interval: Option<i64>,
    /// Set by [`save_failure`], cleared by the next success.
    pub failed_at: Option<i64>,
    /// Set by [`make_due`], cleared by the next answer.
    pub due: bool,
}

impl State {
    /// Synced at `now`, all else as it was.
    pub fn synced(now: i64) -> Self {
        Self { last_synced_at: Some(now), ..Self::default() }
    }

    /// Whether it is time to ask GitHub again, `every` seconds after a success.
    pub fn is_due(&self, now: i64, every: i64) -> bool {
        let next = match self.failed_at {
            Some(t) => t + every.min(RETRY_AFTER),
            None => self.last_synced_at.unwrap_or(0) + every,
        };
        self.due || next <= now
    }
}

pub fn state(conn: &Connection, key: SourceKey) -> rusqlite::Result<State> {
    Ok(conn
        .prepare_cached("SELECT etag, last_modified, cursor, last_synced_at, poll_interval, failed_at, due FROM sync_state WHERE key = ?1")?
        .query_row([key.to_string()], |r| {
            Ok(State {
                etag: r.get(0)?,
                last_modified: r.get(1)?,
                cursor: r.get(2)?,
                last_synced_at: r.get(3)?,
                poll_interval: r.get(4)?,
                failed_at: r.get(5)?,
                due: r.get(6)?,
            })
        })
        .optional()?
        .unwrap_or_default())
}

/// Upsert; `None` fields keep their stored value. A success
/// (`last_synced_at`) ends the last failure; `failed_at` and `due` of `s` are
/// not written.
pub fn save_state(conn: &Connection, key: SourceKey, s: &State) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO sync_state (key, etag, last_modified, cursor, last_synced_at, poll_interval)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(key) DO UPDATE SET
           etag = COALESCE(excluded.etag, etag),
           last_modified = COALESCE(excluded.last_modified, last_modified),
           cursor = COALESCE(excluded.cursor, cursor),
           last_synced_at = COALESCE(excluded.last_synced_at, last_synced_at),
           poll_interval = COALESCE(excluded.poll_interval, poll_interval),
           failed_at = CASE WHEN excluded.last_synced_at IS NULL THEN failed_at END,
           error = CASE WHEN excluded.last_synced_at IS NULL THEN error END,
           due = CASE WHEN excluded.last_synced_at IS NULL THEN due ELSE 0 END",
    )?
    .execute(params![key.to_string(), s.etag, s.last_modified, s.cursor, s.last_synced_at, s.poll_interval])?;
    Ok(())
}

/// `key` failed at `now`. Its last success stays.
pub fn save_failure(conn: &Connection, key: SourceKey, now: i64, error: &SyncError) -> rusqlite::Result<()> {
    let error = serde_json::to_string(error).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
    conn.prepare_cached(
        "INSERT INTO sync_state (key, failed_at, error) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET failed_at = excluded.failed_at, error = excluded.error, due = 0",
    )?
    .execute(params![key.to_string(), now, error])?;
    Ok(())
}

/// Ask GitHub about `key` again on the next pass.
pub fn make_due(conn: &Connection, key: SourceKey) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE sync_state SET due = 1 WHERE key = ?1")?.execute([key.to_string()])?;
    Ok(())
}

/// The ids of all pinned repos that sync.
pub fn synced_repos(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached("SELECT id FROM repos WHERE pinned = 1 AND sync_enabled = 1")?.query_map([], |r| r.get(0))?.collect()
}
