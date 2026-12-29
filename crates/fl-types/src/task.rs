//! What the activity tray shows.

use serde::{Deserialize, Serialize};

use crate::{Action, ActionId, SyncError, SyncSource, Timestamp};

/// Something the user waits for: changes made in one go, or a source that
/// syncs because the user asked, or for the first time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    /// The same for as long as the task lives.
    pub key: String,
    pub what: TaskOf,
    /// Where the first change goes: "relay #12", or the title of a
    /// notification. Empty for a source.
    pub place: String,
    /// How many changes it is, and how many of them GitHub has.
    pub total: u32,
    pub sent: u32,
    pub state: TaskState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TaskOf {
    /// `ids` are those still in the queue, `action` is the first of them.
    /// `None`: another version of the app queued it, and this one cannot read it.
    Change { action: Option<Action>, ids: Vec<ActionId> },
    Source(SyncSource),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Waits,
    Runs,
    Over { at: Timestamp },
    /// A change was undone here; a source is tried again later.
    Refused(SyncError),
}
