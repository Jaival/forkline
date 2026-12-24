//! Background sync and action worker. The app creates one `Engine`, sets
//! the `data-changed` emitter, and spawns `run_sync` and `run_actions` on
//! a tokio runtime. The UI calls the other methods.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use fl_db::Db;
use fl_types::{Action, ActionId, AuthPoll, AuthState, DeviceCode, FailedAction, Scope, SyncStatus};
use serde_json::Value;
use tokio::sync::Notify;

use crate::auth::{self, Device, Source, Tokens};
use crate::github::{Github, LOW_REMAINING};
use crate::queue::{self, Request};
use crate::sync::Viewer;
use crate::{Error, Result, now, read, sync, write};

/// Loop tick: picks up newly pinned repos and due work.
const TICK: Duration = Duration::from_secs(10);
const ACTION_TICK: Duration = Duration::from_secs(5);
const REPOS_EVERY: i64 = 30 * 60;
const DEEP_EVERY: i64 = 5 * 60;
const NOTIFICATIONS_MIN: i64 = 60;
/// Settings key: the user signed out, so no stored or `gh` token may be used
/// until the next sign-in.
pub const SIGNED_OUT: &str = "signed_out";

#[derive(Clone)]
pub struct Config {
    pub api: String,
    pub web: String,
    pub client_id: Option<String>,
    pub tokens: Arc<dyn Tokens>,
}

impl Config {
    pub fn github() -> Self {
        Self {
            api: "https://api.github.com".into(),
            web: "https://github.com".into(),
            client_id: auth::CLIENT_ID.filter(|c| !c.is_empty()).map(Into::into),
            tokens: Arc::new(auth::System::default()),
        }
    }

    /// Local mock server for tests; tokens kept in memory.
    pub fn test(base: &str) -> Self {
        let tokens = Arc::new(auth::Memory::default());
        Self { api: base.into(), web: base.into(), client_id: Some("test-client".into()), tokens }
    }
}

/// A token and the GitHub user it belongs to, not stored yet. Give it to
/// [`Engine::sign_in`] of the account whose user it is.
pub struct Identity {
    pub viewer: Viewer,
    /// The raw `/user` response.
    me: Value,
    token: String,
}

impl Identity {
    /// Make `db` (a new account's, before its engine starts) belong to this
    /// user, so no other token can claim it first.
    pub fn claim(&self, db: &Db) -> Result<()> {
        db.write(|c| {
            let tx = c.transaction()?;
            sync::save_viewer(&tx, &self.viewer, &self.me)?;
            tx.commit()
        })?;
        Ok(())
    }

    /// Tests: an identity GitHub was not asked about.
    pub fn unchecked(id: i64, login: &str, token: &str) -> Self {
        let viewer = Viewer { id, login: login.to_owned() };
        Self { me: serde_json::json!({ "id": id, "login": login }), viewer, token: token.to_owned() }
    }
}

impl std::fmt::Debug for Identity {
    // Never print the token.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity").field("viewer", &self.viewer).finish_non_exhaustive()
    }
}

/// One poll of the device flow.
#[derive(Debug)]
pub enum Polled {
    Waiting(AuthPoll),
    /// The user approved.
    Done(Identity),
}

/// Why no token may be used until the user signs in.
enum Blocked {
    /// GitHub answered 401.
    Rejected,
    /// The token is valid, but not for the user of this database.
    WrongUser(String),
}

fn wrong_user(token: &Viewer, owner: &Viewer) -> String {
    format!(
        "This GitHub token belongs to {}, but the data here belongs to {}. Sign in as {}.",
        token.login, owner.login, owner.login
    )
}

#[derive(Default)]
struct Runtime {
    paused_until: Option<i64>,
    error: Option<String>,
    /// Shown muted in the account block until the next Explore pass.
    note: Option<String>,
    /// Notes already shown this launch: each shows once.
    noted: std::collections::HashSet<String>,
    /// The token GitHub said belongs to the database's user.
    token: Option<String>,
    blocked: Option<Blocked>,
    device: Option<Device>,
}

type Emitter = Box<dyn Fn(Scope) + Send + Sync>;

pub struct Engine {
    db: Arc<Db>,
    gh: Github,
    cfg: Config,
    wake_sync: Notify,
    wake_actions: Notify,
    rt: Mutex<Runtime>,
    /// Held while the token is checked or replaced.
    identity: tokio::sync::Mutex<()>,
    emit: OnceLock<Emitter>,
}

