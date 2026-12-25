//! What syncs, when and in which order.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fl_db::sync_state::{SourceKey, make_due, save_failure, state, synced_repos};
use fl_types::{Scope, SyncError};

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

    /// Ask every source again, however fresh it is. Not the inbox: it is asked
    /// every minute, and GitHub says how often it may be (`X-Poll-Interval`).
    pub async fn sync_now(&self) -> Result<()> {
        write(&self.db, |c| {
            let tx = c.transaction()?;
            for key in [SourceKey::Repos, SourceKey::Searches, SourceKey::Explore] {
                make_due(&tx, key)?;
            }
            for id in synced_repos(&tx)? {
                make_due(&tx, SourceKey::Repo(id))?;
            }
            Ok(tx.commit()?)
        })
        .await?;
        self.wake();
        Ok(())
    }

    /// Fetch the cached issues and PRs `ids` from GitHub now: the one on show,
    /// or those of a batch merge, so its rules see fresh checks and
    /// mergeability. Refreshes run one after the other. An item that another
    /// one fetched in the meantime is not fetched again.
    pub async fn refresh(&self, mut ids: Vec<i64>) -> Result<()> {
        let asked = Instant::now();
        let mut refreshed = self.refreshed.lock().await;
        ids.retain(|id| refreshed.get(id).is_none_or(|at| *at < asked));
        if ids.is_empty() {
            return Ok(());
        }
        if let Some(until) = self.rt().paused_until.filter(|t| *t > now()) {
            return Err(Error::RateLimited { until });
        }
        self.check_budget()?;
        let token = self.verified_token().await?.ok_or(Error::Unauthorized)?;
        let result = sync::refresh(&self.gh, &token, &self.db, &ids).await;
        if result.is_ok() {
            let at = Instant::now();
            refreshed.extend(ids.into_iter().map(|id| (id, at)));
        }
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
        if let Err(e) = &result {
            // `try_sync` has noted a 401 with the token it used.
            self.note_github_error(None, e);
        }
        let mut rt = self.rt();
        rt.error = match result {
            Err(e @ (Error::Db(_) | Error::Invalid(_) | Error::Api { .. })) => Some(e.to_string()),
            _ => None,
        };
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

    /// Sync whatever is due with `token`. Stops between sources when the user
    /// signs out or in again; that sign-in wakes a new pass.
    async fn sync_due(&self, token: &str) -> Result<()> {
        let replaced = || self.rt().token.as_deref() != Some(token);
        let now = now();
        let emit = |s: Scope| self.emit(s);
        let (repos_due, inbox_due, searches_due, explore_due, due) = read(&self.db, move |c| {
            let due = |key, every| Ok::<_, Error>(state(c, key)?.is_due(now, every));
            let inbox = state(c, SourceKey::Inbox)?;
            let inbox_due = inbox.is_due(now, inbox.poll_interval.unwrap_or(0).max(NOTIFICATIONS_MIN));
            let mut repos = Vec::new();
            for id in synced_repos(c)? {
                if due(SourceKey::Repo(id), DEEP_EVERY)? {
                    repos.push(id);
                }
            }
            Ok((
                due(SourceKey::Repos, REPOS_EVERY)?,
                inbox_due,
                due(SourceKey::Searches, DEEP_EVERY)?,
                due(SourceKey::Explore, REPOS_EVERY)?,
                repos,
            ))
        })
        .await?;

        if repos_due {
            let run = async {
                sync::repos(&self.gh, token, &self.db, now, &emit).await?;
                if write(&self.db, move |c| Ok(sync::auto_pin(c, now)?)).await? > 0 {
                    emit(Scope::REPOS);
                    // The new pins are due on the next pass.
                    self.wake();
                }
                Ok(())
            };
            self.run_source(SourceKey::Repos, now, run).await?;
        }
        if replaced() {
            return Ok(());
        }
        if inbox_due {
            let run = async {
                sync::notifications(&self.gh, token, &self.db, now, &emit).await?;
                self.check_budget()?;
                sync::inbox_items(&self.gh, token, &self.db, &emit).await
            };
            self.run_source(SourceKey::Inbox, now, run).await?;
        }
        for id in due {
            if replaced() {
                return Ok(());
            }
            self.check_budget()?;
            self.run_source(SourceKey::Repo(id), now, sync::deep(&self.gh, token, &self.db, id, now, &emit)).await?;
        }
        if replaced() {
            return Ok(());
        }
        if searches_due {
            self.check_budget()?;
            self.run_source(SourceKey::Searches, now, sync::searches(&self.gh, token, &self.db, now, &emit)).await?;
        }
        if replaced() {
            return Ok(());
        }
        // Explore goes last: it is the first thing to skip when the budget is
        // low.
        if explore_due && !self.gh.rate().is_some_and(|(remaining, _)| remaining < LOW_REMAINING) {
            let failed = self.run_source(SourceKey::Explore, now, sync::explore(&self.gh, token, &self.db, now, &emit)).await?;
            // Explore is optional (an org may block OAuth Apps): a muted
            // note, once per launch, not an alert.
            let mut rt = self.rt();
            rt.note = failed.map(|e| format!("Explore: {e}")).filter(|note| rt.noted.insert(note.clone()));
        }
        Ok(())
    }

    /// Run one source and keep how it went. An error that would stop the
    /// other sources too is not the source's: it comes back as `Err`, and the
    /// source stays due. Any other error is `Ok(Some(error))`.
    async fn run_source(&self, key: SourceKey, now: i64, run: impl Future<Output = Result<()>>) -> Result<Option<Error>> {
        self.rt().running = Some(key);
        let result = run.await;
        self.rt().running = None;
        match result {
            Ok(()) => Ok(None),
            Err(e) if e.stops_the_pass() => Err(e),
            Err(e) => {
                let error = SyncError::from(&e);
                write(&self.db, move |c| Ok(save_failure(c, key, now, &error)?)).await?;
                self.emit(Scope::SYNC);
                Ok(Some(e))
            }
        }
    }
}
