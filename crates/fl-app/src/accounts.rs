//! The accounts: which exist (`accounts.json`), one [`Store`] for each open
//! one, and the tokio runtime their sync engines share.
//!
//! [`Accounts::active`] is the store a new workspace is built for. Views never
//! look it up later: they keep the store they were built with, because the
//! last drawn frame keeps an old workspace (and its click handlers) alive
//! after a switch. See `docs/design/multi-account-plan.md`, D2 and D7.
//!
//! The first account lives in the data directory itself; every later one in
//! `accounts/<user id>/`. Without `accounts.json` the data directory's own
//! database is the only account.

use std::path::{Path, PathBuf};

use fl_db::queries::layout;
use fl_sync::Identity;
use gpui_kit::{App, AppContext as _, Entity, Global, SharedString, Task};
use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::sync_watch::FRESH;

const FILE: &str = "accounts.json";
/// `dir` of the account in the data directory itself.
const ROOT: &str = ".";

/// Settings that belong to the look of the app, not to an account: a switch
/// copies them to the account it opens (D5).
const SHARED_SETTINGS: [&str; 11] = [
    "theme",
    "colors_dark",
    "colors_light",
    "accent",
    "ui_font",
    "mono_font",
    "mask_secrets",
    "font_size",
    crate::icons::LIST_ICONS_KEY,
    crate::workspace::SIDEBAR_KEY,
    crate::views::settings::OPEN_HOME_KEY,
];

/// `accounts.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct File {
    version: u32,
    /// GitHub user id of the account on screen.
    active: i64,
    accounts: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// GitHub's user id: a login can be renamed.
    id: i64,
    login: String,
    /// Relative to the data directory, `/`-separated.
    dir: String,
    signed_out: bool,
}

impl File {
    /// `accounts.json` in `data_dir`. Missing: `None`.
    fn load(data_dir: &Path) -> anyhow::Result<Option<Self>> {
        let text = match std::fs::read_to_string(data_dir.join(FILE)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let file: Self = serde_json::from_str(&text)?;
        anyhow::ensure!(file.version == 1, "{FILE}: unknown version {}", file.version);
        anyhow::ensure!(
            file.accounts.iter().all(|a| a.dir == ROOT || a.dir == format!("accounts/{}", a.id)),
            "{FILE}: an account folder is not accounts/<id>"
        );
        Ok(Some(file))
    }

    /// Write to a temporary file, then rename it over the old one.
    fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        let tmp = data_dir.join(format!("{FILE}.tmp"));
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, data_dir.join(FILE))?;
        Ok(())
    }

    fn entry(&self, id: i64) -> Option<&Entry> {
        self.accounts.iter().find(|a| a.id == id)
    }
}

/// One account for the account menu and command palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountItem {
    pub id: i64,
    pub login: String,
    pub active: bool,
    pub signed_out: bool,
    /// Unread inbox notifications when the account is signed in and open.
    pub unread: Option<u32>,
}

/// The entry of the account whose database is `db` in `dir`; `None` while
/// no token has claimed it.
fn entry_in(db: &fl_db::Db, dir: &str) -> anyhow::Result<Option<Entry>> {
    let (viewer, signed_out) = db.read(|c| {
        Ok((fl_sync::sync::viewer(c)?, layout::setting(c, fl_sync::engine::SIGNED_OUT)?.is_some()))
    })?;
    Ok(viewer.map(|v| Entry { id: v.id, login: v.login, dir: dir.to_owned(), signed_out }))
}

/// The values of [`SHARED_SETTINGS`], in order.
fn shared_settings(db: &fl_db::Db) -> rusqlite::Result<Vec<Option<String>>> {
    db.read(|c| SHARED_SETTINGS.iter().map(|key| layout::setting(c, key)).collect())
}

/// Write `values` of [`SHARED_SETTINGS`]; `None` deletes the key.
fn set_shared_settings(c: &rusqlite::Connection, values: &[Option<String>]) -> rusqlite::Result<()> {
    for (key, value) in SHARED_SETTINGS.iter().zip(values) {
        match value {
            Some(v) => layout::set_setting(c, key, v)?,
            None => layout::delete_setting(c, key)?,
        }
    }
    Ok(())
}

/// A deletion's result: a file that is gone already is fine.
fn remove(result: std::io::Result<()>, path: &Path) -> anyhow::Result<()> {
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(anyhow::Error::new(e).context(format!("delete {}", path.display())))
        }
        _ => Ok(()),
    }
}

