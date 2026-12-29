//! One account's handles: its database, sync engine, git clones and unsent
//! drafts, and the `DataChanged` events views subscribe to.
//!
//! Each view keeps the `Entity<Store>` it was built with and uses it for every
//! read and write, so work that ends after a switch to another account still
//! goes to its own (see `accounts.rs`).
//!
//! Views read SQLite through [`Store::read`] (background thread) and call the
//! engine through [`Store::run`] (it needs the tokio runtime). Use [`on_change`]
//! to refresh when sync or an action changed a scope:
//!
//! ```ignore
//! store::on_change(cx, &store, Scope::ISSUES | Scope::PR, |this, cx| this.reload(cx))
//! ```

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use fl_db::Db;
use fl_db::queries::{layout, pr, repo};
use fl_git::GitStore;
use fl_sync::Engine;
use fl_types::{DataChanged, DiffSummary, IssueId, MergeMethod, RepoId, Scope};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};
use rusqlite::Connection;

use crate::drafts::Drafts;
use crate::undo::Undos;

/// Changes the engine reports within this time of the last event arrive as one
/// event.
const JOIN: Duration = Duration::from_millis(200);

pub struct Store {
    db: Arc<Db>,
    sync: Arc<Engine>,
    git: Arc<GitStore>,
    drafts: Entity<Drafts>,
    undos: Entity<Undos>,
    /// No sync engine and no network: git reads use local clones only.
    offline: bool,
    read_only: bool,
    /// The app's tokio runtime (`Accounts` owns it).
    runtime: tokio::runtime::Handle,
    /// The engine's sync loop and action worker. They never end on their
    /// own; [`Self::stop`] stops them.
    loops: Vec<tokio::task::JoinHandle<()>>,
}

impl EventEmitter<DataChanged> for Store {}

/// A message for the user about work that ended after its view moved on
/// (e.g. "Done all" sent after the Inbox tab closed). The error toast shows it
/// in its toast.
pub struct Notice(pub gpui_kit::SharedString);

impl EventEmitter<Notice> for Store {}

/// Call `f` after each change that touches one of `scopes`, until the
/// subscription drops.
pub fn on_change<V: 'static>(
    cx: &mut Context<V>,
    store: &Entity<Store>,
    scopes: Scope,
    mut f: impl FnMut(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.subscribe(store, move |this, _, ev: &DataChanged, cx| {
        if ev.scopes.intersects(scopes) {
            f(this, cx);
        }
    })
}

impl Store {
    /// Open the database in `data_dir` and (unless `offline`) start its sync
    /// engine and action worker on `runtime`. `read_only` (a bench run): views
    /// skip the writes that opening an item makes.
    pub(crate) fn open(
        data_dir: &std::path::Path,
        sync_config: fl_sync::Config,
        offline: bool,
        read_only: bool,
        runtime: tokio::runtime::Handle,
        cx: &mut App,
    ) -> anyhow::Result<Entity<Self>> {
        let db = Self::open_db(data_dir)?;
        Ok(Self::with_db(data_dir, db, sync_config, offline, read_only, runtime, cx))
    }

    /// The slow, blocking part of [`Self::open`] (file I/O, migrations): it
    /// may run on a background thread.
    pub(crate) fn open_db(data_dir: &std::path::Path) -> anyhow::Result<Arc<Db>> {
        std::fs::create_dir_all(data_dir)?;
        Ok(Arc::new(Db::open(&fl_db::db_path(data_dir))?))
    }

