//! What syncs, when and in which order.

use std::sync::Arc;
use std::time::Duration;

use fl_db::sync_state::{REPO_KEY_SQL, SourceKey, State, save_state, state};
use fl_types::Scope;

use super::Engine;
use crate::github::LOW_REMAINING;
use crate::{Error, Result, now, read, sync, write};

/// Loop tick: picks up newly pinned repos and due work.
const TICK: Duration = Duration::from_secs(10);
const REPOS_EVERY: i64 = 30 * 60;
const DEEP_EVERY: i64 = 5 * 60;
const NOTIFICATIONS_MIN: i64 = 60;

impl Engine {
    /// Run sync soon (e.g. after pinning a repo).
    pub fn wake(&self) {
        self.wake_sync.notify_one();
    }

    /// Fetch the cached issues and PRs `ids` from GitHub now (e.g. before a
    /// batch merge, so its rules see fresh checks and mergeability).
    pub async fn refresh(&self, ids: Vec<i64>) -> Result<()> {
        let token = self.verified_token().await?.ok_or(Error::Unauthorized)?;
        let result = sync::refresh(&self.gh, &token, &self.db, &ids).await;
        if let Err(e) = &result {
            self.note_github_error(Some(&token), e);
        }
        self.emit(Scope::ISSUES | Scope::PR);
        result
    }

    pub async fn run_sync(self: Arc<Self>) {
        loop {
            self.sync_once().await;
            tokio::select! {
                () = self.wake_sync.notified() => {}
                () = tokio::time::sleep(TICK) => {}
            }
        }
    }

    /// One pass over whatever is due. Errors end up in `SyncStatus`.
    pub async fn sync_once(&self) {
        let was_paused = self.paused();
        let result = self.try_sync().await;
        let mut rt = self.rt();
        match result {
            Ok(()) => rt.error = None,
            Err(e @ (Error::RateLimited { .. } | Error::Unauthorized)) => {
                drop(rt);
                // `try_sync` has noted a 401 with the token it used.
                self.note_github_error(None, &e);
                rt = self.rt();
            }
            Err(e) => rt.error = Some(e.to_string()),
        }
        if was_paused && !rt.paused_until.is_some_and(|t| t > now()) {
            rt.paused_until = None;
        }
        drop(rt);
        self.emit(Scope::SYNC);
    }

    /// Pause before the budget runs out.
    fn check_budget(&self) -> Result<()> {
        match self.gh.rate() {
            Some((remaining, reset)) if remaining < LOW_REMAINING && reset > now() => Err(Error::RateLimited { until: reset }),
            _ => Ok(()),
        }
    }

    async fn try_sync(&self) -> Result<()> {
        if self.paused() {
            return Ok(());
        }
        self.check_budget()?;
        let Some(token) = self.verified_token().await? else { return Ok(()) };
        let result = self.sync_due(&token).await;
        if let Err(e) = &result {
            self.note_github_error(Some(&token), e);
        }
        result
    }

    /// Sync whatever is due with `token`. Stops between stages when the user
    /// signs out or in again; that sign-in wakes a new pass.
    async fn sync_due(&self, token: &str) -> Result<()> {
        let replaced = || self.rt().token.as_deref() != Some(token);
        let now = now();
        let emit = |s: Scope| self.emit(s);
        let (repos, searches, notes, due) = read(&self.db, move |c| {
            let repos = state(c, SourceKey::Repos)?.last_synced_at.unwrap_or(0);
            let searches = state(c, SourceKey::Searches)?.last_synced_at.unwrap_or(0);
            let n = state(c, SourceKey::Inbox)?;
            let notes = n.last_synced_at.unwrap_or(0) + n.poll_interval.unwrap_or(0).max(NOTIFICATIONS_MIN);
            let due: Vec<(i64, String)> = c
                .prepare(&format!(
                    "SELECT r.id, r.owner || '/' || r.name FROM repos r
                     LEFT JOIN sync_state s ON s.key = {REPO_KEY_SQL}
                     WHERE r.pinned = 1 AND r.sync_enabled = 1 AND COALESCE(s.last_synced_at, 0) + ?1 <= ?2"
                ))?
                .query_map([DEEP_EVERY, now], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok((repos, searches, notes, due))
        })
        .await?;

        let repos_due = repos + REPOS_EVERY <= now;
        if repos_due {
            sync::repos(&self.gh, token, &self.db, now, &emit).await?;
            if write(&self.db, move |c| Ok(sync::auto_pin(c, now)?)).await? > 0 {
                emit(Scope::REPOS);
                // The new pins are due on the next pass.
                self.wake();
            }
        }
        if replaced() {
            return Ok(());
        }
        if notes <= now {
            sync::notifications(&self.gh, token, &self.db, now, &emit).await?;
        }
        let mut repo_error = None;
        for (repo_id, full_name) in due {
            if replaced() {
                return Ok(());
            }
            self.check_budget()?;
            let run = sync::deep(&self.gh, token, &self.db, repo_id, now, &emit);
            if let Some(e) = self.run_source(SourceKey::Repo(repo_id), now, run).await? {
                repo_error = Some(format!("{full_name}: {e}"));
            }
        }
        if replaced() {
            return Ok(());
        }
        if searches + DEEP_EVERY <= now {
            self.check_budget()?;
            let run = sync::searches(&self.gh, token, &self.db, now, &emit);
            if let Some(e) = self.run_source(SourceKey::Searches, now, run).await? {
                repo_error = repo_error.or(Some(format!("Search: {e}")));
            }
        }
        if replaced() {
            return Ok(());
        }
        // Explore goes last on the repo tick: it is the first thing to skip
        // when the budget is low.
        if repos_due && !self.gh.rate().is_some_and(|(remaining, _)| remaining < LOW_REMAINING) {
            match sync::explore(&self.gh, token, &self.db, now, &emit).await {
                Ok(()) => self.rt().note = None,
                Err(e) if e.stops_the_pass() => return Err(e),
                // Explore is optional (an org may block OAuth Apps): a
                // muted note, once per launch, not a sync error.
                Err(e) => {
                    let note = format!("Explore: {e}");
                    let mut rt = self.rt();
                    rt.note = rt.noted.insert(note.clone()).then_some(note);
                }
            }
        }
        match repo_error {
            Some(e) => Err(Error::Invalid(e)),
            None => Ok(()),
        }
    }

    /// Run one source. `Ok(Some(error))`: it failed, but the others can go on
    /// (e.g. one repo was deleted). It then waits its turn like a synced one.
    async fn run_source(&self, key: SourceKey, now: i64, run: impl Future<Output = Result<()>>) -> Result<Option<Error>> {
        match run.await {
            Ok(()) => Ok(None),
            Err(e) if e.stops_the_pass() => Err(e),
            Err(e) => {
                write(&self.db, move |c| Ok(save_state(c, key, &State::synced(now))?)).await?;
                Ok(Some(e))
            }
        }
    }
}
