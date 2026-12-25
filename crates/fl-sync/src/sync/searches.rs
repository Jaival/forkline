//! The viewer's searches across all repos (GraphQL search), and fetching
//! single issues and PRs by node id.

use std::sync::Arc;

use fl_db::Db;
use fl_db::sync_state::{SourceKey, State, save_state};
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use super::items::{NODES_QUERY, complete};
use super::write_items::write_issue;
use super::{Emit, ITEMS, ids_json, repo};
use crate::github::Github;
use crate::{Result, parse_ts, read, write};

/// Hits read per search, newest first. GitHub caps a search at 1000.
pub const SEARCH_MAX_HITS: usize = 300;
/// Items per `nodes(ids:)` query; PR nodes are large.
const NODES_BATCH: usize = 10;

/// The viewer's searches across all repos: `search_hits.query` and the
/// GitHub search query.
pub const SEARCHES: [(&str, &str); 3] = [
    ("authored", "is:open is:pr author:@me"),
    ("review_requested", "is:open is:pr review-requested:@me"),
    ("assigned", "is:open assignee:@me"),
];

pub const SEARCH_IDS_QUERY: &str = "query($q:String!,$after:String){search(query:$q,type:ISSUE,first:100,after:$after){
  pageInfo{hasNextPage endCursor} nodes{... on Issue{id databaseId updatedAt} ... on PullRequest{id databaseId updatedAt}}}}";

/// One search result: GraphQL node id, database id, `updatedAt` (RFC 3339).
#[derive(Debug, Clone)]
pub(super) struct Hit {
    node_id: String,
    id: i64,
    pub(super) updated_at: String,
}

/// Run one GitHub issue search; up to `SEARCH_MAX_HITS` hits in GitHub's order.
pub(super) async fn search_ids(gh: &Github, token: &str, q: &str) -> Result<Vec<Hit>> {
    let mut hits = Vec::new();
    // The hit count ends the search, not a page count.
    let mut pages = gh.graphql_pages(token, SEARCH_IDS_QUERY, json!({ "q": q }), &["search"], usize::MAX);
    while hits.len() < SEARCH_MAX_HITS
        && let Some(page) = pages.next().await?
    {
        for n in &page {
            if let (Some(node_id), Some(id), Some(u)) = (n["id"].as_str(), n["databaseId"].as_i64(), n["updatedAt"].as_str()) {
                hits.push(Hit { node_id: node_id.to_owned(), id, updated_at: u.to_owned() });
            }
        }
    }
    hits.truncate(SEARCH_MAX_HITS);
    Ok(hits)
}

/// Fetch and write the hits whose cached copy is missing or older than
/// GitHub's. A repo seen for the first time is added as Explore-only.
pub(super) async fn fetch_hits(gh: &Github, token: &str, db: &Arc<Db>, hits: &[Hit], emit: Emit<'_>) -> Result<()> {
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
    fetch_nodes(gh, token, db, &stale, emit).await
}

/// Fetch the issues and PRs `node_ids` and write them, `NODES_BATCH` per call.
/// Each call with news is reported, so none is lost if a later one fails.
pub(super) async fn fetch_nodes(gh: &Github, token: &str, db: &Arc<Db>, node_ids: &[&str], emit: Emit<'_>) -> Result<()> {
    for batch in node_ids.chunks(NODES_BATCH) {
        let mut data = gh.graphql(token, NODES_QUERY, json!({ "ids": batch })).await?;
        let mut items: Vec<Value> = data["nodes"].as_array_mut().map(std::mem::take).unwrap_or_default();
        // An inaccessible node comes back as null.
        items.retain(|n| n["databaseId"].is_i64());
        for n in &mut items {
            let is_pr = n["__typename"] == "PullRequest";
            complete(gh, token, n, is_pr).await?;
        }
        let changed = write(db, move |c| {
            let tx = c.transaction()?;
            let mut changed = false;
            for n in &items {
                let Some(repo_id) = graphql_repo(&tx, &n["repository"])? else { continue };
                changed |= write_issue(&tx, repo_id, n["__typename"] == "PullRequest", n)?;
            }
            tx.commit()?;
            Ok(changed)
        });
        if changed.await? {
            emit(ITEMS);
        }
    }
    Ok(())
}

/// Fetch the cached issues and PRs `ids` again, whether or not GitHub's
/// `updatedAt` moved (a check run or mergeability change does not move it).
pub async fn refresh(gh: &Github, token: &str, db: &Arc<Db>, ids: &[i64], emit: Emit<'_>) -> Result<()> {
    let ids = ids_json(ids);
    let node_ids: Vec<String> = read(db, move |c| {
        Ok(c.prepare("SELECT node_id FROM issues WHERE id IN (SELECT value FROM json_each(?1)) AND id > 0")?
            .query_map([ids], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    let node_ids: Vec<&str> = node_ids.iter().map(String::as_str).collect();
    fetch_nodes(gh, token, db, &node_ids, emit).await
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
        fetch_hits(gh, token, db, &hits, emit).await?;
        let ids = ids_json(&hits.iter().map(|h| h.id).collect::<Vec<_>>());
        let changed = write(db, move |c| {
            let tx = c.transaction()?;
            let gone = tx.execute(
                "DELETE FROM search_hits WHERE query = ?1 AND issue_id NOT IN (SELECT value FROM json_each(?2))",
                params![query, ids],
            )?;
            // Only items that were written (a null node is skipped).
            let new = tx.execute(
                "INSERT OR IGNORE INTO search_hits (query, issue_id)
                 SELECT ?1, id FROM issues WHERE id IN (SELECT value FROM json_each(?2))",
                params![query, ids],
            )?;
            tx.commit()?;
            Ok(gone + new > 0)
        });
        if changed.await? {
            emit(ITEMS);
        }
    }
    write(db, move |c| Ok(save_state(c, SourceKey::Searches, &State::synced(now))?)).await?;
    Ok(())
}
