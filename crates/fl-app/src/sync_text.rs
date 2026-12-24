//! What sync says in words: the engine only tells the kind of an error.

use fl_types::{SourceStatus, SyncError, SyncSource};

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
pub fn problem(e: &SyncError, now: i64) -> String {
    match e {
        SyncError::Offline => "No connection to GitHub. Forkline shows the saved data and tries again.".into(),
        SyncError::Limit { until } => {
            format!("GitHub's rate limit is reached. Sync goes on in about {} min.", ((until - now).max(1) + 59) / 60)
        }
        SyncError::NoAccess => "GitHub does not allow this.".into(),
        SyncError::NotFound => "GitHub does not have this any more.".into(),
        SyncError::Other(text) => format!("Sync stopped: {text}"),
    }
}

/// Why one source did not sync, and what to do. `None` when it did.
pub fn source_problem(s: &SourceStatus, now: i64) -> Option<String> {
    let name = source(&s.source);
    Some(match (s.error.as_ref()?, &s.source) {
        (SyncError::NoAccess, SyncSource::Repo { .. }) => {
            format!("GitHub does not let you see {name} any more. Unpin it or ask for access.")
        }
        (SyncError::NotFound, SyncSource::Repo { .. }) => format!("GitHub has no {name} for you. Unpin it or ask for access."),
        (SyncError::Other(text), _) => format!("{name}: {text}"),
        (e, _) => format!("{name}: {}", problem(e, now)),
    })
}
