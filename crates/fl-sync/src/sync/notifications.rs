//! Inbox threads (REST, `If-Modified-Since`, `X-Poll-Interval`).

use std::sync::Arc;

use fl_db::Db;
use fl_db::queries::inbox::missing_items;
use fl_db::sync_state::{SourceKey, State, save_state, state};
use fl_types::Scope;
use reqwest::Method;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::searches::fetch_nodes;
use super::{Emit, repo};
use crate::github::{Github, graphql_error};
use crate::queue::is_pending;
use crate::{Result, parse_ts, read, write};

/// Pages per poll (50 threads each).
const NOTIFICATION_PAGES: usize = 3;

/// Poll the inbox. Honors `If-Modified-Since`; stores `X-Poll-Interval`.
pub async fn notifications(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    let old = read(db, |c| Ok(state(c, SourceKey::Inbox)?)).await?;
    let headers: Vec<(&str, &str)> = old.last_modified.as_deref().map(|v| ("If-Modified-Since", v)).into_iter().collect();
    let resp = gh.rest(token, Method::GET, "/notifications?all=true&per_page=50", None, &headers).await?;
    let next = State {
        last_modified: resp.header("last-modified").map(str::to_owned),
        poll_interval: resp.header("x-poll-interval").and_then(|v| v.parse().ok()),
        ..State::synced(now)
    };
    let threads = gh.rest_all(token, resp, NOTIFICATION_PAGES).await?;
    let changed = !threads.is_empty();
    write(db, move |c| {
        let tx = c.transaction()?;
        for t in &threads {
            write_notification(&tx, t)?;
        }
        save_state(&tx, SourceKey::Inbox, &next)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    emit(if changed { Scope::INBOX | Scope::REPOS | Scope::SYNC } else { Scope::SYNC });
    Ok(())
}

/// Fetch the items that threads in the inbox are about and that are not in the
/// cache. What GitHub does not give is marked, and not asked for again.
pub async fn inbox_items(gh: &Github, token: &str, db: &Arc<Db>, emit: Emit<'_>) -> Result<()> {
    let missing = read(db, |c| Ok(missing_items(c)?)).await?;
    if missing.is_empty() {
        return Ok(());
    }
    // A thread names its item by repository and number; `fetch_nodes` wants
    // node ids. One question, so an item that is gone fails alone.
    let fields: String = missing
        .iter()
        .enumerate()
        .map(|(i, m)| {
            // JSON strings are GraphQL strings.
            let (owner, name) = (json!(m.owner), json!(m.name));
            format!(
                "i{i}:repository(owner:{owner},name:{name}){{issueOrPullRequest(number:{}){{... on Issue{{id}} ... on PullRequest{{id}}}}}} ",
                m.number
            )
        })
        .collect();
    let (found, errors) = gh.graphql_partial(token, &format!("{{{fields}}}"), json!({})).await?;
    let node_ids: Vec<&str> =
        (0..missing.len()).filter_map(|i| found[format!("i{i}")]["issueOrPullRequest"]["id"].as_str()).collect();
    if !node_ids.is_empty() {
        let fetched = fetch_nodes(gh, token, db, &node_ids).await;
        // The items of the batches before an error are here.
        emit(Scope::INBOX | Scope::ISSUES | Scope::PR);
        fetched?;
    }
    // Any other error is about the question, not about an item.
    if errors.iter().any(|e| !matches!(e["type"].as_str(), Some("NOT_FOUND" | "FORBIDDEN"))) {
        return Err(graphql_error(&errors));
    }
    let asked = json!(missing.iter().map(|m| &m.thread).collect::<Vec<_>>()).to_string();
    write(db, move |c| {
        c.execute(
            "UPDATE notifications SET subject_refused = 1 WHERE issue_id IS NULL AND id IN (SELECT value FROM json_each(?1))",
            [asked],
        )?;
        Ok(())
    })
    .await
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
        "INSERT INTO notifications (id, repo_id, subject_type, issue_id, title, reason, unread, updated_at, subject_number)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?11)
         ON CONFLICT(id) DO UPDATE SET repo_id = excluded.repo_id, subject_type = excluded.subject_type,
           issue_id = excluded.issue_id, subject_number = excluded.subject_number, title = excluded.title, reason = excluded.reason,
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
        number,
    ])?;
    Ok(())
}
