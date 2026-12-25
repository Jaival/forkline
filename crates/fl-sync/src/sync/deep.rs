//! Deep sync of one pinned repo: labels, contributors, overview, issues and
//! PRs (GraphQL, incremental by the `updatedAt` cursor in `sync_state`).

use std::sync::Arc;

use fl_db::Db;
use fl_db::sync_state::{RepoList, SourceKey, State, save_state, state};
use fl_types::Scope;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use super::items::{ISSUES_QUERY, PULLS_QUERY, complete};
use super::searches::{fetch_hits, search_ids};
use super::write_items::{write_commit, write_issue};
use super::{Emit, ITEMS, MAX_PAGES, ids_json, list_cached, nodes, user};
use crate::github::Github;
use crate::{Result, parse_ts, read, write};

/// Pages fetched on a repo's first deep sync (newest first). Older items
/// arrive when they next change.
pub const FIRST_SYNC_PAGES: usize = 6;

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

    // Labels first: issues reference them by name.
    let path = format!("/repos/{owner}/{name}/labels?per_page=100");
    let key = SourceKey::RepoList(repo_id, RepoList::Labels);
    if list_cached(gh, token, db, key, &path, now, move |tx, items| Ok(write_labels(tx, repo_id, items)?)).await? {
        // Every item shows its labels' names and colors.
        emit(ITEMS | Scope::REPOS);
    }
    let path = format!("/repos/{owner}/{name}/contributors?per_page=100");
    let key = SourceKey::RepoList(repo_id, RepoList::Contributors);
    let save = move |tx: &Transaction<'_>, items: &[Value]| {
        write_contributors(tx, repo_id, items)?;
        Ok(true)
    };
    if list_cached(gh, token, db, key, &path, now, save).await? {
        emit(Scope::REPOS);
    }
    let ov = gh.graphql(token, OVERVIEW_QUERY, json!({ "owner": owner, "name": name })).await?;
    let changed = write(db, move |c| {
        let tx = c.transaction()?;
        let changed = write_overview(&tx, repo_id, &ov["repository"])?;
        tx.commit()?;
        Ok(changed)
    });
    if changed.await? {
        emit(Scope::REPOS);
    }

    if mine {
        deep_mine(gh, token, db, repo_id, &format!("{owner}/{name}"), now, emit).await?;
    }
    for is_pr in [false, true].into_iter().filter(|_| !mine) {
        let key = SourceKey::RepoList(repo_id, if is_pr { RepoList::Pulls } else { RepoList::Issues });
        let since = read(db, move |c| Ok(state(c, key)?.cursor)).await?;
        let max_pages = if since.is_some() { MAX_PAGES } else { FIRST_SYNC_PAGES };
        let mut newest = since.clone();
        let (query, conn) = if is_pr { (PULLS_QUERY, "pullRequests") } else { (ISSUES_QUERY, "issues") };
        let vars = json!({ "owner": owner, "name": name, "since": since });
        let path = ["repository", conn];
        let mut pages = gh.graphql_pages(token, query, vars, &path, max_pages);
        while let Some(mut items) = pages.next().await? {
            // PRs have no `since` filter: stop at the first item we already have.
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
            let changed = write(db, move |c| {
                let tx = c.transaction()?;
                let mut changed = false;
                for n in &items {
                    changed |= write_issue(&tx, repo_id, is_pr, n)?;
                }
                tx.commit()?;
                Ok(changed)
            });
            // `since` counts the newest issue in, so a page is rarely empty.
            if changed.await? {
                emit(ITEMS);
            }
            if reached_old {
                break;
            }
        }
        let s = State { cursor: newest, ..State::synced(now) };
        write(db, move |c| Ok(save_state(c, key, &s)?)).await?;
    }
    write(db, move |c| Ok(save_state(c, SourceKey::Repo(repo_id), &State::synced(now))?)).await
}

/// Scope 'mine': items of the repo that involve the viewer, through search,
/// incremental by the newest `updatedAt` seen.
async fn deep_mine(gh: &Github, token: &str, db: &Arc<Db>, repo_id: i64, full_name: &str, now: i64, emit: Emit<'_>) -> Result<()> {
    let key = SourceKey::RepoList(repo_id, RepoList::Mine);
    let since = read(db, move |c| Ok(state(c, key)?.cursor)).await?;
    let mut q = format!("repo:{full_name} involves:@me sort:updated-desc");
    if let Some(s) = &since {
        q.push_str(&format!(" updated:>={s}"));
    }
    let hits = search_ids(gh, token, &q).await?;
    fetch_hits(gh, token, db, &hits, emit).await?;
    let newest = hits.iter().map(|h| h.updated_at.clone()).max().or(since);
    let s = State { cursor: newest, ..State::synced(now) };
    write(db, move |c| Ok(save_state(c, key, &s)?)).await?;
    Ok(())
}

