//! Inbox (notifications) queries.

use fl_types::{InboxFilter, InboxRow, Page, PageReq};
use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};

use super::{page, pending_exists};

/// Condition for a notification that is in the inbox (alias `n`): not done, not snoozed.
pub const IN_INBOX: &str = "n.done = 0 \
     AND (n.done_at IS NULL OR n.updated_at > n.done_at) \
     AND (n.snoozed_until IS NULL OR n.snoozed_until <= CAST(strftime('%s','now') AS INTEGER))";

/// `req` must be clamped.
pub fn inbox_sql(f: &InboxFilter, req: PageReq) -> (String, Vec<Value>) {
    let mut args = Vec::<Value>::new();
    let mut where_ = String::from(IN_INBOX);
    if let Some(repo_id) = f.repo_id {
        where_.push_str(" AND n.repo_id = ?");
        args.push(repo_id.into());
    }
    if f.unread_only {
        where_.push_str(" AND n.unread = 1");
    }
    let order = if f.grouped {
        "n.repo_id, n.updated_at DESC"
    } else {
        "n.updated_at DESC"
    };
    args.push((req.limit + 1).into());
    args.push(req.offset.into());
    let pending = pending_exists("notifications", "CAST(n.id AS INTEGER)");
    let sql = format!(
        "SELECT n.id, n.repo_id, r.owner || '/' || r.name, n.subject_type, n.issue_id,
                n.title, n.reason, n.unread, n.updated_at, {pending}
         FROM notifications n JOIN repos r ON r.id = n.repo_id
         WHERE {where_} ORDER BY {order} LIMIT ? OFFSET ?"
    );
    (sql, args)
}

pub fn list(conn: &Connection, f: &InboxFilter, req: PageReq) -> rusqlite::Result<Page<InboxRow>> {
    let req = req.clamped();
    let (sql, args) = inbox_sql(f, req);
    let rows = conn
        .prepare_cached(&sql)?
        .query_map(params_from_iter(args), |r| {
            let subject_type: String = r.get(3)?;
            Ok(InboxRow {
                id: r.get(0)?,
                repo_id: r.get(1)?,
                repo: r.get(2)?,
                is_pr: subject_type == "PullRequest",
                subject_type,
                issue_id: r.get(4)?,
                title: r.get(5)?,
                reason: r.get(6)?,
                unread: r.get(7)?,
                updated_at: r.get(8)?,
                pending: r.get(9)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(page(rows, req))
}

/// A thread in the inbox whose issue or pull request is not in the cache.
pub struct MissingItem {
    pub thread: String,
    pub owner: String,
    pub name: String,
    pub number: i64,
}

pub fn missing_items_sql() -> String {
    format!(
        "SELECT n.id, r.owner, r.name, n.subject_number FROM notifications n JOIN repos r ON r.id = n.repo_id
         WHERE n.issue_id IS NULL AND n.subject_number IS NOT NULL AND n.subject_refused = 0 AND {IN_INBOX}
         ORDER BY n.updated_at DESC, n.id LIMIT 50"
    )
}

/// The newest 50 items to ask GitHub for.
pub fn missing_items(conn: &Connection) -> rusqlite::Result<Vec<MissingItem>> {
    conn.prepare_cached(&missing_items_sql())?
        .query_map([], |r| Ok(MissingItem { thread: r.get(0)?, owner: r.get(1)?, name: r.get(2)?, number: r.get(3)? }))?
        .collect()
}

/// Unread notifications in the inbox (the rail badge).
pub fn unread_count(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM notifications n WHERE {IN_INBOX} AND n.unread = 1"),
        [],
        |r| r.get(0),
    )
}

/// Mark done locally; it returns only after a later update.
pub fn set_done(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE notifications SET done_at = MAX(?2, updated_at), snoozed_until = NULL WHERE id = ?1",
        rusqlite::params![id, now],
    )?;
    Ok(n > 0)
}

/// Take back the snoozes that ended by `now`. They are in the inbox already;
/// the count says whether a list must read it again.
pub fn end_snoozes(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    conn.execute("UPDATE notifications SET snoozed_until = NULL WHERE snoozed_until <= ?1", [now])
}

/// Hide until the unix time `until`.
pub fn snooze(conn: &Connection, id: &str, until: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE notifications SET snoozed_until = ?2 WHERE id = ?1",
        rusqlite::params![id, until],
    )?;
    Ok(n > 0)
}