/// An account that is being removed, or was a moment ago.
pub struct Removal {
    pub dir: String,
    pub login: String,
    pub over: bool,
}

pub struct Accounts {
    /// Runs every account's engine. Held so that it lives as long as the app.
    runtime: tokio::runtime::Runtime,
    data_dir: PathBuf,
    sync_config: fl_sync::Config,
    offline: bool,
    read_only: bool,
    /// Bench and `--offline` runs never write `accounts.json`.
    persist: bool,
    /// The known accounts. Empty while the root database has no user.
    file: File,
    /// Every open account, by `dir`; `active` is one of them.
    open: Vec<(String, Entity<Store>)>,
    active: Entity<Store>,
    removals: Vec<Removal>,
}

impl Global for Accounts {}

impl Accounts {
    /// Start the runtime and open the active account (the root one if
    /// `accounts.json` is missing). See [`Store::open`] for the flags.
    pub fn init(
        data_dir: &Path,
        sync_config: fl_sync::Config,
        offline: bool,
        read_only: bool,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("fl-sync")
            .enable_all()
            .build()?;
        std::fs::create_dir_all(data_dir)?;
        let loaded = File::load(data_dir)?;
        let dir = loaded
            .as_ref()
            .and_then(|f| f.entry(f.active))
            .map_or_else(|| ROOT.to_owned(), |a| a.dir.clone());
        let config = sync_config.clone();
        let active = Store::open(&data_dir.join(&dir), config, offline, read_only, runtime.handle().clone(), cx)?;
        let file = match loaded {
            Some(file) => file,
            // From before accounts: the root database's user, if it has one.
            None => {
                let entry = entry_in(active.read(cx).db(), ROOT)?;
                File { version: 1, active: entry.as_ref().map_or(0, |e| e.id), accounts: entry.into_iter().collect() }
            }
        };
        cx.set_global(Self {
            runtime,
            data_dir: data_dir.to_owned(),
            sync_config,
            offline,
            read_only,
            persist: !offline && !read_only,
            file,
            open: vec![(dir, active.clone())],
            active,
            removals: Vec::new(),
        });
        Ok(())
    }

    /// The store to build a new workspace for. Only code that builds a
    /// workspace (or restores its tabs) may call this.
    pub fn active(cx: &App) -> Entity<Store> {
        cx.global::<Self>().active.clone()
    }

