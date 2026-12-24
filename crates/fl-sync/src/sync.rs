//! Pull data from GitHub into SQLite.
//!
//! - `repos`: metadata for every accessible repo plus the `starred` flag (REST, ETag).
//! - `deep`: labels, overview, issues and PRs of one pinned repo (GraphQL,
//!   incremental by `updatedAt` cursor stored in `sync_state`).
//! - `notifications`: inbox threads (REST, `If-Modified-Since`, `X-Poll-Interval`).
//! - `explore`: people the user follows and their recent stars (REST, ETag).
//! - `searches`: the viewer's PRs, review requests and assigned items across
//!   all repos (GraphQL search), stored as `issues` rows plus `search_hits`.
//! - `auto_pin`: on first sign-in, pin the viewer's recently pushed repos.
//!
//! Upserts never overwrite fields that have a row in `pending_fields`.
//! Every page is one transaction; issues are re-indexed for search in it.

use std::sync::Arc;

use fl_db::Db;
use fl_types::Scope;
use reqwest::Method;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use crate::github::Github;
use crate::{Result, parse_ts, read, write};

mod deep;
mod explore;
mod items;
mod notifications;
mod repos;
mod searches;
mod write_items;

pub use deep::{FIRST_SYNC_PAGES, deep};
pub use explore::explore;
pub use items::MAX_EXTRA_PAGES;
pub use notifications::notifications;
pub use repos::{AUTO_PIN_DAYS, AUTO_PIN_MAX, auto_pin, repos};
pub use searches::{SEARCH_MAX_HITS, refresh, searches};

/// Callback for `data-changed` after each written batch.
pub type Emit<'a> = &'a (dyn Fn(Scope) + Send + Sync);

/// Upper bound for one incremental run; the rest follows next run.
pub const MAX_PAGES: usize = 30;

// ---- sync_state ------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct State {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cursor: Option<String>,
    pub last_synced_at: Option<i64>,
    pub poll_interval: Option<i64>,
}

