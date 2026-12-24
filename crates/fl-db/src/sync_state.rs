//! What sync knows about each source: when GitHub last answered, and what to
//! send so that it only answers with changes.

use std::fmt;

use rusqlite::{Connection, OptionalExtension, params};

/// SQL: the key of [`SourceKey::Repo`] for the repo row `r`.
pub const REPO_KEY_SQL: &str = "'repo:' || r.id";

/// One row of `sync_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKey {
    /// The viewer's own repo list. Its time also stands for `Starred`.
    Repos,
    Starred,
    Following,
    /// The latest stars of a user the viewer follows.
    StarsOf(i64),
    Inbox,
    Searches,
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
            Self::Starred => f.write_str("starred"),
            Self::Following => f.write_str("following"),
            Self::StarsOf(user) => write!(f, "explore:{user}"),
            Self::Inbox => f.write_str("notifications"),
            Self::Searches => f.write_str("search"),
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

#[derive(Debug, Default, Clone)]
pub struct State {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cursor: Option<String>,
    pub last_synced_at: Option<i64>,
    pub poll_interval: Option<i64>,
}

impl State {
    /// Synced at `now`, all else as it was.
    pub fn synced(now: i64) -> Self {
        Self { last_synced_at: Some(now), ..Self::default() }
    }
}

pub fn state(conn: &Connection, key: SourceKey) -> rusqlite::Result<State> {
    Ok(conn
        .prepare_cached("SELECT etag, last_modified, cursor, last_synced_at, poll_interval FROM sync_state WHERE key = ?1")?
        .query_row([key.to_string()], |r| {
            Ok(State {
                etag: r.get(0)?,
                last_modified: r.get(1)?,
                cursor: r.get(2)?,
                last_synced_at: r.get(3)?,
                poll_interval: r.get(4)?,
            })
        })
        .optional()?
        .unwrap_or_default())
}

/// Upsert; `None` fields keep their stored value.
pub fn save_state(conn: &Connection, key: SourceKey, s: &State) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO sync_state (key, etag, last_modified, cursor, last_synced_at, poll_interval)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(key) DO UPDATE SET
           etag = COALESCE(excluded.etag, etag),
           last_modified = COALESCE(excluded.last_modified, last_modified),
           cursor = COALESCE(excluded.cursor, cursor),
           last_synced_at = COALESCE(excluded.last_synced_at, last_synced_at),
           poll_interval = COALESCE(excluded.poll_interval, poll_interval)",
    )?
    .execute(params![key.to_string(), s.etag, s.last_modified, s.cursor, s.last_synced_at, s.poll_interval])?;
    Ok(())
}

/// Make `key` due now.
pub fn make_due(conn: &Connection, key: SourceKey) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE sync_state SET last_synced_at = 0 WHERE key = ?1")?.execute([key.to_string()])?;
    Ok(())
}
