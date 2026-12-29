//! Write issue / PR nodes to SQLite. Fields with a row in `pending_fields`
//! keep their local value.

use rusqlite::types::Value as Sql;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::{ids_json, nodes, user};
use crate::queue::{is_pending, local_id};
use crate::{Result, now, parse_ts};

fn set_links(tx: &Transaction<'_>, table: &str, col: &str, issue: i64, ids: &[i64]) -> rusqlite::Result<()> {
    tx.prepare_cached(&format!("DELETE FROM {table} WHERE issue_id = ?1"))?.execute([issue])?;
    let mut stmt = tx.prepare_cached(&format!("INSERT OR IGNORE INTO {table} (issue_id, {col}) VALUES (?1, ?2)"))?;
    for id in ids {
        stmt.execute([issue, *id])?;
    }
    Ok(())
}

pub(super) fn write_commit(tx: &Transaction<'_>, repo_id: i64, c: &Value, default_branch: bool) -> rusqlite::Result<Option<String>> {
    let Some(oid) = c["oid"].as_str() else { return Ok(None) };
    tx.prepare_cached(
        "INSERT INTO commits (repo_id, oid, headline, author_login, authored_at, check_state, on_default_branch)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(repo_id, oid) DO UPDATE SET check_state = excluded.check_state,
           on_default_branch = max(on_default_branch, excluded.on_default_branch)
           WHERE check_state IS NOT excluded.check_state OR on_default_branch < excluded.on_default_branch",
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

/// Everything stored about item `id`, to see whether a write changed it. Left
/// out is what each write makes anew: `fetched_at` and the ids of the timeline
/// events. A table that [`write_issue`] writes must be here.
fn stored(tx: &Transaction<'_>, id: i64) -> rusqlite::Result<Vec<Vec<Sql>>> {
    const ROWS: [&str; 13] = [
        "SELECT * FROM issues WHERE id = ?1",
        "SELECT * FROM issue_labels WHERE issue_id = ?1 ORDER BY 1, 2",
        "SELECT * FROM issue_assignees WHERE issue_id = ?1 ORDER BY 1, 2",
        "SELECT * FROM comments WHERE issue_id = ?1 ORDER BY id",
        "SELECT kind, actor_id, created_at, payload_json FROM timeline_events WHERE issue_id = ?1 ORDER BY id",
        "SELECT * FROM pr_details WHERE issue_id = ?1",
        "SELECT * FROM pr_review_requests WHERE pr_id = ?1 ORDER BY 1, 2",
        "SELECT * FROM issue_links WHERE pr_id = ?1 ORDER BY 1, 2",
        "SELECT * FROM reviews WHERE pr_id = ?1 ORDER BY id",
        "SELECT * FROM review_threads WHERE pr_id = ?1 ORDER BY id",
        "SELECT c.* FROM review_comments c JOIN review_threads t ON t.id = c.thread_id WHERE t.pr_id = ?1 ORDER BY c.id",
        "SELECT p.position, c.* FROM pr_commits p JOIN issues i ON i.id = p.pr_id
         JOIN commits c ON c.repo_id = i.repo_id AND c.oid = p.oid WHERE p.pr_id = ?1 ORDER BY p.position",
        "SELECT c.* FROM pr_details d JOIN issues i ON i.id = d.issue_id
         JOIN checks c ON c.repo_id = i.repo_id AND c.commit_oid = d.head_oid WHERE d.issue_id = ?1 ORDER BY c.id",
    ];
    let mut out = Vec::new();
    for sql in ROWS {
        let mut stmt = tx.prepare_cached(sql)?;
        let columns: Vec<usize> = (0..stmt.column_count()).filter(|&i| stmt.column_name(i).is_ok_and(|name| name != "fetched_at")).collect();
        let rows = stmt.query_map([id], |r| columns.iter().map(|&i| r.get(i)).collect())?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

/// Upsert one issue or PR node with its comments (and PR details), then
/// re-index it for search. Returns whether that changed anything.
pub(super) fn write_issue(tx: &Transaction<'_>, repo_id: i64, is_pr: bool, n: &Value) -> Result<bool> {
    let (Some(id), Some(number)) = (n["databaseId"].as_i64(), n["number"].as_i64()) else { return Ok(false) };
    let before = stored(tx, id)?;
    let author = user(tx, &n["author"])?;
    tx.prepare_cached(
        "INSERT INTO issues (id, node_id, repo_id, number, is_pr, state, title, body_html, body_md, author_id,
           milestone, comments_count, created_at, updated_at, closed_at, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?17)
         ON CONFLICT(id) DO UPDATE SET node_id = excluded.node_id,
           state = CASE WHEN ?16 THEN state ELSE excluded.state END,
           title = excluded.title, body_html = excluded.body_html, body_md = excluded.body_md,
           author_id = excluded.author_id, milestone = excluded.milestone,
           comments_count = excluded.comments_count, updated_at = excluded.updated_at,
           closed_at = excluded.closed_at, fetched_at = excluded.fetched_at",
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
        now(),
    ])?;
    // The inbox may have told of this item before it was here.
    let linked = tx
        .prepare_cached("UPDATE notifications SET issue_id = ?1 WHERE repo_id = ?2 AND subject_number = ?3 AND issue_id IS NULL")?
        .execute([id, repo_id, number])?;

    if !is_pending(tx, "issues", id, "labels")? {
        let mut find = tx.prepare_cached("SELECT id FROM labels WHERE repo_id = ?1 AND name = ?2 ORDER BY id DESC")?;
        let mut ids = Vec::new();
        for l in nodes(&n["labels"]) {
            let Some(name) = l["name"].as_str() else { continue };
            ids.push(match find.query_row(params![repo_id, name], |r| r.get(0)).optional()? {
                Some(lid) => lid,
                // GraphQL does not tell the label's id. The label list of the
                // repo does, if it is synced (`write_labels`).
                None => {
                    let lid = local_id(tx, "labels")?;
                    tx.prepare_cached("INSERT INTO labels (id, repo_id, name, color) VALUES (?1, ?2, ?3, ?4)")?
                        .execute(params![lid, repo_id, name, l["color"].as_str().unwrap_or("888888")])?;
                    lid
                }
            });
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
    Ok(linked > 0 || stored(tx, id)? != before)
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

/// What a pull request has beyond an issue. `id` is its row in `issues`.
fn write_pr(tx: &Transaction<'_>, repo_id: i64, id: i64, n: &Value) -> Result<()> {
    let head = nodes(&n["head"]).first().map(|h| &h["commit"]);
    write_details(tx, id, n, head)?;
    write_review_requests(tx, id, n)?;
    write_issue_links(tx, id, n)?;
    write_reviews(tx, id, n)?;
    // After the reviews: a comment names its review.
    write_review_threads(tx, id, n)?;
    write_pr_commits(tx, repo_id, id, n)?;
    if let Some(head) = head {
        write_checks(tx, repo_id, head)?;
    }
    Ok(())
}

fn write_details(tx: &Transaction<'_>, id: i64, n: &Value, head: Option<&Value>) -> Result<()> {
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
    Ok(())
}

fn write_review_requests(tx: &Transaction<'_>, id: i64, n: &Value) -> Result<()> {
    tx.prepare_cached("DELETE FROM pr_review_requests WHERE pr_id = ?1")?.execute([id])?;
    for r in nodes(&n["reviewRequests"]) {
        let rr = &r["requestedReviewer"];
        if let Some(login) = rr["login"].as_str().or(rr["combinedSlug"].as_str()) {
            tx.prepare_cached("INSERT OR IGNORE INTO pr_review_requests (pr_id, reviewer_login) VALUES (?1, ?2)")?
                .execute(params![id, login])?;
        }
    }
    Ok(())
}

fn write_issue_links(tx: &Transaction<'_>, id: i64, n: &Value) -> Result<()> {
    tx.prepare_cached("DELETE FROM issue_links WHERE pr_id = ?1")?.execute([id])?;
    for i in nodes(&n["closingIssuesReferences"]) {
        tx.prepare_cached("INSERT OR IGNORE INTO issue_links (issue_id, pr_id) SELECT id, ?2 FROM issues WHERE id = ?1")?
            .execute(params![i["databaseId"].as_i64(), id])?;
    }
    Ok(())
}

fn write_reviews(tx: &Transaction<'_>, id: i64, n: &Value) -> Result<()> {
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
    Ok(())
}

/// The review threads and their comments.
fn write_review_threads(tx: &Transaction<'_>, id: i64, n: &Value) -> Result<()> {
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
    Ok(())
}

fn write_pr_commits(tx: &Transaction<'_>, repo_id: i64, id: i64, n: &Value) -> Result<()> {
    tx.prepare_cached("DELETE FROM pr_commits WHERE pr_id = ?1")?.execute([id])?;
    for (pos, c) in nodes(&n["commits"]).iter().enumerate() {
        if let Some(oid) = write_commit(tx, repo_id, &c["commit"], false)? {
            tx.prepare_cached("INSERT OR IGNORE INTO pr_commits (pr_id, oid, position) VALUES (?1, ?2, ?3)")?
                .execute(params![id, oid, pos as i64])?;
        }
    }
    Ok(())
}

/// The checks of the head commit.
fn write_checks(tx: &Transaction<'_>, repo_id: i64, head: &Value) -> Result<()> {
    let Some(oid) = head["oid"].as_str() else { return Ok(()) };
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
    Ok(())
}
