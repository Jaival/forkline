//! The user's changes: queue them, and the worker that sends them.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use fl_types::{Action, ActionId, FailedAction, Scope};
use serde_json::{Value, json};

use super::Engine;
use crate::queue::{self, Request};
use crate::{Error, Result, now, read, write};

const ACTION_TICK: Duration = Duration::from_secs(5);

impl Engine {
    pub async fn failed_actions(&self) -> Result<Vec<FailedAction>> {
        read(&self.db, |c| Ok(queue::failed(c)?)).await
    }

    /// Validate, apply optimistically, queue, and wake the worker. No network.
    pub async fn enqueue(&self, action: Action) -> Result<ActionId> {
        let done = write(&self.db, move |c| queue::enqueue(c, &action, now())).await?;
        self.emit(done.scopes);
        self.wake_actions.notify_one();
        Ok(done.id)
    }

    pub async fn retry(&self, id: ActionId) -> Result<()> {
        let scopes = write(&self.db, move |c| queue::retry(c, id, now())).await?;
        self.emit(scopes);
        self.wake_actions.notify_one();
        Ok(())
    }

    pub async fn discard(&self, id: ActionId) -> Result<()> {
        write(&self.db, move |c| queue::discard(c, id)).await?;
        self.emit(Scope::SYNC);
        Ok(())
    }

    /// Take back the actions `ids`, made in one go, unless one of them was sent
    /// or is being sent. `None`: nothing changed.
    pub async fn cancel(&self, ids: Vec<ActionId>) -> Result<Option<queue::Cancelled>> {
        let done = write(&self.db, move |c| queue::cancel(c, &ids)).await?;
        if let Some(done) = &done {
            self.emit(done.scopes);
        }
        Ok(done)
    }

    /// Queue many actions in one write (one `emit`). An action that fails
    /// validation is counted in the result; the others still go in.
    pub async fn enqueue_all(&self, actions: Vec<Action>) -> Result<queue::Batch> {
        let done = write(&self.db, move |c| queue::enqueue_all(c, &actions, now())).await?;
        if !done.ids.is_empty() {
            self.emit(done.scopes);
            self.wake_actions.notify_one();
        }
        Ok(done)
    }

    /// How far the actions `ids` (one `enqueue_all`) have got.
    pub async fn progress(&self, ids: Vec<ActionId>) -> Result<queue::Progress> {
        read(&self.db, move |c| Ok(queue::progress(c, &ids)?)).await
    }

    /// Retry every failed action. Those that cannot be queued again stay
    /// failed; the error says how many.
    pub async fn retry_all(&self) -> Result<()> {
        let done = write(&self.db, |c| queue::retry_all(c, now())).await?;
        if !done.ids.is_empty() {
            self.emit(done.scopes);
            self.wake_actions.notify_one();
        }
        match done.first_error {
            Some(e) => {
                let total = done.failed + done.ids.len();
                Err(Error::Invalid(format!("{} of {total} could not be retried: {e}", done.failed)))
            }
            None => Ok(()),
        }
    }

    /// Drop every failed action.
    pub async fn discard_all(&self) -> Result<()> {
        write(&self.db, |c| Ok(queue::discard_all(c)?)).await?;
        self.emit(Scope::SYNC);
        Ok(())
    }

    pub async fn run_actions(self: Arc<Self>) {
        // Nothing is in flight after a restart.
        let _ = write(&self.db, |c| Ok(queue::reset_in_flight(c)?)).await;
        loop {
            if let Err(e) = self.process_actions().await {
                self.rt().error = Some(e.to_string());
                self.emit(Scope::SYNC);
            }
            tokio::select! {
                () = self.wake_actions.notified() => {}
                () = tokio::time::sleep(ACTION_TICK) => {}
            }
        }
    }

    /// Send every due action, oldest first. Stops early when offline,
    /// rate limited or signed out. Returns how many were handled.
    pub async fn process_actions(&self) -> Result<usize> {
        let mut handled = 0;
        while !self.paused() && read(&self.db, |c| Ok(queue::is_due(c, now())?)).await? {
            // Asked for each action: the user may sign out during a pass.
            let token = match self.verified_token().await {
                Ok(Some(token)) => token,
                Ok(None) => break,
                Err(e) => {
                    // Nothing was claimed. Sync shows a network error.
                    self.note_github_error(None, &e);
                    break;
                }
            };
            let Some((id, action)) = write(&self.db, |c| queue::claim(c, now())).await? else { break };
            let action = match action {
                Ok(action) => action,
                // Another version of the app queued it. The others go on.
                Err(e) => {
                    write(&self.db, move |c| queue::fail(c, id, &e, now())).await?;
                    self.emit(Scope::ISSUES | Scope::PR | Scope::INBOX | Scope::SYNC);
                    handled += 1;
                    continue;
                }
            };
            let sent = self.send(&token, id, &action).await;
            handled += 1;
            let stop = match sent {
                Ok(resp) => {
                    // Before `complete`: until then sync keeps the local value.
                    if queue::scopes(&action).intersects(Scope::ISSUES) {
                        self.taken.fetch_add(1, Ordering::Relaxed);
                    }
                    let a = action.clone();
                    write(&self.db, move |c| queue::complete(c, id, &a, &resp)).await?;
                    false
                }
                Err(e) => {
                    let stop = matches!(e, Error::Network(_) | Error::Unauthorized | Error::RateLimited { .. });
                    self.note_github_error(Some(&token), &e);
                    write(&self.db, move |c| queue::fail(c, id, &e, now())).await?;
                    stop
                }
            };
            self.emit(queue::scopes(&action));
            if stop {
                break;
            }
        }
        Ok(handled)
    }

    /// Send `action`, unless an earlier try already brought it to GitHub.
    async fn send(&self, token: &str, id: ActionId, action: &Action) -> Result<Value> {
        let a = action.clone();
        let (req, lookup) = write(&self.db, move |c| Ok((queue::plan(c, &a)?, queue::lookup(c, id, &a)?))).await?;
        // For the tray. Read before the request: once GitHub has the change,
        // nothing may come between that and its end in the queue.
        let task = self.sending().await;
        self.emit(Scope::SYNC);
        let found = match lookup {
            Some(l) => queue::find(action, l.after, &self.gh.graphql(token, l.query, json!({ "id": l.node })).await?),
            None => None,
        };
        let answer = match (found, req) {
            (Some(found), _) => found,
            (None, Request::Rest { method, path, body }) => self.gh.rest(token, method, &path, body.as_ref(), &[]).await?.body,
            (None, Request::Graphql { query, vars }) => self.gh.graphql(token, query, vars).await?,
        };
        if let Some(task) = task {
            self.rt().sent(task);
        }
        Ok(answer)
    }
}
