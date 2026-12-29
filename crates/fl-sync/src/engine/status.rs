//! What the interface shows about sync.

use fl_db::sync_state::SourceKey;
use fl_types::{Scope, SyncError, SyncStatus};

use super::{Blocked, Engine, Runtime};
use crate::github::Api;
use crate::{Result, read};

impl Engine {
    pub async fn status(&self) -> Result<SyncStatus> {
        let mut s = read(&self.db, |c| Ok(fl_db::queries::sync::status(c)?)).await?;
        let rt = self.rt();
        s.error = rt.blocked.as_ref().map(|b| match b {
            Blocked::Rejected => "GitHub rejected the token. Sign in again.".into(),
            Blocked::WrongUser(why) => why.clone(),
        });
        s.problem = self.problem(&rt);
        s.note.clone_from(&rt.note);
        for source in &mut s.sources {
            source.running = rt.running.contains(&SourceKey::from(&source.source));
        }
        Ok(s)
    }

    /// What stops all of sync.
    fn problem(&self, rt: &Runtime) -> Option<SyncError> {
        match self.limit(&Api::ALL) {
            Some(until) => Some(SyncError::Limit { until }),
            None if self.gh.offline() => Some(SyncError::Offline),
            None => rt.error.as_ref().or(rt.inbox_error.as_ref()).cloned().map(SyncError::Other),
        }
    }

    /// Report the part of the status that is not in the database, if it
    /// changed since the last report. A limit ends without an event, so each
    /// pass calls this.
    pub(super) fn tell(&self) {
        let news = {
            let mut rt = self.rt();
            let now = (self.problem(&rt), rt.note.clone());
            std::mem::replace(&mut rt.told, now.clone()) != now
        };
        if news {
            self.emit(Scope::SYNC);
        }
    }
}