pub fn state(conn: &Connection, key: &str) -> rusqlite::Result<State> {
    Ok(conn
        .prepare_cached("SELECT etag, last_modified, cursor, last_synced_at, poll_interval FROM sync_state WHERE key = ?1")?
        .query_row([key], |r| {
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
pub fn save_state(conn: &Connection, key: &str, s: &State) -> rusqlite::Result<()> {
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
    .execute(params![key, s.etag, s.last_modified, s.cursor, s.last_synced_at, s.poll_interval])?;
    Ok(())
}

fn touched(now: i64) -> State {
    State { last_synced_at: Some(now), ..State::default() }
}

/// GET every page of a REST list and `save` it, unless GitHub answers 304 for
/// the stored ETag. The new ETag goes into the same transaction: once it is
/// stored, GitHub does not send the list again until it changes. Returns
/// whether `save` ran.
async fn list_cached(
    gh: &Github,
    token: &str,
    db: &Arc<Db>,
    key: &str,
    path: &str,
    now: i64,
    save: impl FnOnce(&Transaction<'_>, &[Value]) -> Result<()> + Send + 'static,
) -> Result<bool> {
    let k = key.to_owned();
    let old = read(db, move |c| Ok(state(c, &k)?)).await?;
    let headers: Vec<(&str, &str)> = old.etag.as_deref().map(|e| ("If-None-Match", e)).into_iter().collect();
    let resp = gh.rest(token, Method::GET, path, None, &headers).await?;
    let etag = resp.header("etag").map(str::to_owned);
    let changed = resp.status != 304;
    let items = gh.rest_all(token, resp, MAX_PAGES).await?;
    let k = key.to_owned();
    write(db, move |c| {
        let tx = c.transaction()?;
        if changed {
            save(&tx, &items)?;
        }
        save_state(&tx, &k, &State { etag, ..touched(now) })?;
        Ok(tx.commit()?)
    })
    .await?;
    Ok(changed)
}

// ---- shared upserts ---------------------------------------------------------

/// Upsert a user from a REST user or GraphQL actor. Returns its id when the
/// actor has a numeric id (users, bots).
fn user(tx: &Transaction<'_>, a: &Value) -> rusqlite::Result<Option<i64>> {
    let (Some(id), Some(login)) = (a["databaseId"].as_i64().or(a["id"].as_i64()), a["login"].as_str()) else {
        return Ok(None);
    };
    // A login can move to another account; free it first (UNIQUE login).
    tx.prepare_cached("UPDATE users SET login = login || '~' || id WHERE login = ?1 AND id <> ?2")?
        .execute(params![login, id])?;
    tx.prepare_cached(
        "INSERT INTO users (id, login, name, avatar_url) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET login = excluded.login,
           name = COALESCE(excluded.name, name), avatar_url = COALESCE(excluded.avatar_url, avatar_url)",
    )?
    .execute(params![id, login, a["name"].as_str(), a["avatarUrl"].as_str().or(a["avatar_url"].as_str())])?;
    Ok(Some(id))
}

/// Upsert a REST repository. `full` = from `/user/repos` (all fields);
/// otherwise a minimal repo (notifications) that only fills a new row.
fn repo(tx: &Transaction<'_>, r: &Value, full: bool) -> rusqlite::Result<Option<i64>> {
    let (Some(id), Some(name), Some(owner)) = (r["id"].as_i64(), r["name"].as_str(), r["owner"]["login"].as_str()) else {
        return Ok(None);
    };
    let ts = |k: &str| r[k].as_str().map(parse_ts);
    let p = params![
        id,
        r["node_id"].as_str().unwrap_or(""),
        owner,
        name,
        r["description"].as_str(),
        r["language"].as_str(),
        r["default_branch"].as_str().unwrap_or("main"),
        r["license"]["spdx_id"].as_str(),
        r["private"].as_bool().unwrap_or(false),
        r["fork"].as_bool().unwrap_or(false),
        r["stargazers_count"].as_i64().unwrap_or(0),
        r["forks_count"].as_i64().unwrap_or(0),
        ts("pushed_at"),
        ts("updated_at").unwrap_or(0),
        r["open_issues_count"].as_i64(),
    ];
    let insert = "INSERT INTO repos (id, node_id, owner, name, description, language, default_branch, license,
           is_private, is_fork, stars, forks, pushed_at, updated_at, open_issues)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)";
    if full {
        tx.prepare_cached(&format!(
            "{insert} ON CONFLICT(id) DO UPDATE SET node_id = excluded.node_id, owner = excluded.owner,
               name = excluded.name, description = excluded.description, language = excluded.language,
               default_branch = excluded.default_branch, license = excluded.license,
               is_private = excluded.is_private, is_fork = excluded.is_fork, stars = excluded.stars,
               forks = excluded.forks, pushed_at = excluded.pushed_at, updated_at = excluded.updated_at,
               open_issues = COALESCE(excluded.open_issues, open_issues)"
        ))?
        .execute(p)?;
    } else {
        tx.prepare_cached(&format!("{insert} ON CONFLICT DO NOTHING"))?.execute(p)?;
    }
    Ok(Some(id))
}

fn nodes(v: &Value) -> &[Value] {
    v["nodes"].as_array().map_or(&[], Vec::as_slice)
}

fn ids_json(ids: &[i64]) -> String {
    json!(ids).to_string()
}

// ---- viewer ------------------------------------------------------------------

/// The GitHub user a database belongs to (the `viewer` setting).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Viewer {
    pub id: i64,
    pub login: String,
}

/// The user this database belongs to, once a token claimed it.
pub fn viewer(conn: &Connection) -> rusqlite::Result<Option<Viewer>> {
    let json = fl_db::queries::layout::setting(conn, "viewer")?;
    Ok(json.and_then(|v| serde_json::from_str(&v).ok()))
}

/// Ask GitHub whose `token` this is: the user, and the raw `/user` response.
pub async fn whoami(gh: &Github, token: &str) -> Result<(Viewer, Value)> {
    let me = gh.rest(token, Method::GET, "/user", None, &[]).await?.body;
    let (Some(id), Some(login)) = (me["id"].as_i64(), me["login"].as_str().map(str::to_owned)) else {
        return Err(crate::Error::Api { status: 200, message: "unexpected /user response".into() });
    };
    Ok((Viewer { id, login }, me))
}

/// Store the user row and the `viewer` setting from a `/user` response.
pub fn save_viewer(tx: &Transaction<'_>, viewer: &Viewer, me: &Value) -> rusqlite::Result<()> {
    user(tx, me)?;
    let json = json!({ "id": viewer.id, "login": viewer.login });
    fl_db::queries::layout::set_setting(tx, "viewer", &json.to_string())
}
