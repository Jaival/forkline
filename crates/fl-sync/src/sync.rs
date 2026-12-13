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
use crate::queue::is_pending;
use crate::{Result, parse_ts, read, write};

/// Callback for `data-changed` after each written batch.
pub type Emit<'a> = &'a (dyn Fn(Scope) + Send + Sync);

/// Pages fetched on a repo's first deep sync (newest first). Older items
/// arrive when they next change.
pub const FIRST_SYNC_PAGES: usize = 6;
/// Upper bound for one incremental run; the rest follows next run.
pub const MAX_PAGES: usize = 30;
/// Hits read per search, newest first. GitHub caps a search at 1000.
pub const SEARCH_MAX_HITS: usize = 300;
/// Items per `nodes(ids:)` query; PR nodes are large.
const NODES_BATCH: usize = 10;
/// Auto-pin: at most this many repos, pushed within `AUTO_PIN_DAYS`.
pub const AUTO_PIN_MAX: i64 = 10;
pub const AUTO_PIN_DAYS: i64 = 45;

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

/// GET every page of a REST list. `None` when the first page is a 304 for
/// the stored ETag. The new ETag is saved with `last_synced_at`.
async fn list_cached(gh: &Github, token: &str, db: &Arc<Db>, key: &str, path: &str, now: i64) -> Result<Option<Vec<Value>>> {
    let k = key.to_owned();
    let old = read(db, move |c| Ok(state(c, &k)?)).await?;
    let headers: Vec<(&str, &str)> = old.etag.as_deref().map(|e| ("If-None-Match", e)).into_iter().collect();
    let mut resp = gh.rest(token, Method::GET, path, None, &headers).await?;
    let etag = resp.header("etag").map(str::to_owned);
    let mut items = Vec::new();
    if resp.status != 304 {
        for _ in 0..MAX_PAGES {
            items.extend(resp.body.as_array().cloned().unwrap_or_default());
            let Some(next) = resp.next_link() else { break };
            resp = gh.rest(token, Method::GET, &next, None, &[]).await?;
        }
    }
    let k = key.to_owned();
    let not_modified = resp.status == 304;
    write(db, move |c| Ok(save_state(c, &k, &State { etag, ..touched(now) })?)).await?;
    Ok((!not_modified).then_some(items))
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

fn set_links(tx: &Transaction<'_>, table: &str, col: &str, issue: i64, ids: &[i64]) -> rusqlite::Result<()> {
    tx.prepare_cached(&format!("DELETE FROM {table} WHERE issue_id = ?1"))?.execute([issue])?;
    let mut stmt = tx.prepare_cached(&format!("INSERT OR IGNORE INTO {table} (issue_id, {col}) VALUES (?1, ?2)"))?;
    for id in ids {
        stmt.execute([issue, *id])?;
    }
    Ok(())
}

fn nodes(v: &Value) -> &[Value] {
    v["nodes"].as_array().map_or(&[], Vec::as_slice)
}

fn ids_json(ids: &[i64]) -> String {
    json!(ids).to_string()
}

// ---- viewer ------------------------------------------------------------------

/// Read `/user`, store the user row and the `viewer` setting. Returns the login.
pub async fn viewer(gh: &Github, token: &str, db: &Arc<Db>) -> Result<String> {
    let me = gh.rest(token, Method::GET, "/user", None, &[]).await?.body;
    let (Some(id), Some(login)) = (me["id"].as_i64(), me["login"].as_str().map(str::to_owned)) else {
        return Err(crate::Error::Api { status: 200, message: "unexpected /user response".into() });
    };
    let l = login.clone();
    write(db, move |c| {
        let tx = c.transaction()?;
        user(&tx, &me)?;
        fl_db::queries::layout::set_setting(&tx, "viewer", &json!({ "id": id, "login": l }).to_string())?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(login)
}

// ---- repo metadata ---------------------------------------------------------

/// Sync metadata of every accessible repo and the starred flags.
pub async fn repos(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    let owned = list_cached(
        gh,
        token,
        db,
        "repos",
        "/user/repos?per_page=100&sort=updated&affiliation=owner,collaborator,organization_member",
        now,
    )
    .await?;
    let starred = list_cached(gh, token, db, "starred", "/user/starred?per_page=100", now).await?;
    if owned.is_none() && starred.is_none() {
        return Ok(());
    }
    write(db, move |c| {
        let tx = c.transaction()?;
        let mut seen = Vec::new();
        if let Some(owned) = &owned {
            for r in owned {
                seen.extend(repo(&tx, r, true)?);
            }
            tx.execute(
                "UPDATE repos SET member = (id IN (SELECT value FROM json_each(?1)))
                 WHERE member <> (id IN (SELECT value FROM json_each(?1)))",
                [ids_json(&seen)],
            )?;
        }
        if let Some(starred) = &starred {
            let mut ids = Vec::with_capacity(starred.len());
            for r in starred {
                ids.extend(repo(&tx, r, true)?);
            }
            seen.extend(&ids);
            tx.execute(
                "UPDATE repos SET starred = (id IN (SELECT value FROM json_each(?1)))
                 WHERE starred <> (id IN (SELECT value FROM json_each(?1)))",
                [ids_json(&ids)],
            )?;
        }
        // A repo in the user's own or starred lists is not Explore-only (0008).
        tx.execute(
            "UPDATE repos SET explore_only = 0 WHERE explore_only = 1 AND id IN (SELECT value FROM json_each(?1))",
            [ids_json(&seen)],
        )?;
        // GitHub has no star history API: keep one snapshot per repo and day.
        tx.execute(
            "INSERT INTO star_history (repo_id, day, stars)
             SELECT id, ?1, stars FROM repos WHERE id IN (SELECT value FROM json_each(?2))
             ON CONFLICT(repo_id, day) DO UPDATE SET stars = excluded.stars",
            params![now / 86400, ids_json(&seen)],
        )?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    emit(Scope::REPOS | Scope::SYNC);
    Ok(())
}

// ---- explore -----------------------------------------------------------------

/// Followed users read per run.
pub const MAX_FOLLOWING: usize = 200;
/// Stars older than this leave `explore_stars`.
pub const EXPLORE_DAYS: i64 = 90;
/// Stars read per followed user: the first page.
const STARS_PER_USER: u32 = 30;

/// The people the user follows (`following`) and the first page of each
/// one's stars (`explore_stars`, last `EXPLORE_DAYS`). A repo first seen here
/// is Explore-only and not synced (`explore_only = 1`, `sync_enabled = 0`);
/// Explore-only repos no star references any more are deleted. Stops early,
/// without an error, when the REST budget runs low; the next run goes on.
pub async fn explore(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    let mut changed = false;
    if let Some(mut users) = list_cached(gh, token, db, "following", "/user/following?per_page=100", now).await? {
        users.truncate(MAX_FOLLOWING);
        write(db, move |c| {
            let tx = c.transaction()?;
            let mut ids = Vec::with_capacity(users.len());
            for u in &users {
                ids.extend(user(&tx, u)?);
            }
            // Unfollowing cascades to the user's stars.
            tx.execute("DELETE FROM following WHERE user_id NOT IN (SELECT value FROM json_each(?1))", [ids_json(&ids)])?;
            tx.execute(
                "INSERT OR IGNORE INTO following (user_id) SELECT value FROM json_each(?1)",
                [ids_json(&ids)],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        changed = true;
    }

    let followed: Vec<(i64, String)> = read(db, |c| {
        Ok(c.prepare("SELECT u.id, u.login FROM following f JOIN users u ON u.id = f.user_id ORDER BY u.id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    for (user_id, login) in followed {
        if gh.rate().is_some_and(|(remaining, _)| remaining < crate::github::LOW_REMAINING) {
            break;
        }
        let key = format!("explore:{user_id}");
        let k = key.clone();
        let old = read(db, move |c| Ok(state(c, &k)?)).await?;
        let mut headers = vec![("Accept", "application/vnd.github.star+json")];
        headers.extend(old.etag.as_deref().map(|e| ("If-None-Match", e)));
        let path = format!("/users/{login}/starred?per_page={STARS_PER_USER}");
        let resp = gh.rest(token, Method::GET, &path, None, &headers).await?;
        let etag = resp.header("etag").map(str::to_owned);
        let stars = (resp.status != 304).then(|| resp.body.as_array().cloned().unwrap_or_default());
        changed |= stars.is_some();
        write(db, move |c| {
            let tx = c.transaction()?;
            if let Some(stars) = &stars {
                tx.execute("DELETE FROM explore_stars WHERE user_id = ?1", [user_id])?;
                for s in stars {
                    let at = s["starred_at"].as_str().map_or(0, parse_ts);
                    if at < now - EXPLORE_DAYS * 86_400 {
                        continue;
                    }
                    let known = s["repo"]["id"]
                        .as_i64()
                        .map(|id| tx.query_row("SELECT 1 FROM repos WHERE id = ?1", [id], |_| Ok(())).optional())
                        .transpose()?
                        .flatten()
                        .is_some();
                    let Some(repo_id) = repo(&tx, &s["repo"], true)? else { continue };
                    if !known {
                        tx.execute("UPDATE repos SET explore_only = 1, sync_enabled = 0 WHERE id = ?1", [repo_id])?;
                    }
                    tx.execute(
                        "INSERT OR REPLACE INTO explore_stars (user_id, repo_id, starred_at) VALUES (?1, ?2, ?3)",
                        params![user_id, repo_id, at],
                    )?;
                }
            }
            save_state(&tx, &key, &State { etag, ..touched(now) })?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    }

    write(db, move |c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM explore_stars WHERE starred_at < ?1", [now - EXPLORE_DAYS * 86_400])?;
        // Explore-only repos nothing points at any more. Pinning clears the
        // flag; a notification or an issue keeps the row.
        tx.execute(
            "DELETE FROM repos WHERE explore_only = 1 AND pinned = 0
               AND NOT EXISTS (SELECT 1 FROM explore_stars e WHERE e.repo_id = repos.id)
               AND NOT EXISTS (SELECT 1 FROM notifications n WHERE n.repo_id = repos.id)
               AND NOT EXISTS (SELECT 1 FROM issues i WHERE i.repo_id = repos.id)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    if changed {
        emit(Scope::REPOS);
    }
    Ok(())
}

// ---- notifications ---------------------------------------------------------

/// Poll the inbox. Honors `If-Modified-Since`; stores `X-Poll-Interval`.
pub async fn notifications(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    let old = read(db, |c| Ok(state(c, "notifications")?)).await?;
    let headers: Vec<(&str, &str)> = old.last_modified.as_deref().map(|v| ("If-Modified-Since", v)).into_iter().collect();
    let mut resp = gh.rest(token, Method::GET, "/notifications?all=true&per_page=50", None, &headers).await?;
    let next = State {
        last_modified: resp.header("last-modified").map(str::to_owned),
        poll_interval: resp.header("x-poll-interval").and_then(|v| v.parse().ok()),
        ..touched(now)
    };
    let mut threads = Vec::new();
    if resp.status != 304 {
        for _ in 0..3 {
            threads.extend(resp.body.as_array().cloned().unwrap_or_default());
            let Some(url) = resp.next_link() else { break };
            resp = gh.rest(token, Method::GET, &url, None, &[]).await?;
        }
    }
    let changed = !threads.is_empty();
    write(db, move |c| {
        let tx = c.transaction()?;
        for t in &threads {
            write_notification(&tx, t)?;
        }
        save_state(&tx, "notifications", &next)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    emit(if changed { Scope::INBOX | Scope::REPOS | Scope::SYNC } else { Scope::SYNC });
    Ok(())
}

fn write_notification(tx: &Transaction<'_>, t: &Value) -> Result<()> {
    let Some(id) = t["id"].as_str() else { return Ok(()) };
    let Some(repo_id) = repo(tx, &t["repository"], false)? else { return Ok(()) };
    let subject = &t["subject"];
    let number = subject["url"]
        .as_str()
        .filter(|u| u.contains("/issues/") || u.contains("/pulls/"))
        .and_then(|u| u.rsplit('/').next())
        .and_then(|n| n.parse::<i64>().ok());
    let issue_id: Option<i64> = match number {
        Some(n) => tx
            .prepare_cached("SELECT id FROM issues WHERE repo_id = ?1 AND number = ?2")?
            .query_row([repo_id, n], |r| r.get(0))
            .optional()?,
        None => None,
    };
    // Pending checks use the numeric thread id (see queue::describe).
    let row: i64 = id.parse().unwrap_or(0);
    tx.prepare_cached(
        "INSERT INTO notifications (id, repo_id, subject_type, issue_id, title, reason, unread, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET repo_id = excluded.repo_id, subject_type = excluded.subject_type,
           issue_id = excluded.issue_id, title = excluded.title, reason = excluded.reason,
           unread = CASE WHEN ?9 THEN unread ELSE excluded.unread END,
           done = CASE WHEN ?10 THEN done WHEN excluded.updated_at > updated_at THEN 0 ELSE done END,
           updated_at = excluded.updated_at",
    )?
    .execute(params![
        id,
        repo_id,
        subject["type"].as_str().unwrap_or("Unknown"),
        issue_id,
        subject["title"].as_str().unwrap_or(""),
        t["reason"].as_str().unwrap_or(""),
        t["unread"].as_bool().unwrap_or(true),
        t["updated_at"].as_str().map_or(0, parse_ts),
        is_pending(tx, "notifications", row, "unread")?,
        is_pending(tx, "notifications", row, "done")?,
    ])?;
    Ok(())
}

// ---- deep sync -------------------------------------------------------------

macro_rules! actor {
    () => {
        "fragment A on Actor{login avatarUrl ... on User{databaseId name} ... on Bot{databaseId}}"
    };
}
macro_rules! back {
    () => {
        "pageInfo{hasPreviousPage startCursor}"
    };
}
macro_rules! fwd {
    () => {
        "pageInfo{hasNextPage endCursor}"
    };
}
// Node selections and page arguments, shared by the first query and the
// follow-up page queries so the two cannot drift apart.
macro_rules! comment_sel {
    () => {
        "databaseId body bodyHTML createdAt updatedAt author{...A}"
    };
}
// Issue timelines have no merge events: GitHub rejects MERGED_EVENT and a
// MergedEvent fragment on an Issue.
macro_rules! timeline_args {
    (issue) => {
        "first:100,itemTypes:[LABELED_EVENT,UNLABELED_EVENT,ASSIGNED_EVENT,UNASSIGNED_EVENT,CLOSED_EVENT,REOPENED_EVENT,CROSS_REFERENCED_EVENT,RENAMED_TITLE_EVENT]"
    };
    (pr) => {
        "first:100,itemTypes:[LABELED_EVENT,UNLABELED_EVENT,ASSIGNED_EVENT,UNASSIGNED_EVENT,CLOSED_EVENT,REOPENED_EVENT,CROSS_REFERENCED_EVENT,RENAMED_TITLE_EVENT,MERGED_EVENT]"
    };
}
macro_rules! timeline_sel {
    (pr) => {
        concat!(timeline_sel!(issue), " ... on MergedEvent{createdAt actor{...A}}")
    };
    (issue) => {
        "__typename
         ... on LabeledEvent{createdAt actor{...A} label{name}}
         ... on UnlabeledEvent{createdAt actor{...A} label{name}}
         ... on AssignedEvent{createdAt actor{...A} assignee{... on User{login} ... on Bot{login}}}
         ... on UnassignedEvent{createdAt actor{...A} assignee{... on User{login} ... on Bot{login}}}
         ... on ClosedEvent{createdAt actor{...A}}
         ... on ReopenedEvent{createdAt actor{...A}}
         ... on CrossReferencedEvent{createdAt actor{...A}
           source{... on Issue{number repository{nameWithOwner}} ... on PullRequest{number repository{nameWithOwner}}}}
         ... on RenamedTitleEvent{createdAt actor{...A} previousTitle currentTitle}"
    };
}
macro_rules! review_sel {
    () => {
        "databaseId state body bodyHTML submittedAt author{...A}"
    };
}
macro_rules! thread_comment_sel {
    () => {
        "databaseId body bodyHTML createdAt author{...A} commit{oid} pullRequestReview{databaseId}"
    };
}
macro_rules! thread_sel {
    () => {
        concat!(
            "id isResolved isOutdated path diffSide line startLine originalLine
             comments(first:50){",
            fwd!(),
            " nodes{",
            thread_comment_sel!(),
            "}}"
        )
    };
}
macro_rules! commit_sel {
    () => {
        "commit{oid messageHeadline authoredDate author{user{login}} statusCheckRollup{state}}"
    };
}
macro_rules! check_sel {
    () => {
        "... on CheckRun{databaseId name status conclusion detailsUrl startedAt completedAt}"
    };
}
macro_rules! common {
    ($k:ident) => {
        concat!(
            "id databaseId number title body bodyHTML state createdAt updatedAt closedAt author{...A} milestone{title}
             labels(first:50){nodes{name}} assignees(first:20){nodes{databaseId login avatarUrl name}}
             comments(last:100){totalCount ",
            back!(),
            " nodes{",
            comment_sel!(),
            "}}
             timelineItems(",
            timeline_args!($k),
            "){",
            fwd!(),
            " nodes{",
            timeline_sel!($k),
            "}}"
        )
    };
}

macro_rules! pr_sel {
    () => {
        concat!(
        " isDraft mergeable mergeStateStatus reviewDecision baseRefName headRefName baseRefOid headRefOid
          additions deletions changedFiles
          reviewRequests(first:20){nodes{requestedReviewer{... on User{login} ... on Team{combinedSlug}}}}
          closingIssuesReferences(first:10){nodes{databaseId}}
          reviews(last:50){",
        back!(),
        " nodes{",
        review_sel!(),
        "}}
          reviewThreads(first:50){totalCount ",
        fwd!(),
        " nodes{",
        thread_sel!(),
        "}}
          commits(last:100){",
        back!(),
        " nodes{",
        commit_sel!(),
        "}}
          head:commits(last:1){nodes{commit{id oid statusCheckRollup{state contexts(first:50){",
        fwd!(),
        " nodes{",
        check_sel!(),
        "}}}}}}",
        )
    };
}

pub const ISSUES_QUERY: &str = concat!(
    "query($owner:String!,$name:String!,$after:String,$since:DateTime){repository(owner:$owner,name:$name){",
    "issues(first:50,after:$after,orderBy:{field:UPDATED_AT,direction:DESC},filterBy:{since:$since})",
    "{pageInfo{hasNextPage endCursor} nodes{",
    common!(issue),
    "}}}}",
    actor!()
);

pub const PULLS_QUERY: &str = concat!(
    "query($owner:String!,$name:String!,$after:String){repository(owner:$owner,name:$name){",
    "pullRequests(first:10,after:$after,orderBy:{field:UPDATED_AT,direction:DESC})",
    "{pageInfo{hasNextPage endCursor} nodes{",
    common!(pr),
    pr_sel!(),
    "}}}}",
    actor!()
);

// ---- per-item connection paging ---------------------------------------------

/// Extra pages fetched per connection and item. Guards the rate limit: a
/// connection longer than `100 * (1 + MAX_EXTRA_PAGES)` nodes stays partial.
pub const MAX_EXTRA_PAGES: usize = 10;

/// One paged connection of an item, re-queried through `node(id:)`.
struct Conn {
    /// GraphQL types that own the connection.
    on: &'static [&'static str],
    /// Field between the node and the connection (`statusCheckRollup`).
    parent: Option<&'static str>,
    field: &'static str,
    /// Connection arguments of the first query, without the cursor.
    args: &'static str,
    select: &'static str,
    /// `last:` connections page towards older nodes.
    backward: bool,
}

const COMMENTS: Conn = Conn { on: &["Issue", "PullRequest"], parent: None, field: "comments", args: "last:100", select: comment_sel!(), backward: true };
const ISSUE_TIMELINE: Conn = Conn { on: &["Issue"], parent: None, field: "timelineItems", args: timeline_args!(issue), select: timeline_sel!(issue), backward: false };
const PR_TIMELINE: Conn = Conn { on: &["PullRequest"], parent: None, field: "timelineItems", args: timeline_args!(pr), select: timeline_sel!(pr), backward: false };
const REVIEWS: Conn = Conn { on: &["PullRequest"], parent: None, field: "reviews", args: "last:50", select: review_sel!(), backward: true };
const COMMITS: Conn = Conn { on: &["PullRequest"], parent: None, field: "commits", args: "last:100", select: commit_sel!(), backward: true };
const THREADS: Conn = Conn { on: &["PullRequest"], parent: None, field: "reviewThreads", args: "first:50", select: thread_sel!(), backward: false };
const THREAD_COMMENTS: Conn =
    Conn { on: &["PullRequestReviewThread"], parent: None, field: "comments", args: "first:50", select: thread_comment_sel!(), backward: false };
const CHECKS: Conn = Conn { on: &["Commit"], parent: Some("statusCheckRollup"), field: "contexts", args: "first:50", select: check_sel!(), backward: false };

/// Fetch the remaining pages of `conn` (a connection object holding `pageInfo`
/// and `nodes`) for node `id`, up to `MAX_EXTRA_PAGES`.
async fn fill(gh: &Github, token: &str, id: &str, c: &Conn, conn: &mut Value) -> Result<()> {
    let (more, cursor) = if c.backward { ("hasPreviousPage", "startCursor") } else { ("hasNextPage", "endCursor") };
    let page_info = if c.backward { back!() } else { fwd!() };
    let cursor_arg = if c.backward { "before" } else { "after" };
    let mut inner = format!("{}({},{cursor_arg}:$c){{{page_info} nodes{{{}}}}}", c.field, c.args, c.select);
    if let Some(p) = c.parent {
        inner = format!("{p}{{{inner}}}");
    }
    let on: String = c.on.iter().map(|t| format!("... on {t}{{{inner}}} ")).collect();
    let fragment = if c.select.contains("...A") { actor!() } else { "" };
    let query = format!("query($id:ID!,$c:String){{node(id:$id){{{on}}}}}{fragment}");
    for _ in 0..MAX_EXTRA_PAGES {
        if conn["pageInfo"][more].as_bool() != Some(true) {
            break;
        }
        let Some(after) = conn["pageInfo"][cursor].as_str() else { break };
        let mut data = gh.graphql(token, &query, json!({ "id": id, "c": after })).await?;
        let mut page = data["node"].take();
        if let Some(p) = c.parent {
            page = page[p].take();
        }
        let mut page = page[c.field].take();
        let new = page["nodes"].as_array().cloned().unwrap_or_default();
        let Some(old) = conn["nodes"].as_array_mut() else { break };
        if c.backward {
            old.splice(0..0, new);
        } else {
            old.extend(new);
        }
        conn["pageInfo"] = page["pageInfo"].take();
    }
    Ok(())
}

/// Page every capped connection of one issue / PR node to completion (or the cap).
async fn complete(gh: &Github, token: &str, n: &mut Value, is_pr: bool) -> Result<()> {
    let id = n["id"].as_str().unwrap_or_default().to_owned();
    fill(gh, token, &id, &COMMENTS, &mut n["comments"]).await?;
    fill(gh, token, &id, if is_pr { &PR_TIMELINE } else { &ISSUE_TIMELINE }, &mut n["timelineItems"]).await?;
    if !is_pr {
        return Ok(());
    }
    fill(gh, token, &id, &REVIEWS, &mut n["reviews"]).await?;
    fill(gh, token, &id, &COMMITS, &mut n["commits"]).await?;
    fill(gh, token, &id, &THREADS, &mut n["reviewThreads"]).await?;
    for t in n["reviewThreads"]["nodes"].as_array_mut().into_iter().flatten() {
        let tid = t["id"].as_str().unwrap_or_default().to_owned();
        fill(gh, token, &tid, &THREAD_COMMENTS, &mut t["comments"]).await?;
    }
    let head = &mut n["head"]["nodes"][0]["commit"];
    let oid = head["id"].as_str().unwrap_or_default().to_owned();
    fill(gh, token, &oid, &CHECKS, &mut head["statusCheckRollup"]["contexts"]).await?;
    Ok(())
}

pub const OVERVIEW_QUERY: &str = "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){
  languages(first:10,orderBy:{field:SIZE,direction:DESC}){edges{size node{name}}}
  releases(first:5,orderBy:{field:CREATED_AT,direction:DESC}){nodes{databaseId tagName name publishedAt}}
  defaultBranchRef{target{... on Commit{history(first:20){nodes{oid messageHeadline authoredDate author{user{login}} statusCheckRollup{state}}}}}}}}";

/// Deep sync one pinned repo: labels, overview, issues, then PRs. A repo
/// with scope 'mine' syncs only the items that involve the viewer.
pub async fn deep(gh: &Github, token: &str, db: &Arc<Db>, repo_id: i64, now: i64, emit: Emit<'_>) -> Result<()> {
    let (owner, name, mine): (String, String, bool) = read(db, move |c| {
        let sql = format!("SELECT owner, name, {} FROM repos r WHERE id = ?1", fl_db::queries::repo::SYNC_MINE_SQL);
        Ok(c.query_row(&sql, [repo_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
    })
    .await?;
    let key = format!("repo:{repo_id}");

    // Labels first: issues reference them by name.
    let labels = list_cached(gh, token, db, &format!("{key}:labels"), &format!("/repos/{owner}/{name}/labels?per_page=100"), now).await?;
    // GitHub answers 204 for an empty repo; `list_cached` returns no rows then.
    let contributors =
        list_cached(gh, token, db, &format!("{key}:contributors"), &format!("/repos/{owner}/{name}/contributors?per_page=100"), now).await?;
    let ov = gh.graphql(token, OVERVIEW_QUERY, json!({ "owner": owner, "name": name })).await?;
    write(db, move |c| {
        let tx = c.transaction()?;
        if let Some(labels) = &labels {
            write_labels(&tx, repo_id, labels)?;
        }
        if let Some(contributors) = &contributors {
            tx.prepare_cached("DELETE FROM repo_contributors WHERE repo_id = ?1")?.execute([repo_id])?;
            for u in contributors {
                // Anonymous contributors have no account.
                if let Some(uid) = user(&tx, u)? {
                    tx.prepare_cached("INSERT OR REPLACE INTO repo_contributors (repo_id, user_id, contributions) VALUES (?1, ?2, ?3)")?
                        .execute(params![repo_id, uid, u["contributions"].as_i64().unwrap_or(0)])?;
                }
            }
        }
        write_overview(&tx, repo_id, &ov["repository"])?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    emit(Scope::REPOS);

    if mine {
        deep_mine(gh, token, db, &key, &format!("{owner}/{name}"), now).await?;
        emit(Scope::ISSUES | Scope::PR | Scope::SEARCH);
    }
    for is_pr in [false, true].into_iter().filter(|_| !mine) {
        let ckey = format!("{key}:{}", if is_pr { "pulls" } else { "issues" });
        let k = ckey.clone();
        let since = read(db, move |c| Ok(state(c, &k)?.cursor)).await?;
        let max_pages = if since.is_some() { MAX_PAGES } else { FIRST_SYNC_PAGES };
        let mut after: Option<String> = None;
        let mut newest = since.clone();
        for _ in 0..max_pages {
            let (query, conn_name) = if is_pr { (PULLS_QUERY, "pullRequests") } else { (ISSUES_QUERY, "issues") };
            let vars = json!({ "owner": owner, "name": name, "after": after, "since": since });
            let mut data = gh.graphql(token, query, vars).await?;
            let page = data["repository"][conn_name].take();
            let mut items: Vec<Value> = nodes(&page).to_vec();            // PRs have no `since` filter: stop at the first item we already have.
            let mut reached_old = false;
            if is_pr && let Some(s) = &since {
                let before = items.len();
                items.retain(|n| n["updatedAt"].as_str().is_some_and(|u| u > s.as_str()));
                reached_old = items.len() < before;
            }
            for n in &mut items {
                complete(gh, token, n, is_pr).await?;
            }
            for n in &items {
                if let Some(u) = n["updatedAt"].as_str()
                    && newest.as_deref().is_none_or(|cur| u > cur)
                {
                    newest = Some(u.to_owned());
                }
            }
            write(db, move |c| {
                let tx = c.transaction()?;
                for n in &items {
                    write_issue(&tx, repo_id, is_pr, n)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            emit(Scope::ISSUES | Scope::PR | Scope::SEARCH);
            let more = page["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
            after = page["pageInfo"]["endCursor"].as_str().map(str::to_owned);
            if !more || reached_old || after.is_none() {
                break;
            }
        }
        let s = State { cursor: newest, ..touched(now) };
        write(db, move |c| Ok(save_state(c, &ckey, &s)?)).await?;
    }
    write(db, move |c| Ok(save_state(c, &key, &touched(now))?)).await?;
    emit(Scope::SYNC);
    Ok(())
}

/// Scope 'mine': items of the repo that involve the viewer, through search,
/// incremental by the newest `updatedAt` seen.
async fn deep_mine(gh: &Github, token: &str, db: &Arc<Db>, key: &str, full_name: &str, now: i64) -> Result<()> {
    let ckey = format!("{key}:mine");
    let k = ckey.clone();
    let since = read(db, move |c| Ok(state(c, &k)?.cursor)).await?;
    let mut q = format!("repo:{full_name} involves:@me sort:updated-desc");
    if let Some(s) = &since {
        q.push_str(&format!(" updated:>={s}"));
    }
    let hits = search_ids(gh, token, &q).await?;
    fetch_hits(gh, token, db, &hits).await?;
    let newest = hits.iter().map(|h| h.updated_at.clone()).max().or(since);
    let s = State { cursor: newest, ..touched(now) };
    write(db, move |c| Ok(save_state(c, &ckey, &s)?)).await?;
    Ok(())
}

// ---- search ----------------------------------------------------------------

/// The viewer's searches across all repos: `search_hits.query` and the
/// GitHub search query.
pub const SEARCHES: [(&str, &str); 3] = [
    ("authored", "is:open is:pr author:@me"),
    ("review_requested", "is:open is:pr review-requested:@me"),
    ("assigned", "is:open assignee:@me"),
];

pub const SEARCH_IDS_QUERY: &str = "query($q:String!,$after:String){search(query:$q,type:ISSUE,first:100,after:$after){
  pageInfo{hasNextPage endCursor} nodes{... on Issue{id databaseId updatedAt} ... on PullRequest{id databaseId updatedAt}}}}";

macro_rules! repo_sel {
    () => {
        "repository{databaseId id name owner{login} description primaryLanguage{name} defaultBranchRef{name}
          licenseInfo{spdxId} isPrivate isFork stargazerCount forkCount pushedAt updatedAt}"
    };
}

/// Full issue / PR nodes by node id, with their repository.
pub const NODES_QUERY: &str = concat!(
    "query($ids:[ID!]!){nodes(ids:$ids){__typename ... on Issue{",
    repo_sel!(),
    " ",
    common!(issue),
    "} ... on PullRequest{",
    repo_sel!(),
    " ",
    common!(pr),
    pr_sel!(),
    "}}}",
    actor!()
);

/// One search result: GraphQL node id, database id, `updatedAt` (RFC 3339).
#[derive(Debug, Clone)]
struct Hit {
    node_id: String,
    id: i64,
    updated_at: String,
}

/// Run one GitHub issue search; up to `SEARCH_MAX_HITS` hits in GitHub's order.
async fn search_ids(gh: &Github, token: &str, q: &str) -> Result<Vec<Hit>> {
    let mut hits = Vec::new();
    let mut after: Option<String> = None;
    while hits.len() < SEARCH_MAX_HITS {
        let mut data = gh.graphql(token, SEARCH_IDS_QUERY, json!({ "q": q, "after": after })).await?;
        let page = data["search"].take();
        for n in nodes(&page) {
            if let (Some(node_id), Some(id), Some(u)) = (n["id"].as_str(), n["databaseId"].as_i64(), n["updatedAt"].as_str()) {
                hits.push(Hit { node_id: node_id.to_owned(), id, updated_at: u.to_owned() });
            }
        }
        after = page["pageInfo"]["endCursor"].as_str().map(str::to_owned);
        if page["pageInfo"]["hasNextPage"].as_bool() != Some(true) || after.is_none() {
            break;
        }
    }
    hits.truncate(SEARCH_MAX_HITS);
    Ok(hits)
}

/// Fetch and write the hits whose cached copy is missing or older than
/// GitHub's. A repo seen for the first time is added as Explore-only.
async fn fetch_hits(gh: &Github, token: &str, db: &Arc<Db>, hits: &[Hit]) -> Result<()> {
    let ids = ids_json(&hits.iter().map(|h| h.id).collect::<Vec<_>>());
    let cached: std::collections::HashMap<i64, i64> = read(db, move |c| {
        Ok(c.prepare("SELECT id, updated_at FROM issues WHERE id IN (SELECT value FROM json_each(?1))")?
            .query_map([ids], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    let stale: Vec<&str> = hits
        .iter()
        .filter(|h| cached.get(&h.id).is_none_or(|&t| t < parse_ts(&h.updated_at)))
        .map(|h| h.node_id.as_str())
        .collect();
    fetch_nodes(gh, token, db, &stale).await
}

/// Fetch the issues and PRs `node_ids` and write them, `NODES_BATCH` per call.
async fn fetch_nodes(gh: &Github, token: &str, db: &Arc<Db>, node_ids: &[&str]) -> Result<()> {
    for batch in node_ids.chunks(NODES_BATCH) {
        let mut data = gh.graphql(token, NODES_QUERY, json!({ "ids": batch })).await?;
        let mut items: Vec<Value> = data["nodes"].as_array_mut().map(std::mem::take).unwrap_or_default();
        // An inaccessible node comes back as null.
        items.retain(|n| n["databaseId"].is_i64());
        for n in &mut items {
            let is_pr = n["__typename"] == "PullRequest";
            complete(gh, token, n, is_pr).await?;
        }
        write(db, move |c| {
            let tx = c.transaction()?;
            for n in &items {
                let Some(repo_id) = graphql_repo(&tx, &n["repository"])? else { continue };
                write_issue(&tx, repo_id, n["__typename"] == "PullRequest", n)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    }
    Ok(())
}

/// Fetch the cached issues and PRs `ids` again, whether or not GitHub's
/// `updatedAt` moved (a check run or mergeability change does not move it).
pub async fn refresh(gh: &Github, token: &str, db: &Arc<Db>, ids: &[i64]) -> Result<()> {
    let ids = ids_json(ids);
    let node_ids: Vec<String> = read(db, move |c| {
        Ok(c.prepare("SELECT node_id FROM issues WHERE id IN (SELECT value FROM json_each(?1)) AND id > 0")?
            .query_map([ids], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    let node_ids: Vec<&str> = node_ids.iter().map(String::as_str).collect();
    fetch_nodes(gh, token, db, &node_ids).await
}

/// Insert a GraphQL repository if it is new (as Explore-only); returns its id.
fn graphql_repo(tx: &Transaction<'_>, r: &Value) -> rusqlite::Result<Option<i64>> {
    let Some(id) = r["databaseId"].as_i64() else { return Ok(None) };
    if !tx.prepare_cached("SELECT 1 FROM repos WHERE id = ?1")?.exists([id])? {
        let rest = json!({
            "id": id,
            "node_id": r["id"],
            "name": r["name"],
            "owner": { "login": r["owner"]["login"] },
            "description": r["description"],
            "language": r["primaryLanguage"]["name"],
            "default_branch": r["defaultBranchRef"]["name"],
            "license": { "spdx_id": r["licenseInfo"]["spdxId"] },
            "private": r["isPrivate"],
            "fork": r["isFork"],
            "stargazers_count": r["stargazerCount"],
            "forks_count": r["forkCount"],
            "pushed_at": r["pushedAt"],
            "updated_at": r["updatedAt"],
        });
        repo(tx, &rest, false)?;
        tx.prepare_cached("UPDATE repos SET explore_only = 1 WHERE id = ?1")?.execute([id])?;
    }
    Ok(Some(id))
}

/// Run `SEARCHES`, write the items and replace each query's `search_hits`.
pub async fn searches(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    for (query, q) in SEARCHES {
        let hits = search_ids(gh, token, &format!("{q} sort:updated-desc")).await?;
        fetch_hits(gh, token, db, &hits).await?;
        let ids = ids_json(&hits.iter().map(|h| h.id).collect::<Vec<_>>());
        write(db, move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM search_hits WHERE query = ?1", [query])?;
            // Only items that were written (a null node is skipped).
            tx.execute(
                "INSERT INTO search_hits (query, issue_id)
                 SELECT ?1, id FROM issues WHERE id IN (SELECT value FROM json_each(?2))",
                params![query, ids],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        emit(Scope::ISSUES | Scope::PR | Scope::SEARCH);
    }
    write(db, move |c| Ok(save_state(c, "search", &touched(now))?)).await?;
    Ok(())
}

// ---- auto-pin ----------------------------------------------------------------

/// Once per database: when no repo is pinned, pin up to `AUTO_PIN_MAX` of the
/// viewer's own / member repos (not forks) pushed within `AUTO_PIN_DAYS`,
/// newest push first. Returns how many repos were pinned. Waits until the
/// repo list has member rows; the setting `auto_pin` marks it done.
pub fn auto_pin(conn: &mut Connection, now: i64) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    if fl_db::queries::layout::setting(&tx, "auto_pin")?.is_some()
        || !tx.prepare("SELECT 1 FROM repos WHERE member = 1")?.exists([])?
    {
        return Ok(0);
    }
    let pinned = if tx.prepare("SELECT 1 FROM repos WHERE pinned = 1")?.exists([])? {
        0
    } else {
        tx.execute(
            "UPDATE repos SET pinned = 1, explore_only = 0 WHERE id IN (
               SELECT id FROM repos WHERE member = 1 AND is_fork = 0 AND pushed_at >= ?1
               ORDER BY pushed_at DESC LIMIT ?2)",
            params![now - AUTO_PIN_DAYS * 86_400, AUTO_PIN_MAX],
        )?
    };
    fl_db::queries::layout::set_setting(&tx, "auto_pin", "1")?;
    // Home tells the user once what was pinned (closing it deletes the row).
    if pinned > 0 {
        fl_db::queries::layout::set_setting(&tx, "auto_pin_note", &pinned.to_string())?;
    }
    tx.commit()?;
    Ok(pinned)
}

fn write_labels(tx: &Transaction<'_>, repo_id: i64, labels: &[Value]) -> rusqlite::Result<()> {
    let mut ids = Vec::with_capacity(labels.len());
    let mut stmt = tx.prepare_cached(
        "INSERT INTO labels (id, repo_id, name, color, description) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, color = excluded.color, description = excluded.description",
    )?;
    for l in labels {
        let (Some(id), Some(name)) = (l["id"].as_i64(), l["name"].as_str()) else { continue };
        stmt.execute(params![id, repo_id, name, l["color"].as_str().unwrap_or("888888"), l["description"].as_str()])?;
        ids.push(id);
    }
    tx.execute(
        "DELETE FROM labels WHERE repo_id = ?1 AND id NOT IN (SELECT value FROM json_each(?2))",
        params![repo_id, ids_json(&ids)],
    )?;
    Ok(())
}

fn write_overview(tx: &Transaction<'_>, repo_id: i64, r: &Value) -> rusqlite::Result<()> {
    let langs: Vec<Value> = r["languages"]["edges"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|e| json!({ "name": e["node"]["name"], "bytes": e["size"] }))
        .collect();
    tx.execute("UPDATE repos SET languages_json = ?1 WHERE id = ?2", params![json!(langs).to_string(), repo_id])?;
    for rel in nodes(&r["releases"]) {
        let (Some(id), Some(tag)) = (rel["databaseId"].as_i64(), rel["tagName"].as_str()) else { continue };
        tx.prepare_cached(
            "INSERT INTO releases (id, repo_id, tag, name, published_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET tag = excluded.tag, name = excluded.name, published_at = excluded.published_at",
        )?
        .execute(params![id, repo_id, tag, rel["name"].as_str(), rel["publishedAt"].as_str().map(parse_ts)])?;
    }
    for c in nodes(&r["defaultBranchRef"]["target"]["history"]) {
        write_commit(tx, repo_id, c, true)?;
    }
    Ok(())
}

fn write_commit(tx: &Transaction<'_>, repo_id: i64, c: &Value, default_branch: bool) -> rusqlite::Result<Option<String>> {
    let Some(oid) = c["oid"].as_str() else { return Ok(None) };
    tx.prepare_cached(
        "INSERT INTO commits (repo_id, oid, headline, author_login, authored_at, check_state, on_default_branch)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(repo_id, oid) DO UPDATE SET check_state = excluded.check_state,
           on_default_branch = max(on_default_branch, excluded.on_default_branch)",
    )?
    .execute(params![
        repo_id,
        oid,
        c["messageHeadline"].as_str().unwrap_or(""),
        c["author"]["user"]["login"].as_str(),
        c["authoredDate"].as_str().map_or(0, parse_ts),
        c["statusCheckRollup"]["state"].as_str(),
        default_branch,
    ])?;
    Ok(Some(oid.to_owned()))
}

fn state_of(s: &str) -> &'static str {
    match s {
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ => "open",
    }
}

/// Upsert one issue or PR node with its comments (and PR details), then
/// re-index it for search.
fn write_issue(tx: &Transaction<'_>, repo_id: i64, is_pr: bool, n: &Value) -> Result<()> {
    let (Some(id), Some(number)) = (n["databaseId"].as_i64(), n["number"].as_i64()) else { return Ok(()) };
    let author = user(tx, &n["author"])?;
    tx.prepare_cached(
        "INSERT INTO issues (id, node_id, repo_id, number, is_pr, state, title, body_html, body_md, author_id,
           milestone, comments_count, created_at, updated_at, closed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(id) DO UPDATE SET node_id = excluded.node_id,
           state = CASE WHEN ?16 THEN state ELSE excluded.state END,
           title = excluded.title, body_html = excluded.body_html, body_md = excluded.body_md,
           author_id = excluded.author_id, milestone = excluded.milestone,
           comments_count = excluded.comments_count, updated_at = excluded.updated_at,
           closed_at = excluded.closed_at",
    )?
    .execute(params![
        id,
        n["id"].as_str().unwrap_or(""),
        repo_id,
        number,
        is_pr,
        state_of(n["state"].as_str().unwrap_or("OPEN")),
        n["title"].as_str().unwrap_or(""),
        n["bodyHTML"].as_str(),
        n["body"].as_str(),
        author,
        n["milestone"]["title"].as_str(),
        n["comments"]["totalCount"].as_i64().unwrap_or(0),
        n["createdAt"].as_str().map_or(0, parse_ts),
        n["updatedAt"].as_str().map_or(0, parse_ts),
        n["closedAt"].as_str().map(parse_ts),
        is_pending(tx, "issues", id, "state")?,
    ])?;

    if !is_pending(tx, "issues", id, "labels")? {
        let mut find = tx.prepare_cached("SELECT id FROM labels WHERE repo_id = ?1 AND name = ?2")?;
        let mut ids = Vec::new();
        for l in nodes(&n["labels"]) {
            if let Some(lid) = find.query_row(params![repo_id, l["name"].as_str()], |r| r.get(0)).optional()? {
                ids.push(lid);
            }
        }
        set_links(tx, "issue_labels", "label_id", id, &ids)?;
    }
    if !is_pending(tx, "issues", id, "assignees")? {
        let mut ids = Vec::new();
        for a in nodes(&n["assignees"]) {
            ids.extend(user(tx, a)?);
        }
        set_links(tx, "issue_assignees", "user_id", id, &ids)?;
    }

    let comments = nodes(&n["comments"]);
    let mut seen = Vec::with_capacity(comments.len());
    for c in comments {
        let Some(cid) = c["databaseId"].as_i64() else { continue };
        let author = user(tx, &c["author"])?;
        tx.prepare_cached(
            "INSERT INTO comments (id, issue_id, author_id, body_html, body_md, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET author_id = excluded.author_id, body_html = excluded.body_html,
               body_md = excluded.body_md, updated_at = excluded.updated_at",
        )?
        .execute(params![
            cid,
            id,
            author,
            c["bodyHTML"].as_str(),
            c["body"].as_str(),
            c["createdAt"].as_str().map_or(0, parse_ts),
            c["updatedAt"].as_str().map_or(0, parse_ts),
        ])?;
        seen.push(cid);
    }
    // Only a complete list proves a comment was deleted.
    if n["comments"]["totalCount"].as_u64().is_some_and(|t| t as usize <= comments.len()) {
        tx.prepare_cached("DELETE FROM comments WHERE issue_id = ?1 AND id > 0 AND id NOT IN (SELECT value FROM json_each(?2))")?
            .execute(params![id, ids_json(&seen)])?;
    }
    write_timeline(tx, repo_id, id, n)?;
    if is_pr {
        write_pr(tx, repo_id, id, n)?;
    }
    fl_search::index_issue(tx, id)?;
    Ok(())
}

/// Replace the item's timeline events. GraphQL timeline items carry no numeric
/// id, so SQLite assigns the row ids; nothing refers to them. `kind` and
/// `payload_json` follow `ui/src/features/issue/timeline.ts`.
fn write_timeline(tx: &Transaction<'_>, repo_id: i64, issue: i64, n: &Value) -> Result<()> {
    tx.prepare_cached("DELETE FROM timeline_events WHERE issue_id = ?1")?.execute([issue])?;
    let own_repo: String = tx.query_row("SELECT owner || '/' || name FROM repos WHERE id = ?1", [repo_id], |r| r.get(0))?;
    for e in nodes(&n["timelineItems"]) {
        let (kind, payload) = match e["__typename"].as_str() {
            Some("LabeledEvent") => ("labeled", Some(json!({ "label": e["label"]["name"] }))),
            Some("UnlabeledEvent") => ("unlabeled", Some(json!({ "label": e["label"]["name"] }))),
            Some("AssignedEvent") => ("assigned", Some(json!({ "assignee": e["assignee"]["login"] }))),
            Some("UnassignedEvent") => ("unassigned", Some(json!({ "assignee": e["assignee"]["login"] }))),
            Some("ClosedEvent") => ("closed", None),
            Some("ReopenedEvent") => ("reopened", None),
            Some("MergedEvent") => ("merged", None),
            Some("RenamedTitleEvent") => ("renamed", Some(json!({ "from": e["previousTitle"], "to": e["currentTitle"] }))),
            Some("CrossReferencedEvent") => {
                let Some(number) = e["source"]["number"].as_i64() else { continue };
                let reference = match e["source"]["repository"]["nameWithOwner"].as_str() {
                    Some(r) if r != own_repo => format!("{r}#{number}"),
                    _ => format!("#{number}"),
                };
                ("referenced", Some(json!({ "ref": reference })))
            }
            _ => continue,
        };
        let actor = user(tx, &e["actor"])?;
        tx.prepare_cached("INSERT INTO timeline_events (issue_id, kind, actor_id, created_at, payload_json) VALUES (?1, ?2, ?3, ?4, ?5)")?
            .execute(params![issue, kind, actor, e["createdAt"].as_str().map_or(0, parse_ts), payload.map(|p| p.to_string())])?;
    }
    Ok(())
}

/// SQL: local optimistic rows of `table` that no action owns any more.
fn confirmed_local(table: &str) -> String {
    format!("id < 0 AND id NOT IN (SELECT row_id FROM pending_fields WHERE table_name = '{table}' AND field = 'row')")
}

fn write_pr(tx: &Transaction<'_>, repo_id: i64, id: i64, n: &Value) -> Result<()> {
    let head = nodes(&n["head"]).first().map(|h| &h["commit"]);
    tx.prepare_cached(
        "INSERT INTO pr_details (issue_id, base_ref, head_ref, base_oid, head_oid, is_draft, mergeable, merge_state,
           review_decision, check_state, additions, deletions, changed_files)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(issue_id) DO UPDATE SET base_ref = excluded.base_ref, head_ref = excluded.head_ref,
           base_oid = excluded.base_oid, head_oid = excluded.head_oid, is_draft = excluded.is_draft,
           mergeable = excluded.mergeable, merge_state = excluded.merge_state,
           review_decision = excluded.review_decision, check_state = excluded.check_state,
           additions = excluded.additions, deletions = excluded.deletions, changed_files = excluded.changed_files",
    )?
    .execute(params![
        id,
        n["baseRefName"].as_str().unwrap_or(""),
        n["headRefName"].as_str().unwrap_or(""),
        n["baseRefOid"].as_str().unwrap_or(""),
        n["headRefOid"].as_str().unwrap_or(""),
        n["isDraft"].as_bool().unwrap_or(false),
        n["mergeable"].as_str(),
        n["mergeStateStatus"].as_str(),
        n["reviewDecision"].as_str(),
        head.and_then(|h| h["statusCheckRollup"]["state"].as_str()),
        n["additions"].as_i64().unwrap_or(0),
        n["deletions"].as_i64().unwrap_or(0),
        n["changedFiles"].as_i64().unwrap_or(0),
    ])?;

    tx.prepare_cached("DELETE FROM pr_review_requests WHERE pr_id = ?1")?.execute([id])?;
    for r in nodes(&n["reviewRequests"]) {
        let rr = &r["requestedReviewer"];
        if let Some(login) = rr["login"].as_str().or(rr["combinedSlug"].as_str()) {
            tx.prepare_cached("INSERT OR IGNORE INTO pr_review_requests (pr_id, reviewer_login) VALUES (?1, ?2)")?
                .execute(params![id, login])?;
        }
    }

    tx.prepare_cached("DELETE FROM issue_links WHERE pr_id = ?1")?.execute([id])?;
    for i in nodes(&n["closingIssuesReferences"]) {
        tx.prepare_cached("INSERT OR IGNORE INTO issue_links (issue_id, pr_id) SELECT id, ?2 FROM issues WHERE id = ?1")?
            .execute(params![i["databaseId"].as_i64(), id])?;
    }

    for r in nodes(&n["reviews"]) {
        let Some(rid) = r["databaseId"].as_i64() else { continue };
        let author = user(tx, &r["author"])?;
        tx.prepare_cached(
            "INSERT INTO reviews (id, pr_id, author_id, state, body_html, body_md, submitted_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET state = excluded.state, body_html = excluded.body_html,
               body_md = excluded.body_md, submitted_at = excluded.submitted_at",
        )?
        .execute(params![
            rid,
            id,
            author,
            r["state"].as_str().unwrap_or("COMMENTED"),
            r["bodyHTML"].as_str().filter(|b| !b.is_empty()),
            r["body"].as_str().filter(|b| !b.is_empty()),
            r["submittedAt"].as_str().map(parse_ts),
        ])?;
    }
    tx.execute(&format!("DELETE FROM reviews WHERE pr_id = ?1 AND {}", confirmed_local("reviews")), [id])?;

    let mut thread_ids = Vec::new();
    for t in nodes(&n["reviewThreads"]) {
        let comments = nodes(&t["comments"]);
        let Some(tid) = comments.first().and_then(|c| c["databaseId"].as_i64()) else { continue };
        tx.prepare_cached(
            "INSERT INTO review_threads (id, node_id, pr_id, path, side, line, start_line, original_line, commit_oid,
               is_resolved, is_outdated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET node_id = excluded.node_id, path = excluded.path, side = excluded.side,
               line = excluded.line, start_line = excluded.start_line, original_line = excluded.original_line,
               commit_oid = excluded.commit_oid,
               is_resolved = CASE WHEN ?12 THEN is_resolved ELSE excluded.is_resolved END,
               is_outdated = excluded.is_outdated",
        )?
        .execute(params![
            tid,
            t["id"].as_str().unwrap_or(""),
            id,
            t["path"].as_str().unwrap_or(""),
            if t["diffSide"] == "LEFT" { "LEFT" } else { "RIGHT" },
            t["line"].as_i64(),
            t["startLine"].as_i64(),
            t["originalLine"].as_i64(),
            comments[0]["commit"]["oid"].as_str(),
            t["isResolved"].as_bool().unwrap_or(false),
            t["isOutdated"].as_bool().unwrap_or(false),
            is_pending(tx, "review_threads", tid, "is_resolved")?,
        ])?;
        thread_ids.push(tid);
        for c in comments {
            let Some(cid) = c["databaseId"].as_i64() else { continue };
            let author = user(tx, &c["author"])?;
            tx.prepare_cached(
                "INSERT INTO review_comments (id, thread_id, review_id, author_id, body_html, body_md, created_at)
                 VALUES (?1, ?2, (SELECT id FROM reviews WHERE id = ?3), ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET review_id = excluded.review_id, body_html = excluded.body_html,
                   body_md = excluded.body_md",
            )?
            .execute(params![
                cid,
                tid,
                c["pullRequestReview"]["databaseId"].as_i64(),
                author,
                c["bodyHTML"].as_str(),
                c["body"].as_str(),
                c["createdAt"].as_str().map_or(0, parse_ts),
            ])?;
        }
    }
    // Server threads replace confirmed local ones; a partial list deletes nothing real.
    let complete = n["reviewThreads"]["totalCount"].as_u64().is_some_and(|t| t as usize <= thread_ids.len());
    tx.execute(
        &format!(
            "DELETE FROM review_threads WHERE pr_id = ?1 AND (({}) OR (?3 AND id > 0 AND id NOT IN (SELECT value FROM json_each(?2))))",
            confirmed_local("review_threads")
        ),
        params![id, ids_json(&thread_ids), complete],
    )?;
    tx.execute(
        &format!(
            "DELETE FROM review_comments WHERE thread_id IN (SELECT id FROM review_threads WHERE pr_id = ?1) AND {}",
            confirmed_local("review_comments")
        ),
        [id],
    )?;

    tx.prepare_cached("DELETE FROM pr_commits WHERE pr_id = ?1")?.execute([id])?;
    for (pos, c) in nodes(&n["commits"]).iter().enumerate() {
        if let Some(oid) = write_commit(tx, repo_id, &c["commit"], false)? {
            tx.prepare_cached("INSERT OR IGNORE INTO pr_commits (pr_id, oid, position) VALUES (?1, ?2, ?3)")?
                .execute(params![id, oid, pos as i64])?;
        }
    }

    if let Some(head) = head
        && let Some(oid) = head["oid"].as_str()
    {
        tx.prepare_cached("DELETE FROM checks WHERE repo_id = ?1 AND commit_oid = ?2")?.execute(params![repo_id, oid])?;
        for c in nodes(&head["statusCheckRollup"]["contexts"]) {
            let Some(cid) = c["databaseId"].as_i64() else { continue };
            tx.prepare_cached(
                "INSERT OR REPLACE INTO checks (id, repo_id, commit_oid, name, status, conclusion, url, started_at, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(params![
                cid,
                repo_id,
                oid,
                c["name"].as_str().unwrap_or(""),
                c["status"].as_str().unwrap_or("QUEUED"),
                c["conclusion"].as_str(),
                c["detailsUrl"].as_str(),
                c["startedAt"].as_str().map(parse_ts),
                c["completedAt"].as_str().map(parse_ts),
            ])?;
        }
    }
    Ok(())
}
