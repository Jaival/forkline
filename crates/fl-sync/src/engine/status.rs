//! What the interface shows about sync.

use fl_types::SyncStatus;

use super::{Blocked, Engine};
use crate::{Result, now, read};

impl Engine {
    pub async fn status(&self) -> Result<SyncStatus> {
        let mut s = read(&self.db, |c| Ok(fl_db::queries::sync::status(c)?)).await?;
        let rt = self.rt();
        let now = now();
        if let Some(until) = rt.paused_until.filter(|t| *t > now) {
            s.paused = true;
            let mins = (until - now + 59) / 60;
            s.error = Some(format!("GitHub rate limit. Sync resumes in about {mins} min."));
        } else {
            s.error = match &rt.blocked {
                Some(Blocked::Rejected) => Some("GitHub rejected the token. Sign in again.".into()),
                Some(Blocked::WrongUser(why)) => Some(why.clone()),
                None => rt.error.clone(),
            };
        }
        s.note.clone_from(&rt.note);
        Ok(s)
    }
}
