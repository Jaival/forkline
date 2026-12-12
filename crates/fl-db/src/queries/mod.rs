//! Read queries, one file per view. Each file is owned by one Phase 1 agent
//! (see docs/handoff/archive/2026-12-10.md). Every list query must use an index; the
//! `query_plans` test checks this with EXPLAIN QUERY PLAN.

pub mod explore;
pub mod inbox;
pub mod issue;
pub mod layout;
pub mod lists;
pub mod pr;
pub mod queue;
pub mod repo;
pub mod sync;
pub mod views;

use fl_types::{IssueId, IssueRow, IssueState, Label, User};
use rusqlite::{Connection, Row};

/// Columns for `issue_row`. Join aliases: `i` = issues, `r` = repos, `u` = users.
pub const ISSUE_ROW_COLS: &str = "i.id, i.repo_id, r.owner || '/' || r.name, i.number, i.is_pr, i.state, \
     i.title, COALESCE(u.login, 'ghost'), i.comments_count, i.updated_at, \
     i.updated_at > COALESCE(i.last_viewed_at, 0)";

pub fn issue_row(r: &Row<'_>) -> rusqlite::Result<IssueRow> {
    let state: String = r.get(5)?;
    Ok(IssueRow {
        id: r.get(0)?,
        repo_id: r.get(1)?,
        repo: r.get(2)?,
        number: r.get(3)?,
        is_pr: r.get(4)?,
        state: IssueState::parse(&state).unwrap_or(IssueState::Open),
        title: r.get(6)?,
        author: r.get(7)?,
        comments: r.get(8)?,
        updated_at: r.get(9)?,
        unread: r.get(10)?,
    })
}

/// Build a `Page` from `limit + 1` fetched rows.
pub fn page<T>(mut items: Vec<T>, req: fl_types::PageReq) -> fl_types::Page<T> {
    let more = items.len() > req.limit as usize;
    items.truncate(req.limit as usize);
    fl_types::Page {
        items,
        next: more.then_some(req.offset + req.limit),
    }
}

pub fn label_row(r: &Row<'_>) -> rusqlite::Result<Label> {
    Ok(Label {
        id: r.get(0)?,
        name: r.get(1)?,
        color: r.get(2)?,
    })
}

pub fn user_row(r: &Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: r.get(0)?,
        login: r.get(1)?,
    })
}

/// Labels on one issue or PR, by name.
pub fn issue_labels(conn: &Connection, id: IssueId) -> rusqlite::Result<Vec<Label>> {
    conn.prepare_cached(
        "SELECT l.id, l.name, l.color FROM issue_labels il
         JOIN labels l ON l.id = il.label_id WHERE il.issue_id = ?1 ORDER BY l.name",
    )?
    .query_map([id], label_row)?
    .collect()
}

/// Fields of one issue or PR with a local edit not yet synced.
pub fn pending_fields(conn: &Connection, id: IssueId) -> rusqlite::Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT field FROM pending_fields WHERE table_name = 'issues' AND row_id = ?1",
    )?
    .query_map([id], |r| r.get(0))?
    .collect()
}

/// SQL that is true when the row `row` of `table` has a local edit not yet synced.
pub fn pending_exists(table: &str, row: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM pending_fields p WHERE p.table_name = '{table}' AND p.row_id = {row})"
    )
}