impl Engine {
    pub fn new(db: Arc<Db>, cfg: Config) -> Arc<Self> {
        Arc::new(Self {
            gh: Github::new(&cfg.api, &cfg.web),
            db,
            cfg,
            wake_sync: Notify::new(),
            wake_actions: Notify::new(),
            rt: Mutex::new(Runtime::default()),
            identity: tokio::sync::Mutex::new(()),
            emit: OnceLock::new(),
        })
    }

    /// Set once at startup; receives `data-changed` scopes.
    pub fn set_emitter(&self, f: impl Fn(Scope) + Send + Sync + 'static) {
        let _ = self.emit.set(Box::new(f));
    }

    fn emit(&self, scopes: Scope) {
        if let Some(f) = self.emit.get() {
            f(scopes);
        }
    }

    fn rt(&self) -> MutexGuard<'_, Runtime> {
        self.rt.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The token, if [`Self::verified_token`] has found it already. Never log
    /// the result.
    pub fn token(&self) -> Option<String> {
        self.rt().token.clone()
    }

    /// The token of the user this database belongs to. The first call of a
    /// launch asks GitHub who the token belongs to; every request for this
    /// database must use the result, so that cached data and queued actions
    /// never go out as someone else. A database with no user yet gets the
    /// token's. `None`: the user must sign in. Never log the result.
    pub async fn verified_token(&self) -> Result<Option<String>> {
        let _identity = self.identity.lock().await;
        {
            let rt = self.rt();
            if rt.token.is_some() || rt.blocked.is_some() {
                return Ok(rt.token.clone());
            }
        }
        let (owner, sources) = self.sources().await?;
        let mut blocked = None;
        for source in sources {
            let place = source.clone();
            let Some(token) = self.tokens(move |t| auth::lookup(t, &place)).await? else { continue };
            let (viewer, me) = match sync::whoami(&self.gh, &token).await {
                Ok(found) => found,
                Err(Error::Unauthorized) => {
                    blocked = blocked.or(Some(Blocked::Rejected));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(owner) = owner.as_ref().filter(|o| o.id != viewer.id) {
                blocked = Some(Blocked::WrongUser(wrong_user(&viewer, owner)));
                continue;
            }
            if source == Source::Stored(auth::SHARED_ENTRY.into()) {
                // Its user is known now: move it to that user's own entry.
                let (entry, token) = (auth::user_entry(viewer.id), token.clone());
                self.tokens(move |t| {
                    t.store(&entry, &token)?;
                    t.delete(auth::SHARED_ENTRY)
                })
                .await??;
            }
            self.accept(viewer, me, token.clone()).await?;
            return Ok(Some(token));
        }
        let changed = blocked.is_some();
        self.rt().blocked = blocked;
        if changed {
            // The app re-reads auth state and asks the user to sign in.
            self.emit(Scope::SYNC);
        }
        Ok(None)
    }

    /// Tests: sign in without the device flow or an identity check.
    pub fn set_test_token(&self, token: Option<&str>) {
        let mut rt = self.rt();
        rt.token = token.map(str::to_owned);
        rt.blocked = None;
    }

    /// Run `f` on the token store, off the async runtime.
    async fn tokens<T: Send + 'static>(&self, f: impl FnOnce(&dyn Tokens) -> T + Send + 'static) -> Result<T> {
        let tokens = self.cfg.tokens.clone();
        tokio::task::spawn_blocking(move || f(&*tokens))
            .await
            .map_err(|e| Error::Invalid(format!("token lookup failed: {e}")))
    }

    /// Run sync soon (e.g. after pinning a repo).
    pub fn wake(&self) {
        self.wake_sync.notify_one();
    }

    fn paused(&self) -> bool {
        self.rt().paused_until.is_some_and(|t| t > now())
    }

    // ---- status --------------------------------------------------------------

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

    pub async fn failed_actions(&self) -> Result<Vec<FailedAction>> {
        read(&self.db, |c| Ok(queue::failed(c)?)).await
    }

    // ---- actions -------------------------------------------------------------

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
            let a = action.clone();
            let sent = match read(&self.db, move |c| queue::plan(c, &a)).await {
                Ok(req) => self.send(&token, req).await,
                Err(e) => Err(e),
            };
            handled += 1;
            let stop = match sent {
                Ok(resp) => {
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

    async fn send(&self, token: &str, req: Request) -> Result<Value> {
        match req {
            Request::Rest { method, path, body } => Ok(self.gh.rest(token, method, &path, body.as_ref(), &[]).await?.body),
            Request::Graphql { query, vars } => self.gh.graphql(token, query, vars).await,
        }
    }

    /// Pause on rate limits; forget a rejected token. `used` is the token the
    /// request was sent with: a late 401 must not undo a newer sign-in.
    fn note_github_error(&self, used: Option<&str>, e: &Error) {
        let mut rt = self.rt();
        match e {
            Error::RateLimited { until } => rt.paused_until = Some(*until),
            Error::Unauthorized if used.is_some() && rt.token.as_deref() == used => {
                rt.token = None;
                rt.blocked = Some(Blocked::Rejected);
                drop(rt);
                // The app re-reads auth state and asks the user to sign in.
                self.emit(Scope::SYNC);
            }
            _ => {}
        }
    }

    // ---- sync ------------------------------------------------------------------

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
            let repos = sync::state(c, "repos")?.last_synced_at.unwrap_or(0);
            let searches = sync::state(c, "search")?.last_synced_at.unwrap_or(0);
            let n = sync::state(c, "notifications")?;
            let notes = n.last_synced_at.unwrap_or(0) + n.poll_interval.unwrap_or(0).max(NOTIFICATIONS_MIN);
            let due: Vec<(i64, String)> = c
                .prepare(
                    "SELECT r.id, r.owner || '/' || r.name FROM repos r
                     LEFT JOIN sync_state s ON s.key = 'repo:' || r.id
                     WHERE r.pinned = 1 AND r.sync_enabled = 1 AND COALESCE(s.last_synced_at, 0) + ?1 <= ?2",
                )?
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
            match sync::deep(&self.gh, token, &self.db, repo_id, now, &emit).await {
                Ok(()) => {}
                Err(e @ (Error::RateLimited { .. } | Error::Unauthorized | Error::Network(_) | Error::Db(_))) => return Err(e),
                Err(e) => {
                    // One broken repo (deleted, no access) must not block the rest.
                    repo_error = Some(format!("{full_name}: {e}"));
                    let key = format!("repo:{repo_id}");
                    write(&self.db, move |c| {
                        Ok(sync::save_state(c, &key, &sync::State { last_synced_at: Some(now), ..Default::default() })?)
                    })
                    .await?;
                }
            }
        }
        if replaced() {
            return Ok(());
        }
        if searches + DEEP_EVERY <= now {
            self.check_budget()?;
            match sync::searches(&self.gh, token, &self.db, now, &emit).await {
                Ok(()) => {}
                Err(e @ (Error::RateLimited { .. } | Error::Unauthorized | Error::Network(_) | Error::Db(_))) => return Err(e),
                Err(e) => {
                    repo_error = repo_error.or(Some(format!("Search: {e}")));
                    write(&self.db, move |c| {
                        Ok(sync::save_state(c, "search", &sync::State { last_synced_at: Some(now), ..Default::default() })?)
                    })
                    .await?;
                }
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
                Err(e @ (Error::RateLimited { .. } | Error::Unauthorized | Error::Network(_) | Error::Db(_))) => return Err(e),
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

    // ---- auth ------------------------------------------------------------------

    pub async fn auth_state(&self) -> Result<AuthState> {
        let (owner, sources) = self.sources().await?;
        let known = {
            let rt = self.rt();
            if rt.blocked.is_some() { Some(false) } else { rt.token.is_some().then_some(true) }
        };
        // Before the first check (or offline), a token that exists counts.
        let signed_in = match known {
            Some(known) => known,
            None => self.tokens(move |t| sources.iter().any(|s| auth::lookup(t, s).is_some())).await?,
        };
        Ok(AuthState {
            signed_in,
            login: owner.map(|o| o.login).filter(|_| signed_in),
            client_id_configured: self.cfg.client_id.is_some(),
            env_override: self.cfg.tokens.env().is_some(),
        })
    }

    pub async fn auth_start(&self) -> Result<DeviceCode> {
        let Some(client_id) = &self.cfg.client_id else {
            return Err(Error::Invalid(
                "This build has no GitHub OAuth client ID. Set FORKLINE_GITHUB_TOKEN to a personal access token instead."
                    .into(),
            ));
        };
        let (code, device) = auth::start(&self.gh, client_id).await?;
        self.rt().device = Some(device);
        Ok(code)
    }

    /// One poll of the device flow. Once the user approved, GitHub says whose
    /// token it is; nothing is stored until [`Self::sign_in`].
    pub async fn auth_poll(&self) -> Result<Polled> {
        let (Some(client_id), Some(mut device)) = (&self.cfg.client_id, self.rt().device.clone()) else {
            return Err(Error::Invalid("sign-in was not started".into()));
        };
        let token = match auth::poll(&self.gh, client_id, &mut device).await? {
            Ok(token) => token,
            Err(poll) => {
                let mut rt = self.rt();
                rt.device = matches!(poll, AuthPoll::Pending { .. }).then_some(device);
                return Ok(Polled::Waiting(poll));
            }
        };
        self.rt().device = None;
        Ok(Polled::Done(self.identify(token).await?))
    }

    /// Ask GitHub whose personal access token (pasted by the user) this is.
    /// Nothing is stored until [`Self::sign_in`]; a rejected token is
    /// `Error::Unauthorized`.
    pub async fn check_token(&self, token: &str) -> Result<Identity> {
        let token = token.trim();
        if token.is_empty() {
            return Err(Error::Invalid("Paste a token first.".into()));
        }
        self.identify(token.to_owned()).await
    }

    async fn identify(&self, token: String) -> Result<Identity> {
        let (viewer, me) = sync::whoami(&self.gh, &token).await?;
        Ok(Identity { viewer, me, token })
    }

    /// Store the token of `identity` and wake sync. Another user's than the
    /// database's is refused: each account has its own database.
    pub async fn sign_in(&self, identity: Identity) -> Result<()> {
        let Identity { viewer, me, token } = identity;
        let _identity = self.identity.lock().await;
        let owner = read(&self.db, |c| Ok(sync::viewer(c)?)).await?;
        if let Some(owner) = owner.filter(|o| o.id != viewer.id) {
            return Err(Error::Invalid(wrong_user(&viewer, &owner)));
        }
        let (entry, saved) = (auth::user_entry(viewer.id), token.clone());
        self.tokens(move |t| t.store(&entry, &saved)).await??;
        write(&self.db, |c| Ok(fl_db::queries::layout::delete_setting(c, SIGNED_OUT)?)).await?;
        self.accept(viewer, me, token).await?;
        self.wake();
        self.wake_actions.notify_one();
        Ok(())
    }

    /// The database's user (`None` until a token claims it).
    pub async fn owner(&self) -> Result<Option<Viewer>> {
        read(&self.db, |c| Ok(sync::viewer(c)?)).await
    }

    /// Use `token` from now on: GitHub said it belongs to `viewer`, who is (or
    /// now becomes) the database's user. The caller holds `identity`.
    async fn accept(&self, viewer: Viewer, me: Value, token: String) -> Result<()> {
        write(&self.db, move |c| {
            let tx = c.transaction()?;
            sync::save_viewer(&tx, &viewer, &me)?;
            Ok(tx.commit()?)
        })
        .await?;
        {
            let mut rt = self.rt();
            rt.token = Some(token);
            rt.blocked = None;
            rt.device = None;
            rt.error = None;
        }
        self.emit(Scope::SYNC);
        Ok(())
    }

    /// The database's user, and where its token may be.
    async fn sources(&self) -> Result<(Option<Viewer>, Vec<Source>)> {
        let (owner, signed_out) = read(&self.db, |c| {
            Ok((sync::viewer(c)?, fl_db::queries::layout::setting(c, SIGNED_OUT)?.is_some()))
        })
        .await?;
        let sources = auth::sources(&*self.cfg.tokens, owner.as_ref(), signed_out);
        Ok((owner, sources))
    }

    /// Delete the stored token and use no other one until the next sign-in.
    /// Cached data and unsent actions stay, for the same user.
    pub async fn sign_out(&self) -> Result<()> {
        let _identity = self.identity.lock().await;
        let (owner, sources) = self.sources().await?;
        // A check moves the shared entry if it is this user's, so one still
        // there after a check, passed or failed, is not (or GitHub rejected it).
        // Once signed out, it is no source: a second sign-out leaves it too.
        let unchecked = {
            let rt = self.rt();
            let shared = Source::Stored(auth::SHARED_ENTRY.into());
            rt.token.is_none() && rt.blocked.is_none() && sources.contains(&shared)
        };
        write(&self.db, |c| Ok(fl_db::queries::layout::set_setting(c, SIGNED_OUT, "true")?)).await?;
        {
            let mut rt = self.rt();
            rt.token = None;
            rt.blocked = None;
            rt.device = None;
        }
        self.emit(Scope::SYNC);
        self.tokens(move |t| {
            if let Some(owner) = owner {
                t.delete(&auth::user_entry(owner.id))?;
            }
            if unchecked { t.delete(auth::SHARED_ENTRY) } else { Ok(()) }
        })
        .await?
    }
}