    /// The rest of [`Self::open`], on the app thread.
    pub(crate) fn with_db(
        data_dir: &std::path::Path,
        db: Arc<Db>,
        sync_config: fl_sync::Config,
        offline: bool,
        read_only: bool,
        runtime: tokio::runtime::Handle,
        cx: &mut App,
    ) -> Entity<Self> {
        let sync = Engine::new(db.clone(), sync_config);
        let git = Arc::new(GitStore::new(data_dir));
        let drafts = cx.new(|_| Drafts::default());
        let undos = cx.new(|_| Undos::default());
        let store = cx.new(|_| Self {
            db,
            sync: sync.clone(),
            git,
            drafts,
            undos,
            offline,
            read_only,
            runtime: runtime.clone(),
            loops: Vec::new(),
        });

        // Offline too: a queued action still changes local rows.
        let (tx, rx) = async_channel::unbounded::<Scope>();
        sync.set_emitter(move |scopes| {
            let _ = tx.try_send(scopes);
        });
        let weak = store.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(mut scopes) = rx.recv().await {
                while let Ok(more) = rx.try_recv() {
                    scopes = scopes | more;
                }
                if weak.update(cx, |_, cx| cx.emit(DataChanged { scopes })).is_err() {
                    break;
                }
                cx.background_executor().timer(JOIN).await;
            }
        })
        .detach();
        if !offline {
            let loops = vec![runtime.spawn(sync.clone().run_sync()), runtime.spawn(sync.run_actions())];
            store.update(cx, |store, _| store.loops = loops);
        }
        store
    }

    /// Stop the engine's sync loop and action worker and wait until they
    /// have ended (Remove account). A loop waiting on GitHub lets go of the
    /// engine's locks at once.
    pub fn stop(&mut self, cx: &App) -> Task<()> {
        let loops = std::mem::take(&mut self.loops);
        for task in &loops {
            task.abort();
        }
        cx.background_spawn(async move {
            for task in loops {
                // Ends once the aborted task has been dropped.
                let _ = task.await;
            }
        })
    }

    /// The folder of this account's clones.
    pub fn git_root(&self) -> &std::path::Path {
        self.git.root()
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    pub fn sync(&self) -> &Arc<Engine> {
        &self.sync
    }

    /// Inline review comments not sent yet, of this account's pull requests.
    pub fn drafts(&self) -> &Entity<Drafts> {
        &self.drafts
    }

    /// Changes in their undo time.
    pub fn undos(&self) -> &Entity<Undos> {
        &self.undos
    }

    pub fn offline(&self) -> bool {
        self.offline
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// Save settings on a background thread (`None` deletes the key). A failed
    /// write is logged.
    pub fn save_settings(&self, rows: Vec<(&'static str, Option<String>)>, cx: &App) {
        let db = self.db.clone();
        cx.background_spawn(async move {
            if let Err(e) = db.write(|c| layout::set_settings(c, &rows)) {
                eprintln!("forkline: cannot save settings: {e:#}");
            }
        })
        .detach();
    }

    /// Remember `method` for the next merge in each of `repos`, in the
    /// background. A failed write shows in the error toast.
    pub fn save_merge_method(store: &Entity<Self>, repos: Vec<RepoId>, method: MergeMethod, cx: &mut App) {
        let db = store.read(cx).db.clone();
        let write = cx.background_spawn(async move { db.write(|c| repos.iter().try_for_each(|&id| repo::set_merge_method(c, id, method))) });
        let store = store.downgrade();
        cx.spawn(async move |cx| {
            if let Err(e) = write.await
                && let Some(store) = store.upgrade()
            {
                cx.update(|cx| Self::notice(&store, format!("Cannot save the merge method: {e}"), cx));
            }
        })
        .detach();
    }

    /// Tell the views that local rows of `scopes` changed (a write the sync
    /// engine did not make, e.g. `last_viewed_at`).
    pub fn emit_changed(store: &Entity<Self>, scopes: Scope, cx: &mut App) {
        store.update(cx, |_, cx| cx.emit(DataChanged { scopes }));
    }

    /// Show `text` in the error toast.
    pub fn notice(store: &Entity<Self>, text: impl Into<gpui_kit::SharedString>, cx: &mut App) {
        let notice = Notice(text.into());
        store.update(cx, |_, cx| cx.emit(notice));
    }

    /// Changed files and the whole unified patch of a PR (input of
    /// gpui-component's `DiffFile::parse`), from the local clone. Online,
    /// missing commits are fetched first; offline, a PR without a local clone
    /// is an error.
    pub fn diff_patch(&self, cx: &App, pr_id: IssueId) -> Task<Result<(DiffSummary, String), String>> {
        let git = self.git.clone();
        let resolve = self.resolve_clone(pr_id);
        cx.background_spawn(async move {
            let (clone, target) = resolve()?;
            git.diff_patch(&clone, &target.base_oid, &target.head_oid).map_err(|e| e.to_string())
        })
    }

    /// A blocking closure that finds the diff target of a PR and its clone
    /// path. Online, missing commits are fetched; offline, the clone path is
    /// only computed.
    fn resolve_clone(&self, pr_id: IssueId) -> impl FnOnce() -> Result<(std::path::PathBuf, pr::DiffTarget), String> + Send + 'static {
        let (db, git, sync, offline) = (self.db.clone(), self.git.clone(), self.sync.clone(), self.offline);
        let runtime = self.runtime.clone();
        move || {
            let target = db
                .read(|c| pr::diff_target(c, pr_id))
                .map_err(|e| e.to_string())?
                .ok_or("This pull request has no diff data yet.")?;
            let clone = if offline {
                git.root().join(&target.owner).join(format!("{}.git", target.name))
            } else {
                let oids = [target.base_oid.as_str(), target.head_oid.as_str()];
                let fetch = |token: Option<String>| git.ensure_commits(&target.owner, &target.name, token.as_deref(), &oids);
                let token = sync.token();
                let known = token.is_some();
                // Local commits need no token, so wait for its check only
                // when the clone does.
                let clone = match fetch(token) {
                    Err(_) if !known => fetch(runtime.block_on(sync.verified_token()).map_err(|e| e.to_string())?),
                    done => done,
                };
                clone.map_err(|e| e.to_string())?
            };
            Ok((clone, target))
        }
    }

    /// Run `f` on a reader connection, on a background thread.
    pub fn read<T: Send + 'static>(
        &self,
        cx: &App,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Task<rusqlite::Result<T>> {
        let db = self.db.clone();
        cx.background_spawn(async move { db.read(f) })
    }

    /// Run a future that needs tokio (engine calls, reqwest) on the sync runtime.
    pub fn run<T: Send + 'static>(
        &self,
        cx: &App,
        fut: impl Future<Output = T> + Send + 'static,
    ) -> Task<Result<T, tokio::task::JoinError>> {
        let handle = self.runtime.spawn(fut);
        cx.background_spawn(handle)
    }

    /// [`run`](Self::run) for an engine call that can fail, with its error as
    /// text.
    pub fn try_run<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
        &self,
        cx: &App,
        fut: impl Future<Output = Result<T, E>> + Send + 'static,
    ) -> Task<Result<T, String>> {
        let task = self.run(cx, fut);
        cx.background_spawn(async move {
            match task.await {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            }
        })
    }

    /// Run a short engine call to its end on this thread: a local write that
    /// must be in the database before the next step (or before the app exits).
    pub fn run_now<T>(&self, fut: impl Future<Output = T>) -> T {
        self.runtime.block_on(fut)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;

    use super::*;
    use crate::test_support::open;

    #[gpui_kit::test]
    fn changes_that_come_together_arrive_as_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, ws) = open(cx, dir.path());
        let store = cx.read(|cx| ws.read(cx).store().clone());
        cx.run_until_parked();
        let seen = Rc::new(RefCell::new(0));
        let count = seen.clone();
        let _changes = cx.update(|cx| cx.subscribe(&store, move |_, _: &DataChanged, _| *count.borrow_mut() += 1));
        // Each call reports a change.
        let report = |cx: &mut TestAppContext, times: usize| {
            cx.read(|cx| {
                let store = store.read(cx);
                (0..times).for_each(|_| store.run_now(store.sync().discard_all()).unwrap());
            });
            cx.run_until_parked();
        };
        // The first one comes at once: it may be the user's own.
        report(cx, 1);
        assert_eq!(*seen.borrow(), 1);
        report(cx, 3);
        assert_eq!(*seen.borrow(), 1);
        cx.executor().advance_clock(JOIN);
        cx.run_until_parked();
        assert_eq!(*seen.borrow(), 2);
        cx.executor().advance_clock(JOIN);
        report(cx, 1);
        assert_eq!(*seen.borrow(), 3);
    }
}
