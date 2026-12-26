//! What syncs, when and in which order.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use fl_db::queries::inbox::end_snoozes;
use fl_db::sync_state::{SourceKey, make_due, save_failure, state, synced_repos};
use fl_types::{Scope, SyncError};
use tokio::sync::Notify;

use super::Engine;
use crate::github::Api;
use crate::{Error, Result, now, read, sync, write};

/// Loop tick: picks up newly pinned repos and due work.
const TICK: Duration = Duration::from_secs(10);
const REPOS_EVERY: i64 = 30 * 60;
const DEEP_EVERY: i64 = 5 * 60;
const NOTIFICATIONS_MIN: i64 = 60;

impl Engine {
    /// Run sync soon (e.g. after pinning a repo).
    pub fn wake(&self) {
        self.wake_inbox.notify_one();
        self.wake_sync.notify_one();
    }

    /// The repo on screen: when it is due, it syncs before older ones.
    pub fn show_repo(&self, id: Option<i64>) {
        self.rt().on_screen = id;
    }

    /// Ask every source again, however fresh it is. Not the inbox: it is asked
    /// every minute, and GitHub says how often it may be (`X-Poll-Interval`).
    pub async fn sync_now(&self) -> Result<()> {
        let asked = write(&self.db, |c| {
            let tx = c.transaction()?;
            let repos = synced_repos(&tx)?.into_iter().map(SourceKey::Repo);
            let asked: Vec<_> = [SourceKey::Repos, SourceKey::Searches, SourceKey::Explore].into_iter().chain(repos).collect();
            for key in &asked {
                make_due(&tx, *key)?;
            }
            tx.commit()?;
            Ok(asked)
        })
        .await?;
        self.rt().asked = asked;
        self.emit(Scope::SYNC);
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
        self.may_ask(&[Api::Graphql])?;
        let token = self.verified_token().await?.ok_or(Error::Unauthorized)?;
        let emit = |scopes| self.emit(scopes);
        let result = loop {
            let taken = self.taken.load(Ordering::Relaxed);
            let result = sync::refresh(&self.gh, &token, &self.db, &ids, &emit).await;
            if result.is_err() || self.taken.load(Ordering::Relaxed) == taken {
                break result;
            }
            // GitHub may have read the items before it took a change, and the
            // old state is now in the cache.
            self.may_ask(&[Api::Graphql])?;
        };
        if result.is_ok() {
            let at = Instant::now();
            refreshed.extend(ids.into_iter().map(|id| (id, at)));
        }
        if let Err(e) = &result {
            self.note_github_error(Some(&token), e);
        }
        self.tell();
        result
    }

    /// Two loops: the inbox does not wait for a long sync of the others.
    pub async fn run_sync(self: Arc<Self>) {
        let inbox = async {
            loop {
                self.inbox_pass().await;
                next_tick(&self.wake_inbox).await;
            }
        };
        let others = async {
            loop {
                self.others_pass().await;
                next_tick(&self.wake_sync).await;
            }
        };
        tokio::join!(inbox, others);
    }

    /// One pass over whatever is due, for tests. Errors end up in `SyncStatus`.
    pub async fn sync_once(&self) {
        self.others_pass().await;
        self.inbox_pass().await;
    }

    async fn inbox_pass(&self) {
        // Local, so also offline and signed out.
        if write(&self.db, |c| Ok(end_snoozes(c, now())?)).await.is_ok_and(|ended| ended > 0) {
            self.emit(Scope::INBOX);
        }
        let error = self.pass(async |token| self.sync_inbox(token).await).await;
        self.rt().inbox_error = error;
        self.tell();
    }

    async fn others_pass(&self) {
        let error = self.pass(async |token| self.sync_others(token).await).await;
        self.rt().error = error;
        self.tell();
    }

    /// Run `sync` with the token. The result is what stopped it, if
    /// `SyncStatus` does not show that in another way.
    async fn pass(&self, sync: impl AsyncFnOnce(&str) -> Result<()>) -> Option<String> {
        let result = async {
            let Some(token) = self.verified_token().await? else { return Ok(()) };
            let result = sync(&token).await;
            if let Err(e) = &result {
                self.note_github_error(Some(&token), e);
            }
            result
        };
        match result.await {
            Err(e @ (Error::Db(_) | Error::Invalid(_) | Error::Api { .. })) => Some(e.to_string()),
            _ => None,
        }
    }

    async fn sync_inbox(&self, token: &str) -> Result<()> {
        let now = now();
        let due = read(&self.db, move |c| {
            let inbox = state(c, SourceKey::Inbox)?;
            Ok(inbox.is_due(now, inbox.poll_interval.unwrap_or(0).max(NOTIFICATIONS_MIN)))
        });
        if due.await? {
            let emit = |s: Scope| self.emit(s);
            let run = async {
                sync::notifications(&self.gh, token, &self.db, now, &emit).await?;
                // While GraphQL rests, the unknown items wait for the next poll.
                if self.may_ask(&[Api::Graphql]).is_err() {
                    return Ok(());
                }
                sync::inbox_items(&self.gh, token, &self.db, &emit).await
            };
            self.run_source(token, SourceKey::Inbox, &[Api::Rest], run).await?;
        }
        Ok(())
    }

