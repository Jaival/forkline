//! What sync says about an error in words: the engine only tells its kind.

use fl_types::{SyncError, SyncSource};

use crate::text::clock;

pub fn source(s: &SyncSource) -> &str {
    match s {
        SyncSource::Inbox => "Inbox",
        SyncSource::Searches => "Searches",
        SyncSource::RepoList => "Repository list",
        SyncSource::Explore => "Explore",
        SyncSource::Repo { name, .. } => name,
    }
}

/// What stops all of sync, and what happens next.
pub fn problem(e: &SyncError) -> String {
    match e {
        SyncError::Offline => "No connection to GitHub. Forkline shows the saved data and tries again.".into(),
        // One of GitHub's two limits is enough: some sources can go on.
        SyncError::Limit { until } => format!("GitHub's hourly limit is reached. What is left goes on at {}.", clock(*until)),
        SyncError::NoAccess => "GitHub does not allow this.".into(),
        SyncError::NotFound => "GitHub does not have this any more.".into(),
        SyncError::Other(text) => format!("Sync stopped: {text}"),
    }
}

/// Why one source did not sync, and what to do.
pub fn source_problem(s: &SyncSource, e: &SyncError) -> String {
    let name = source(s);
    match (e, s) {
        (SyncError::NoAccess, SyncSource::Repo { .. }) => {
            format!("GitHub does not let you see {name} any more. Unpin it or ask for access.")
        }
        (SyncError::NotFound, SyncSource::Repo { .. }) => format!("GitHub has no {name} for you. Unpin it or ask for access."),
        (SyncError::Other(text), _) => format!("{name}: {text}"),
        (e, _) => format!("{name}: {}", problem(e)),
    }
}
