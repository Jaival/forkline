//! The open accounts: one [`Store`] each, and the tokio runtime their sync
//! engines share.
//!
//! [`Accounts::active`] is the store a new workspace is built for. Views never
//! look it up later: they keep the store they were built with, because the
//! last drawn frame keeps an old workspace (and its click handlers) alive
//! after a switch. See `docs/design/multi-account-plan.md`, D7.

use gpui_kit::{App, Entity, Global};

use crate::store::Store;

pub struct Accounts {
    /// Runs every account's engine. Held so that it lives as long as the app.
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests open a second account so far"))]
    runtime: tokio::runtime::Runtime,
    /// Every open account; `active` is one of them.
    stores: Vec<Entity<Store>>,
    active: Entity<Store>,
}

impl Global for Accounts {}

impl Accounts {
    /// Start the runtime and open the account in `data_dir` as the active
    /// one. See [`Store::open`] for the flags.
    pub fn init(
        data_dir: &std::path::Path,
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
        let active = Store::open(data_dir, sync_config, offline, read_only, runtime.handle().clone(), cx)?;
        cx.set_global(Self { runtime, stores: vec![active.clone()], active });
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
        cx.global::<Self>().stores.iter().map(|s| s.read(cx).drafts().read(cx).totals()).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Tests: open another account's store, offline.
    #[cfg(test)]
    pub fn open(data_dir: &std::path::Path, cx: &mut App) -> Entity<Store> {
        let runtime = cx.global::<Self>().runtime.handle().clone();
        let store =
            Store::open(data_dir, fl_sync::Config::test(crate::test_support::NO_GITHUB), true, false, runtime, cx).unwrap();
        cx.global_mut::<Self>().stores.push(store.clone());
        store
    }

    /// Tests: make `store` the one new workspaces are built for.
    #[cfg(test)]
    pub fn set_active(store: Entity<Store>, cx: &mut App) {
        cx.global_mut::<Self>().active = store;
    }
}
