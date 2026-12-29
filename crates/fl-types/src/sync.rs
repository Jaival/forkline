//! Sign-in state, what sync is doing, and the failed changes.

use serde::{Deserialize, Serialize};

use crate::{ActionId, RepoId, Timestamp};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthState {
    pub signed_in: bool,
    /// Viewer login, once known.
    pub login: Option<String>,
    /// False when the build has no `FORKLINE_GITHUB_CLIENT_ID`; device-flow
    /// sign-in is then unavailable and only `FORKLINE_GITHUB_TOKEN` works.
    pub client_id_configured: bool,
    /// True when `FORKLINE_GITHUB_TOKEN` supplies the token.
    pub env_override: bool,
}

/// Device-flow code to show the user. The device code itself stays in Rust.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u32,
    /// Seconds to wait between `auth_poll` calls.
    pub interval: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
/// A device flow that has no token yet. (A token comes back as
/// `fl_sync::engine::Polled::Done`.)
pub enum AuthPoll {
    /// Not approved yet; poll again after `interval` seconds.
    Pending { interval: u32 },
    Expired,
    Denied,
}

/// A write action that failed for good. Its optimistic change was rolled back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedAction {
    pub id: ActionId,
    /// Short human text, e.g. "Comment on owner/repo#12".
    pub summary: String,
    pub error: String,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncStatus {
    /// The oldest success of the inbox, the searches and each pinned repo;
    /// `None` until each of them was tried once.
    pub last_synced_at: Option<Timestamp>,
    pub pending_actions: u32,
    pub failed_actions: u32,
    /// The user must sign in, and why.
    pub error: Option<String>,
    /// What stops every source. A source's own failure is in `sources`.
    pub problem: Option<SyncError>,
    /// Pinned repos that had their first deep sync (or whose first one
    /// failed), and all pinned repos. While `repos_synced < repos_pinned` the
    /// account block shows the progress.
    pub repos_synced: u32,
    pub repos_pinned: u32,
    /// A minor problem, shown once and muted (e.g. Explore has no access to
    /// one org).
    pub note: Option<String>,
    /// At most 100.
    pub sources: Vec<SourceStatus>,
}

/// Something that is asked for on its own schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncSource {
    Inbox,
    Searches,
    /// The list of the user's own and starred repos.
    RepoList,
    Explore,
    /// A pinned repo; `name` is `owner/name`.
    Repo { id: RepoId, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStatus {
    pub source: SyncSource,
    pub last_synced_at: Option<Timestamp>,
    /// Why the last try failed.
    pub error: Option<SyncError>,
    pub running: bool,
}

/// Why sync does not get on. The interface chooses the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncError {
    /// No connection to GitHub.
    Offline,
    /// GitHub's rate limit; sync goes on at `until`.
    Limit { until: Timestamp },
    NoAccess,
    NotFound,
    Other(String),
}