    /// `(pull requests, drafts)` not sent yet, over all accounts: the quit
    /// warning.
    pub fn draft_totals(cx: &App) -> (usize, usize) {
        let this = cx.global::<Self>();
        this.open.iter().map(|(_, s)| s.read(cx).drafts().read(cx).totals()).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Store the token of `identity` in its own account: the active one if
    /// it is that user's (or has no user yet), else a known or a new one in
    /// `accounts/<id>/`. Resolves to the store to switch to, if it is not
    /// the active one. The account is listed only once its token is stored.
    pub fn sign_in(identity: Identity, cx: &mut App) -> Task<anyhow::Result<Option<Entity<Store>>>> {
        let (target, dir) = match Self::track_active(cx).and_then(|()| Self::account_for(&identity, cx)) {
            Ok(found) => found,
            Err(e) => return Task::ready(Err(e)),
        };
        let (id, login) = (identity.viewer.id, identity.viewer.login.clone());
        let store = target.read(cx);
        let engine = store.sync().clone();
        let task = store.run(cx, async move { engine.sign_in(identity).await });
        cx.spawn(async move |cx| {
            task.await??;
            cx.update(|cx| {
                let this = cx.global_mut::<Self>();
                let switch = this.active != target;
                match this.file.accounts.iter_mut().find(|a| a.id == id) {
                    Some(entry) => {
                        entry.login = login;
                        entry.signed_out = false;
                    }
                    None => {
                        this.file.accounts.push(Entry { id, login, dir, signed_out: false });
                        // The root database's first user.
                        if this.file.active == 0 {
                            this.file.active = id;
                        }
                    }
                }
                this.save()?;
                Ok(switch.then_some(target))
            })
        })
    }

    /// The account `identity` belongs to and its `dir`, opened if it is not
    /// open yet.
    fn account_for(identity: &Identity, cx: &mut App) -> anyhow::Result<(Entity<Store>, String)> {
        let id = identity.viewer.id;
        let this = cx.global::<Self>();
        let owner = this.active.read(cx).db().read(fl_sync::sync::viewer)?;
        if owner.is_none_or(|o| o.id == id) {
            return Ok((this.active.clone(), this.active_dir().to_owned()));
        }
        let known = this.file.entry(id).map(|a| a.dir.clone());
        let dir = known.clone().unwrap_or_else(|| format!("accounts/{id}"));
        // Open already: a known account, or a new one whose sign-in failed.
        if let Some((_, store)) = this.open.iter().find(|(d, _)| *d == dir) {
            return Ok((store.clone(), dir));
        }
        let store = Self::open_dir(&dir, known.is_none().then_some(identity), cx)?;
        Ok((store, dir))
    }

    fn active_dir(&self) -> &str {
        self.open.iter().find(|(_, s)| *s == self.active).map_or(ROOT, |(d, _)| d)
    }

    /// Whether the active account is being removed: the only one, whose
    /// files must go before an empty account can open in its place.
    pub fn removing(cx: &App) -> bool {
        let this = cx.global::<Self>();
        !this.open.iter().any(|(_, s)| *s == this.active)
    }

    /// List the active account if a token claimed it after launch (`gh`, an
    /// old credential entry): it would be lost from `accounts.json` else.
    fn track_active(cx: &mut App) -> anyhow::Result<()> {
        anyhow::ensure!(!Self::removing(cx), "The account is being removed. Try again in a moment.");
        let this = cx.global::<Self>();
        let entry = entry_in(this.active.read(cx).db(), this.active_dir())?;
        let this = cx.global_mut::<Self>();
        if let Some(entry) = entry.filter(|e| this.file.entry(e.id).is_none()) {
            if this.file.active == 0 {
                this.file.active = entry.id;
            }
            this.file.accounts.push(entry);
        }
        Ok(())
    }

    /// Open the account in `dir`. `claim`: a new account, whose database
    /// gets its user before the engine starts (or a `gh` token of another
    /// user could claim it first).
    fn open_dir(dir: &str, claim: Option<&Identity>, cx: &mut App) -> anyhow::Result<Entity<Store>> {
        let this = cx.global::<Self>();
        let path = this.data_dir.join(dir);
        if let Some(identity) = claim {
            std::fs::create_dir_all(&path)?;
            identity.claim(&fl_db::Db::open(&fl_db::db_path(&path))?)?;
        }
        let (config, offline, read_only) = (this.sync_config.clone(), this.offline, this.read_only);
        let runtime = this.runtime.handle().clone();
        let store = Store::open(&path, config, offline, read_only, runtime, cx)?;
        cx.global_mut::<Self>().open.push((dir.to_owned(), store.clone()));
        Ok(store)
    }

    /// Open every other signed-in account, so its engine sends its queued
    /// actions and the account block can name its problems (D4). The databases open
    /// on a background thread; call this after the first frame.
    pub fn open_background(cx: &mut App) {
        let this = cx.global::<Self>();
        let closed = this.file.accounts.iter().filter(|a| !a.signed_out && !this.open.iter().any(|(d, _)| *d == a.dir));
        let dirs: Vec<(String, PathBuf)> = closed.map(|a| (a.dir.clone(), this.data_dir.join(&a.dir))).collect();
        for (dir, path) in dirs {
            let db = cx.background_spawn({
                let path = path.clone();
                async move { Store::open_db(&path) }
            });
            cx.spawn(async move |cx| {
                let db = db.await;
                cx.update(|cx| {
                    let this = cx.global::<Self>();
                    // A sign-in may have opened it meanwhile.
                    if this.open.iter().any(|(d, _)| *d == dir) {
                        return;
                    }
                    let db = match db {
                        Ok(db) => db,
                        Err(e) => {
                            let text = format!("Cannot open the account in {}: {e:#}", path.display());
                            Store::notice(&this.active.clone(), text, cx);
                            return;
                        }
                    };
                    Self::add_open(dir, db, cx);
                });
            })
            .detach();
        }
    }

    /// The store of the account in `dir`, whose database is open already.
    fn add_open(dir: String, db: std::sync::Arc<fl_db::Db>, cx: &mut App) -> Entity<Store> {
        let this = cx.global::<Self>();
        let (config, offline, read_only) = (this.sync_config.clone(), this.offline, this.read_only);
        let (path, runtime) = (this.data_dir.join(&dir), this.runtime.handle().clone());
        let store = Store::with_db(&path, db, config, offline, read_only, runtime, cx);
        cx.global_mut::<Self>().open.push((dir, store.clone()));
        store
    }

    /// How many accounts `accounts.json` lists.
    pub fn known(cx: &App) -> usize {
        cx.global::<Self>().file.accounts.len()
    }

    /// Login of `store`'s account if `accounts.json` knows it. In-memory only
    /// (safe to call while drawing).
    pub fn login_of(store: &Entity<Store>, cx: &App) -> Option<String> {
        let this = cx.global::<Self>();
        let dir = this.open.iter().find(|(_, s)| s == store).map(|(d, _)| d.as_str())?;
        this.file.accounts.iter().find(|a| a.dir == dir).map(|a| a.login.clone())
    }

    /// All known accounts, in order, with whether each is `active`'s and its
    /// unread inbox count (when signed in and open). Call on menu/palette open,
    /// not while drawing.
    pub fn list(active: &Entity<Store>, cx: &App) -> Vec<AccountItem> {
        let this = cx.global::<Self>();
        let active_dir = this.open.iter().find(|(_, s)| s == active).map(|(d, _)| d.as_str());
        let mut entries = this.file.accounts.clone();
        // A token (`gh`, old credential entry) may have claimed the active
        // database after launch before `accounts.json` was written.
        if let Some(dir) = active_dir
            && !entries.iter().any(|a| a.dir == dir)
            && let Ok(Some(entry)) = entry_in(active.read(cx).db(), dir)
        {
            entries.push(entry);
        }
        entries
            .into_iter()
            .map(|entry| {
                let is_active = active_dir == Some(entry.dir.as_str());
                let unread = if entry.signed_out {
                    None
                } else {
                    this.open
                        .iter()
                        .find(|(d, _)| *d == entry.dir)
                        .and_then(|(_, s)| s.read(cx).db().read(fl_db::queries::inbox::unread_count).ok())
                };
                AccountItem {
                    id: entry.id,
                    login: entry.login,
                    active: is_active,
                    signed_out: entry.signed_out,
                    unread,
                }
            })
            .collect()
    }

    /// Open `id` if it is not open yet and return its store.
    pub fn open_account(id: i64, cx: &mut App) -> anyhow::Result<Entity<Store>> {
        let dir = {
            let this = cx.global::<Self>();
            let Some(entry) = this.file.entry(id) else {
                anyhow::bail!("unknown account {id}");
            };
            if let Some((_, store)) = this.open.iter().find(|(d, _)| *d == entry.dir) {
                return Ok(store.clone());
            }
            entry.dir.clone()
        };
        Self::open_dir(&dir, None, cx)
    }

    /// The first other signed-in account (opened if needed), to switch to
    /// after signing out of `except` (D6).
    pub fn next_signed_in(except: &Entity<Store>, cx: &mut App) -> anyhow::Result<Option<Entity<Store>>> {
        let next_id = {
            let this = cx.global::<Self>();
            let except_dir = this.open.iter().find(|(_, s)| s == except).map(|(d, _)| d.as_str());
            this.file
                .accounts
                .iter()
                .find(|a| !a.signed_out && Some(a.dir.as_str()) != except_dir)
                .map(|a| a.id)
        };
        next_id.map(|id| Self::open_account(id, cx)).transpose()
    }

    /// Another account to show instead of `except` (opened if needed): a
    /// signed-in one if there is one. `None`: `except` is the only account.
    pub fn other(except: &Entity<Store>, cx: &mut App) -> anyhow::Result<Option<Entity<Store>>> {
        if let Some(next) = Self::next_signed_in(except, cx)? {
            return Ok(Some(next));
        }
        let this = cx.global::<Self>();
        let except_dir = this.open.iter().find(|(_, s)| s == except).map(|(d, _)| d.as_str());
        let id = this.file.accounts.iter().find(|a| Some(a.dir.as_str()) != except_dir).map(|a| a.id);
        id.map(|id| Self::open_account(id, cx)).transpose()
    }

    /// Whether accounts can be removed: not in a bench or `--offline` run,
    /// which never write `accounts.json`.
    pub fn can_remove(cx: &App) -> bool {
        cx.global::<Self>().persist
    }

    /// Delete the account of `store` (D6), which is on screen only if it is
    /// the only one. It leaves the list at once, so no menu offers it
    /// meanwhile. Then its engine stops, its token is deleted, its files are
    /// closed and deleted. The root account deletes its files, never the data
    /// directory: that also holds `accounts.json` and `accounts/`.
    ///
    /// In place of the only account, the data directory's own database opens
    /// as the active one, signed out: empty, or as it was if its file could
    /// not be deleted.
    pub fn remove(store: Entity<Store>, cx: &mut App) -> Task<anyhow::Result<()>> {
        let this = cx.global_mut::<Self>();
        if !this.persist {
            return Task::ready(Err(anyhow::anyhow!("Cannot remove the account: an offline or bench run keeps every account")));
        }
        let Some(dir) = this.open.iter().find(|(_, s)| *s == store).map(|(d, _)| d.clone()) else {
            return Task::ready(Err(anyhow::anyhow!("Cannot remove the account: it is not open")));
        };
        let mut file = this.file.clone();
        file.accounts.retain(|a| a.dir != dir);
        let on_screen = store == this.active;
        if on_screen && !file.accounts.is_empty() {
            return Task::ready(Err(anyhow::anyhow!("Cannot remove the account on screen")));
        }
        if on_screen {
            // The next user to sign in becomes the active one.
            file.active = 0;
        }
        // The look of the app outlives its only account. Read and saved
        // first: if that fails, nothing has changed yet.
        let look = on_screen.then(|| shared_settings(store.read(cx).db())).transpose();
        let this = cx.global_mut::<Self>();
        let look = match look.map_err(anyhow::Error::from).and_then(|look| file.save(&this.data_dir).map(|()| look)) {
            Ok(look) => look,
            Err(e) => return Task::ready(Err(e.context("Cannot remove the account"))),
        };
        let login = this.file.accounts.iter().find(|a| a.dir == dir).map(|a| a.login.clone()).unwrap_or_default();
        this.removals.push(Removal { dir: dir.clone(), login, over: false });
        this.file = file;
        this.open.retain(|(d, _)| *d != dir);
        let root = this.data_dir.clone();
        let path = root.join(&dir);
        let stop = store.update(cx, |s, cx| s.stop(cx));
        let s = store.read(cx);
        let (engine, db, git) = (s.sync().clone(), s.db().clone(), s.git_root().to_owned());
        let runtime = cx.global::<Self>().runtime.handle().clone();
        let gone = dir.clone();
        let removed = cx.spawn(async move |cx| {
            stop.await;
            // Deleting the token needs the owner from the database, so it
            // goes before the database closes. Its failure does not keep the
            // files: it is reported after they are gone.
            let sign_out = cx.background_executor().spawn(runtime.spawn(async move { engine.sign_out().await })).await;
            let deleted = cx
                .background_executor()
                .spawn(async move {
                    db.close()?;
                    if dir == ROOT {
                        let db = fl_db::db_path(&path);
                        for suffix in ["", "-wal", "-shm"] {
                            let mut file = db.clone().into_os_string();
                            file.push(suffix);
                            remove(std::fs::remove_file(&file), Path::new(&file))?;
                        }
                        remove(std::fs::remove_dir_all(&git), &git)
                    } else {
                        remove(std::fs::remove_dir_all(&path), &path)
                    }
                })
                .await
                .map_err(|e: anyhow::Error| e.context("Cannot finish removing the account"));
            if let Some(look) = look {
                let db = cx.background_executor().spawn(async move {
                    let db = Store::open_db(&root)?;
                    db.write(|c| {
                        let tx = c.transaction()?;
                        // Or a `gh` token would bring the account back.
                        layout::set_setting(&tx, fl_sync::engine::SIGNED_OUT, "true")?;
                        set_shared_settings(&tx, &look)?;
                        tx.commit()
                    })?;
                    anyhow::Ok(db)
                });
                let db = match db.await {
                    Ok(db) => db,
                    // A file that could not be deleted is the likely cause.
                    Err(e) => {
                        let cause = deleted.err().unwrap_or(e);
                        return Err(cause.context("Restart Forkline. No account can be opened"));
                    }
                };
                cx.update(|cx| {
                    let root = Self::add_open(ROOT.to_owned(), db, cx);
                    Self::make_active(root, cx)?;
                    // Its old user is still there if its file could not be
                    // deleted: listed, so that it can be removed again.
                    Self::track_active(cx)?;
                    cx.global::<Self>().save()
                })?;
            }
            deleted?;
            match sign_out {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(anyhow::Error::new(e).context("The account is removed, but its GitHub token was not deleted")),
                Err(e) => Err(anyhow::Error::new(e).context("The account is removed, but its GitHub token was not deleted")),
            }
        });
        cx.spawn(async move |cx| {
            let result = removed.await;
            cx.update(|cx| Self::end_removal(gone, result.is_ok(), cx));
            result
        })
    }

    /// The accounts the tray shows as being removed.
    pub fn removals(cx: &App) -> &[Removal] {
        &cx.global::<Self>().removals
    }

    /// The tray says for a moment that the account of `dir` is gone. What went
    /// wrong is in a notice instead.
    fn end_removal(dir: String, ok: bool, cx: &mut App) {
        let removals = &mut cx.global_mut::<Self>().removals;
        if !ok {
            return removals.retain(|r| r.dir != dir);
        }
        for removal in removals.iter_mut().filter(|r| r.dir == dir) {
            removal.over = true;
        }
        cx.spawn(async move |cx| {
            cx.background_executor().timer(FRESH).await;
            cx.update(|cx| cx.global_mut::<Self>().removals.retain(|r| r.dir != dir));
        })
        .detach();
    }

    /// Open every closed signed-in account now (`--open-menu account`, so the
    /// preview shows every account's unread count).
    pub fn open_signed_in_now(cx: &mut App) {
        let ids: Vec<i64> = {
            let this = cx.global::<Self>();
            this.file
                .accounts
                .iter()
                .filter(|a| !a.signed_out && !this.open.iter().any(|(d, _)| *d == a.dir))
                .map(|a| a.id)
                .collect()
        };
        for id in ids {
            let _ = Self::open_account(id, cx);
        }
    }

    /// The signed-in accounts open other than `store`'s, with their logins.
    /// A store whose sign-in has not stored its token yet is not one.
    pub fn others(store: &Entity<Store>, cx: &App) -> Vec<(SharedString, Entity<Store>)> {
        let this = cx.global::<Self>();
        let entry = |dir: &str| this.file.accounts.iter().find(|a| a.dir == dir && !a.signed_out);
        let others = this.open.iter().filter(|(_, s)| s != store);
        others.filter_map(|(dir, s)| Some((entry(dir)?.login.clone().into(), s.clone()))).collect()
    }

    /// Make `store` (an open account) the one new workspaces are built for.
    /// The look of the app comes with it: the shared settings of the old
    /// active account are copied to it, deleted ones included (D5).
    pub fn activate(store: Entity<Store>, cx: &mut App) -> anyhow::Result<()> {
        let this = cx.global::<Self>();
        let (from, to) = (this.active.read(cx).db().clone(), store.read(cx).db().clone());
        let values = shared_settings(&from)?;
        to.write(|c| {
            let tx = c.transaction()?;
            set_shared_settings(&tx, &values)?;
            tx.commit()
        })?;
        Self::make_active(store, cx)
    }

    /// Make `store` the active account, with its repo colours.
    fn make_active(store: Entity<Store>, cx: &mut App) -> anyhow::Result<()> {
        let to = store.read(cx).db().clone();
        let colors = to.read(fl_db::queries::repo::colors)?;
        cx.set_global(crate::theme::RepoColors::new(colors));
        let owner = to.read(fl_sync::sync::viewer)?;
        let this = cx.global_mut::<Self>();
        this.active = store;
        if let Some(owner) = owner {
            this.file.active = owner.id;
        }
        this.save()
    }

    /// Note that the user signed out of `store`'s account (or back in).
    pub fn set_signed_out(store: &Entity<Store>, signed_out: bool, cx: &mut App) -> anyhow::Result<()> {
        Self::track_active(cx)?;
        let owner = store.read(cx).db().read(fl_sync::sync::viewer)?;
        let this = cx.global_mut::<Self>();
        let Some(entry) = owner.and_then(|o| this.file.accounts.iter_mut().find(|a| a.id == o.id)) else {
            return Ok(());
        };
        entry.signed_out = signed_out;
        this.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        if self.persist { self.file.save(&self.data_dir) } else { Ok(()) }
    }

    /// Tests: open another account's store, offline.
    #[cfg(test)]
    pub fn open(data_dir: &Path, cx: &mut App) -> Entity<Store> {
        let runtime = cx.global::<Self>().runtime.handle().clone();
        let store =
            Store::open(data_dir, fl_sync::Config::test(crate::test_support::NO_GITHUB), true, false, runtime, cx).unwrap();
        cx.global_mut::<Self>().open.push((data_dir.to_string_lossy().into_owned(), store.clone()));
        store
    }

    /// Tests: make `store` the one new workspaces are built for.
    #[cfg(test)]
    pub fn set_active(store: Entity<Store>, cx: &mut App) {
        cx.global_mut::<Self>().active = store;
    }

    /// Tests: write `accounts.json` also in an offline run.
    #[cfg(test)]
    pub fn persist(cx: &mut App) {
        cx.global_mut::<Self>().persist = true;
    }
}

#[cfg(test)]
mod tests;
