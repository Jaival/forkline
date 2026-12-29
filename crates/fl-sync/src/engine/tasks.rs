//! What the user waits for: their changes on the way to GitHub, and the
//! sources that sync because they asked or for the first time.
//!
//! What is left of a task is in the database. What GitHub already has is not,
//! so the end of a task is kept here, in memory.

use fl_db::sync_state::SourceKey;
use fl_types::{Action, ActionId, SyncError, SyncSource, Task, TaskOf, TaskState, Timestamp};
use rusqlite::Connection;

use super::{Engine, Runtime};
use crate::{Error, Result, now, read};

/// How many ended tasks to keep. A batch counts its sent changes here too.
const KEEP: usize = 20;

/// The end of a task, or of the first part of a batch.
pub(super) struct Over {
    key: String,
    at: Timestamp,
    what: Ended,
}

enum Ended {
    /// `last` was sent last. For a moment it is still in the queue.
    Change { action: Option<Action>, place: String, sent: u32, last: ActionId },
    Source(SourceKey),
}

/// Changes of one kind made in the same second, which "Done all" and a batch
/// merge are. Those GitHub refused are a group for each reason.
pub(super) struct Group {
    key: String,
    /// The oldest one. `None`: this version cannot read it.
    action: Option<Action>,
    place: String,
    ids: Vec<ActionId>,
    /// The one that is being sent.
    sending: Option<ActionId>,
    refused: Option<String>,
}

fn groups(conn: &Connection) -> Result<Vec<Group>> {
    let mut stmt = conn.prepare_cached(
        "WITH g AS (
           SELECT min(id) AS first, json_group_array(id) AS ids, sum(CASE in_flight WHEN 1 THEN id END) AS sending
           FROM action_queue GROUP BY kind, created_at, CASE state WHEN 'failed' THEN COALESCE(last_error, '') END)
         SELECT CASE q.state WHEN 'failed' THEN 'refused:' || q.id ELSE q.kind || ':' || q.created_at END,
                q.payload_json,
                CASE q.target_table
                  WHEN 'notifications' THEN (SELECT title FROM notifications WHERE id = CAST(q.target_id AS TEXT))
                  ELSE (SELECT r.name || ' #' || i.number FROM issues i JOIN repos r ON r.id = i.repo_id
                        WHERE i.id = CASE q.target_table
                          WHEN 'review_threads' THEN (SELECT pr_id FROM review_threads WHERE id = q.target_id)
                          ELSE q.target_id END)
                END,
                g.ids, g.sending, CASE q.state WHEN 'failed' THEN COALESCE(q.last_error, '') END
         FROM g JOIN action_queue q ON q.id = g.first ORDER BY g.first LIMIT 100",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let action = serde_json::from_str(&r.get::<_, String>(1)?).ok();
        let refused: Option<String> = r.get(5)?;
        // It fails when its turn comes. Then the user can discard it.
        if action.is_none() && refused.is_none() {
            continue;
        }
        out.push(Group {
            key: r.get(0)?,
            action,
            place: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ids: serde_json::from_str(&r.get::<_, String>(3)?).map_err(|e| Error::Invalid(format!("bad action ids: {e}")))?,
            sending: r.get(4)?,
            refused,
        });
    }
    Ok(out)
}

impl Engine {
    /// What the user waits for, what GitHub refused and what ended lately.
    pub async fn tasks(&self) -> Result<Vec<Task>> {
        let (groups, sources) =
            read(&self.db, |c| Ok((groups(c)?, fl_db::queries::sync::status(c)?.sources))).await?;
        let rt = self.rt();
        let mut out = Vec::new();
        for mut group in groups {
            let mut sent = 0;
            if let Some(Ended::Change { sent: before, last, .. }) = rt.over.iter().find(|o| o.key == group.key).map(|o| &o.what) {
                group.ids.retain(|id| id != last);
                group.sending = group.sending.filter(|id| id != last);
                sent = *before;
            }
            if group.ids.is_empty() {
                continue;
            }
            let state = match (group.refused, group.sending) {
                (Some(why), _) => TaskState::Refused(SyncError::Other(why)),
                (None, Some(_)) => TaskState::Runs,
                (None, None) => TaskState::Waits,
            };
            out.push(Task {
                key: group.key,
                total: sent + group.ids.len() as u32,
                what: TaskOf::Change { action: group.action, ids: group.ids },
                place: group.place,
                sent,
                state,
            });
        }
        for source in &sources {
            let key = SourceKey::from(&source.source);
            let first = matches!(key, SourceKey::Repo(_)) && source.last_synced_at.is_none() && source.error.is_none();
            let state = match &source.error {
                _ if rt.asked.contains(&key) || first => {
                    if rt.running.contains(&key) { TaskState::Runs } else { TaskState::Waits }
                }
                // Explore is optional: only its source says that it failed.
                Some(why) if key != SourceKey::Explore => TaskState::Refused(why.clone()),
                _ => continue,
            };
            out.push(source_task(key, source.source.clone(), state));
        }
        let ended: Vec<Task> = rt.over.iter().filter(|o| out.iter().all(|t| t.key != o.key)).filter_map(|o| o.task(&sources)).collect();
        out.extend(ended);
        Ok(out)
    }

    /// The change that is being sent, for [`Runtime::sent`].
    pub(super) async fn sending(&self) -> Option<Group> {
        // The tray can do without it, the change cannot.
        let groups = read(&self.db, groups).await.ok()?;
        groups.into_iter().find(|g| g.sending.is_some())
    }
}

impl Over {
    /// `None` for a repo that is no longer pinned.
    fn task(&self, sources: &[fl_types::SourceStatus]) -> Option<Task> {
        let state = TaskState::Over { at: self.at };
        Some(match &self.what {
            Ended::Change { action, place, sent, .. } => Task {
                key: self.key.clone(),
                what: TaskOf::Change { action: action.clone(), ids: Vec::new() },
                place: place.clone(),
                total: *sent,
                sent: *sent,
                state,
            },
            Ended::Source(key) => {
                let source = sources.iter().find(|s| SourceKey::from(&s.source) == *key)?;
                source_task(*key, source.source.clone(), state)
            }
        })
    }
}

fn source_task(key: SourceKey, source: SyncSource, state: TaskState) -> Task {
    Task { key: format!("sync:{key}"), what: TaskOf::Source(source), place: String::new(), total: 1, sent: 0, state }
}

impl Runtime {
    /// GitHub has the change of `group` that was being sent.
    pub(super) fn sent(&mut self, group: Group) {
        let Some(id) = group.sending else { return };
        let before = self.over.iter().position(|o| o.key == group.key).map(|ix| self.over.remove(ix));
        let what = match before.map(|o| o.what) {
            Some(Ended::Change { action, place, sent, .. }) => Ended::Change { action, place, sent: sent + 1, last: id },
            _ => Ended::Change { action: group.action, place: group.place, sent: 1, last: id },
        };
        self.ended(group.key, what);
    }

    /// `key` was asked for and has synced.
    pub(super) fn synced(&mut self, key: SourceKey) {
        let name = format!("sync:{key}");
        self.over.retain(|o| o.key != name);
        self.ended(name, Ended::Source(key));
    }

    fn ended(&mut self, key: String, what: Ended) {
        self.over.push(Over { key, at: now(), what });
        if self.over.len() > KEEP {
            self.over.remove(0);
        }
    }
}