    /// Sync whatever is due, except the inbox.
    async fn sync_others(&self, token: &str) -> Result<()> {
        let emit = |s: Scope| self.emit(s);
        if self.is_due(SourceKey::Repos, REPOS_EVERY).await? {
            let now = now();
            let run = async {
                sync::repos(&self.gh, token, &self.db, now, &emit).await?;
                if write(&self.db, move |c| Ok(sync::auto_pin(c, now)?)).await? > 0 {
                    emit(Scope::REPOS);
                }
                Ok(())
            };
            self.run_source(token, SourceKey::Repos, &[Api::Rest], run).await?;
        }
        // Before the repositories: these are few requests, and a first sync of
        // the repositories is long.
        if self.is_due(SourceKey::Searches, DEEP_EVERY).await? {
            let run = sync::searches(&self.gh, token, &self.db, now(), &emit);
            self.run_source(token, SourceKey::Searches, &[Api::Graphql], run).await?;
        }
        let mut tried = Vec::new();
        while let Some(id) = self.next_repo(&tried).await? {
            tried.push(id);
            // Its labels must be there before its issues, so it needs both.
            let run = sync::deep(&self.gh, token, &self.db, id, now(), &emit);
            self.run_source(token, SourceKey::Repo(id), &Api::ALL, run).await?;
        }
        // Explore goes last: it is the first thing to skip when the budget is
        // low.
        if self.is_due(SourceKey::Explore, REPOS_EVERY).await? {
            let run = sync::explore(&self.gh, token, &self.db, now(), &emit);
            self.run_source(token, SourceKey::Explore, &[Api::Rest], run).await?;
        }
        Ok(())
    }

    async fn is_due(&self, key: SourceKey, every: i64) -> Result<bool> {
        read(&self.db, move |c| Ok(state(c, key)?.is_due(now(), every))).await
    }

    /// The due repo to sync next: a new one, else the one on screen, else the
    /// one synced longest ago. `tried`: those this pass had already.
    async fn next_repo(&self, tried: &[i64]) -> Result<Option<i64>> {
        let (tried, on_screen, now) = (tried.to_vec(), self.rt().on_screen, now());
        read(&self.db, move |c| {
            let mut first = None;
            for id in synced_repos(c)?.into_iter().filter(|id| !tried.contains(id)) {
                let state = state(c, SourceKey::Repo(id))?;
                if state.is_due(now, DEEP_EVERY) {
                    let rank = (state.last_synced_at.is_some(), Some(id) != on_screen, state.last_synced_at, id);
                    first = Some(first.map_or(rank, |f| rank.min(f)));
                }
            }
            Ok(first.map(|(.., id)| id))
        })
        .await
    }

    /// Run one source and keep how it went, unless one of the APIs it needs
    /// rests, or the user signed out or in again (that sign-in wakes a new
    /// pass). An error that would stop the other sources too is not the
    /// source's: it comes back, and the source stays due. It stays due after a
    /// rate limit too.
    async fn run_source(
        &self,
        token: &str,
        key: SourceKey,
        needs: &[Api],
        run: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        if self.rt().token.as_deref() != Some(token) || self.may_ask(needs).is_err() {
            return Ok(());
        }
        let first = matches!(key, SourceKey::Repo(_))
            && read(&self.db, move |c| Ok(state(c, key)?)).await?.last_synced_at.is_none();
        let asked = {
            let mut rt = self.rt();
            rt.running.push(key);
            first || rt.asked.contains(&key)
        };
        if asked {
            self.emit(Scope::SYNC);
        }
        let result = run.await;
        self.rt().running.retain(|k| *k != key);
        let synced = match result {
            Ok(()) => true,
            Err(e) if e.stops_the_pass() || matches!(e, Error::RateLimited { .. }) => {
                if asked {
                    self.emit(Scope::SYNC);
                }
                return if e.stops_the_pass() { Err(e) } else { Ok(()) };
            }
            Err(e) => {
                let error = SyncError::from(&e);
                write(&self.db, move |c| Ok(save_failure(c, key, now(), &error)?)).await?;
                false
            }
        };
        {
            let mut rt = self.rt();
            rt.asked.retain(|k| *k != key);
            if asked && synced {
                rt.synced(key);
            }
        }
        self.emit(Scope::SYNC);
        Ok(())
    }
}

/// Until something wakes the loop, at most [`TICK`].
async fn next_tick(wake: &Notify) {
    tokio::select! {
        () = wake.notified() => {}
        () = tokio::time::sleep(TICK) => {}
    }
}
