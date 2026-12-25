//! Background sync and action worker. The app creates one `Engine`, sets
//! the `data-changed` emitter, and spawns `run_sync` and `run_actions` on
//! a tokio runtime. The UI calls the other methods.
//!
//! - `auth`: whose token this is, sign-in and sign-out.
//! - `actions`: the user's changes and the worker that sends them.
//! - `schedule`: what syncs, when and in which order.
//! - `status`: what the interface shows about all of that.
//! - `tasks`: what the user waits for, one by one.

mod actions;
mod auth;
mod schedule;
mod status;
mod tasks;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use fl_db::Db;
use fl_db::sync_state::SourceKey;
use fl_types::{Scope, SyncError};
use tokio::sync::Notify;

use crate::auth::{CLIENT_ID, Device, Memory, System, Tokens};
use crate::github::{Api, Github};
use crate::{Error, Result};

pub use auth::{Identity, Polled, SIGNED_OUT};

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
            client_id: CLIENT_ID.filter(|c| !c.is_empty()).map(Into::into),
            tokens: Arc::new(System::default()),
        }
    }

    /// Local mock server for tests; tokens kept in memory.
    pub fn test(base: &str) -> Self {
        let tokens = Arc::new(Memory::default());
        Self { api: base.into(), web: base.into(), client_id: Some("test-client".into()), tokens }
    }
}

/// Why no token may be used until the user signs in.
enum Blocked {
    /// GitHub answered 401.
    Rejected,
    /// The token is valid, but not for the user of this database.
    WrongUser(String),
}

#[derive(Default)]
struct Runtime {
    /// Why the last pass stopped, if that was neither the connection, nor the
    /// token.
    error: Option<String>,
    /// The same for the inbox, which has its own passes.
    inbox_error: Option<String>,
    /// The sources that are syncing now.
    running: Vec<SourceKey>,
    /// The sources the user waits for: after "Sync now", or for the first time.
    asked: Vec<SourceKey>,
    /// The last tasks that ended, the newest last.
    over: Vec<tasks::Over>,
    /// The repo on screen; see [`Engine::show_repo`].
    on_screen: Option<i64>,
    /// Shown muted in the account block until the next Explore pass.
    note: Option<String>,
    /// Notes already shown this launch: each shows once.
    noted: std::collections::HashSet<String>,
    /// The problem and the note as last reported; see [`Engine::tell`].
    told: (Option<SyncError>, Option<String>),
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
    wake_inbox: Notify,
    wake_actions: Notify,
    rt: Mutex<Runtime>,
    /// Held while the token is checked or replaced.
    identity: tokio::sync::Mutex<()>,
    /// When [`Engine::refresh`] last fetched each item. Held while it runs:
    /// one refresh at a time.
    refreshed: tokio::sync::Mutex<HashMap<i64, Instant>>,
    emit: OnceLock<Emitter>,
}

impl Engine {
    pub fn new(db: Arc<Db>, cfg: Config) -> Arc<Self> {
        Arc::new(Self {
            gh: Github::new(&cfg.api, &cfg.web),
            db,
            cfg,
            wake_sync: Notify::new(),
            wake_inbox: Notify::new(),
            wake_actions: Notify::new(),
            rt: Mutex::new(Runtime::default()),
            identity: tokio::sync::Mutex::new(()),
            refreshed: Default::default(),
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

    /// Until when a request to one of `apis` has to wait.
    fn limit(&self, apis: &[Api]) -> Option<i64> {
        apis.iter().filter_map(|api| self.gh.rests_until(*api)).max()
    }

    /// `Err` while one of `apis` rests.
    fn may_ask(&self, apis: &[Api]) -> Result<()> {
        self.limit(apis).map_or(Ok(()), |until| Err(Error::RateLimited { until }))
    }

    /// The user's changes wait while any API rests.
    fn paused(&self) -> bool {
        self.limit(&Api::ALL).is_some()
    }

    /// Forget a rejected token. `used` is the token the request was sent with:
    /// a late 401 must not undo a newer sign-in.
    fn note_github_error(&self, used: Option<&str>, e: &Error) {
        let mut rt = self.rt();
        if matches!(e, Error::Unauthorized) && used.is_some() && rt.token.as_deref() == used {
            rt.token = None;
            rt.blocked = Some(Blocked::Rejected);
            drop(rt);
            // The app re-reads auth state and asks the user to sign in.
            self.emit(Scope::SYNC);
        }
    }
}