/// Replace the repo's labels. An item can bring a label before this list does
/// (`write_issue` gives it a local id); the real label takes its place here.
/// A queued change of labels knows them by id, so the list waits for it:
/// returns whether it was written.
fn write_labels(tx: &Transaction<'_>, repo_id: i64, labels: &[Value]) -> rusqlite::Result<bool> {
    let waits: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM labels WHERE repo_id = ?1 AND id < 0)
            AND EXISTS (SELECT 1 FROM action_queue q JOIN issues i ON i.id = q.target_id
                        WHERE q.kind = 'set_labels' AND i.repo_id = ?1)",
        [repo_id],
        |r| r.get(0),
    )?;
    if waits {
        return Ok(false);
    }
    let mut ids = Vec::with_capacity(labels.len());
    let mut stmt = tx.prepare_cached(
        "INSERT INTO labels (id, repo_id, name, color, description) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, color = excluded.color, description = excluded.description",
    )?;
    let mut take_over = tx.prepare_cached(
        "UPDATE OR IGNORE issue_labels SET label_id = ?1
         WHERE label_id IN (SELECT id FROM labels WHERE repo_id = ?2 AND name = ?3 AND id < 0)",
    )?;
    for l in labels {
        let (Some(id), Some(name)) = (l["id"].as_i64(), l["name"].as_str()) else { continue };
        stmt.execute(params![id, repo_id, name, l["color"].as_str().unwrap_or("888888"), l["description"].as_str()])?;
        take_over.execute(params![id, repo_id, name])?;
        ids.push(id);
    }
    tx.execute(
        "DELETE FROM labels WHERE repo_id = ?1 AND id NOT IN (SELECT value FROM json_each(?2))",
        params![repo_id, ids_json(&ids)],
    )?;
    Ok(true)
}

/// Replace the repo's contributors. GitHub answers 204 (no items) for an
/// empty repo.
fn write_contributors(tx: &Transaction<'_>, repo_id: i64, contributors: &[Value]) -> rusqlite::Result<()> {
    tx.prepare_cached("DELETE FROM repo_contributors WHERE repo_id = ?1")?.execute([repo_id])?;
    for u in contributors {
        // Anonymous contributors have no account.
        if let Some(uid) = user(tx, u)? {
            tx.prepare_cached("INSERT OR REPLACE INTO repo_contributors (repo_id, user_id, contributions) VALUES (?1, ?2, ?3)")?
                .execute(params![repo_id, uid, u["contributions"].as_i64().unwrap_or(0)])?;
        }
    }
    Ok(())
}

/// Returns whether that changed anything: a row that is already right is not
/// written.
fn write_overview(tx: &Transaction<'_>, repo_id: i64, r: &Value) -> rusqlite::Result<bool> {
    let before = tx.total_changes();
    let langs: Vec<Value> = r["languages"]["edges"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|e| json!({ "name": e["node"]["name"], "bytes": e["size"] }))
        .collect();
    tx.execute("UPDATE repos SET languages_json = ?1 WHERE id = ?2 AND languages_json IS NOT ?1", params![json!(langs).to_string(), repo_id])?;
    for rel in nodes(&r["releases"]) {
        let (Some(id), Some(tag)) = (rel["databaseId"].as_i64(), rel["tagName"].as_str()) else { continue };
        tx.prepare_cached(
            "INSERT INTO releases (id, repo_id, tag, name, published_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET tag = excluded.tag, name = excluded.name, published_at = excluded.published_at
               WHERE (tag, name, published_at) IS NOT (excluded.tag, excluded.name, excluded.published_at)",
        )?
        .execute(params![id, repo_id, tag, rel["name"].as_str(), rel["publishedAt"].as_str().map(parse_ts)])?;
    }
    for c in nodes(&r["defaultBranchRef"]["target"]["history"]) {
        write_commit(tx, repo_id, c, true)?;
    }
    Ok(tx.total_changes() > before)
}
