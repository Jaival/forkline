//! What needs the user's eye about sync: status, sign-in state, failed actions,
//! errors and notices. Not drawn itself; [`crate::account_block`] shows it, and the
//! account menus and the palette call [`SyncWatch::sign_out`].
//!
//! It emits [`SyncEvent::SignIn`] when it first reads "signed out" and
//! whenever the state goes from signed in to signed out (GitHub rejected the
//! token). The workspace then shows the sign-in dialog.
//!
//! The other open accounts sync in the background. This names one whose token
//! GitHub rejected or whose actions failed, and passes on its notices, with
//! its login in front.

use std::time::Duration;

use fl_types::{ActionId, AuthState, FailedAction, Scope, SyncSource, SyncStatus};
use gpui_kit::{Context, Entity, EventEmitter, SharedString, Subscription, Task};

use crate::accounts::Accounts;
use crate::store::{self, Notice, Store};
use crate::sync_text;

pub enum SyncEvent {
    /// Show the sign-in dialog.
    SignIn,
    /// Sign-out finished and another account is signed in: switch to it (D6).
    Switch(Entity<Store>),
}

impl EventEmitter<SyncEvent> for SyncWatch {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Popover {
    Failed,
}

pub struct SyncWatch {
    store: Entity<Store>,
    pub(crate) status: Option<SyncStatus>,
    /// `None` until read, and always in a bench run (no sign-in there).
    auth: Option<AuthState>,
    /// Read while the failed list is open.
    pub(crate) failed: Vec<FailedAction>,
    pub(crate) popover: Option<Popover>,
    /// A Retry, Discard or Sign out that failed, or a [`Notice`].
    notice: Option<SharedString>,
    /// The error toast is open (the alert icon toggles it).
    pub(crate) toast: bool,
    /// The other open accounts.
    others: Vec<Other>,
    /// A sign-out is running (or handing off to another account): suppress
    /// auto-opening the sign-in dialog until we know whether we stay here.
    signing_out: bool,
    /// Waits for the next redraw; see [`Self::tick`].
    _tick: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// Another open account, as this one watches it.
struct Other {
    login: SharedString,
    store: Entity<Store>,
    /// What needs the user there: a rejected token, failed actions.
    problem: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl SyncWatch {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        // The status counts the pinned repositories too.
        let subscription = store::on_change(cx, &store, Scope::SYNC | Scope::REPOS, |this: &mut Self, cx| this.refetch(cx));
        let notices = cx.subscribe(&store, |this, _, ev: &Notice, cx| {
            this.show_notice(ev.0.clone(), cx);
        });
        let accounts = cx.observe_global::<Accounts>(|this, cx| this.watch_others(cx));
        let mut this = Self {
            store,
            status: None,
            auth: None,
            failed: Vec::new(),
            popover: None,
            notice: None,
            toast: false,
            others: Vec::new(),
            signing_out: false,
            _tick: Task::ready(()),
            _subscriptions: [subscription, notices, accounts],
        };
        this.tick(cx);
        this.refetch(cx);
        this.watch_others(cx);
        this
    }

    /// Redraw when the age of the last sync reads differently: each second in
    /// its first minute, then once a minute. That also redraws the window, and
    /// with it the ages in its lists.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let age = self.status.as_ref().and_then(|s| s.last_synced_at).map(|at| (fl_sync::now() - at).max(0));
        let wait = match age {
            Some(..60) => 1,
            Some(age) => 60 - age.unsigned_abs() % 60,
            None => 60,
        };
        let timer = cx.background_executor().timer(Duration::from_secs(wait));
        self._tick = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.tick(cx);
                cx.notify();
            });
        });
    }

    /// Sign-in state, once read.
    pub fn auth(&self) -> Option<&AuthState> {
        self.auth.as_ref()
    }

    fn show_notice(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.notice = Some(text);
        self.toast = true;
        self.popover = None;
        cx.notify();
    }

    /// Follow the open accounts other than this one's (one more opened).
    fn watch_others(&mut self, cx: &mut Context<Self>) {
        let others = Accounts::others(&self.store, cx);
        let same = |(login, store): &(SharedString, Entity<Store>), o: &Other| *store == o.store && *login == o.login;
        if others.len() == self.others.len() && others.iter().zip(&self.others).all(|(a, b)| same(a, b)) {
            return;
        }
        cx.notify();
        let mut old = std::mem::take(&mut self.others);
        for (login, store) in others {
            if let Some(ix) = old.iter().position(|o| same(&(login.clone(), store.clone()), o)) {
                self.others.push(old.swap_remove(ix));
                continue;
            }
            let sync = store::on_change(cx, &store, Scope::SYNC, {
                let store = store.clone();
                move |this: &mut Self, cx| {
                    if let Some(ix) = this.others.iter().position(|o| o.store == store) {
                        this.refetch_other(ix, cx);
                    }
                }
            });
            let notices = cx.subscribe(&store, {
                let login = login.clone();
                move |this, _, ev: &Notice, cx| this.show_notice(format!("{login}: {}", ev.0).into(), cx)
            });
            self.others.push(Other { login, store, problem: None, _subscriptions: [sync, notices] });
            self.refetch_other(self.others.len() - 1, cx);
        }
    }

    /// Read what needs the user in another account.
    fn refetch_other(&mut self, ix: usize, cx: &mut Context<Self>) {
        let other = &self.others[ix];
        let (key, login) = (other.store.clone(), other.login.clone());
        let store = other.store.read(cx);
        let sync = store.sync().clone();
        let with_auth = !store.read_only();
        let task = store.run(cx, async move {
            let failed = sync.status().await?.failed_actions;
            // A token GitHub rejected, or none at all.
            let rejected = with_auth && !sync.auth_state().await?.signed_in;
            Ok::<_, fl_sync::Error>((failed, rejected))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok((failed, rejected))) = task.await else { return };
            let changes = match failed {
                0 => None,
                1 => Some("1 change did not reach GitHub.".to_owned()),
                n => Some(format!("{n} changes did not reach GitHub.")),
            };
            let signed_out = rejected.then(|| format!("Signed out. Sign in as {login} again."));
            let parts: Vec<String> = signed_out.into_iter().chain(changes).collect();
            let problem = (!parts.is_empty()).then(|| format!("{login}: {}", parts.join(" ")));
            let _ = this.update(cx, |this, cx| {
                let Some(other) = this.others.iter_mut().find(|o| o.store == key) else { return };
                let problem = problem.map(SharedString::from);
                if problem.is_some() && problem != other.problem {
                    this.toast = true;
                }
                other.problem = problem;
                cx.notify();
            });
        })
        .detach();
    }

    fn refetch(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let sync = store.sync().clone();
        // A bench run never signs in, and `auth_state` may start `gh`.
        let with_auth = !store.read_only();
        let with_failed = self.popover == Some(Popover::Failed);
        let task = store.run(cx, async move {
            let status = sync.status().await?;
            let auth = if with_auth { Some(sync.auth_state().await?) } else { None };
            let failed = if with_failed { sync.failed_actions().await? } else { Vec::new() };
            Ok::<_, fl_sync::Error>((status, auth, failed))
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok((status, auth, failed))) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if status.failed_actions == 0 && this.popover == Some(Popover::Failed) {
                        this.popover = None;
                    }
                    this.status = Some(status);
                    this.tick(cx);
                    this.failed = failed;
                    if let Some(auth) = auth {
                        this.set_auth(auth, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_auth(&mut self, auth: AuthState, cx: &mut Context<Self>) {
        let was_signed_in = self.auth.as_ref().map(|a| a.signed_in);
        // An account being removed signs out too: the empty one that follows
        // it asks.
        if !auth.signed_in && was_signed_in != Some(false) && !self.signing_out && !Accounts::removing(cx) {
            cx.emit(SyncEvent::SignIn);
        }
        self.auth = Some(auth);
    }

    /// Forget the token. If another account is signed in, switch to it (D6);
    /// a failure becomes the notice.
    pub(crate) fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        self.signing_out = true;
        self.run(Op::SignOut, cx);
    }

    pub(crate) fn toggle(&mut self, popover: Popover, cx: &mut Context<Self>) {
        self.popover = (self.popover != Some(popover)).then_some(popover);
        self.notice = None;
        self.toast = false;
        if self.popover == Some(Popover::Failed) {
            self.refetch(cx);
        }
        cx.notify();
    }

    /// Run `op` on the engine; its `sync` change refreshes the status. A
    /// failure becomes the notice.
    pub(crate) fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        self.notice = None;
        let (owner, signing_out) = (self.store.clone(), matches!(op, Op::SignOut));
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.run(cx, async move {
            match op {
                Op::Retry(id) => engine.retry(id).await,
                Op::Discard(id) => engine.discard(id).await,
                Op::RetryAll => engine.retry_all().await,
                Op::DiscardAll => engine.discard_all().await,
                Op::SignOut => engine.sign_out().await,
            }
        });
        cx.spawn(async move |this, cx| {
            if signing_out {
                let outcome = match task.await {
                    Ok(Ok(())) => cx.update(|cx| {
                        Accounts::set_signed_out(&owner, true, cx)?;
                        if Accounts::active(cx) == owner {
                            Accounts::next_signed_in(&owner, cx)
                        } else {
                            Ok(None)
                        }
                    }),
                    Ok(Err(e)) => Err(e.into()),
                    Err(e) => Err(e.into()),
                };
                let _ = this.update(cx, |this, cx| match outcome {
                    Ok(Some(next)) => {
                        // The switch can fail; this watch must stay usable then.
                        this.signing_out = false;
                        cx.emit(SyncEvent::Switch(next));
                    }
                    Ok(None) => {
                        this.signing_out = false;
                        if Accounts::active(cx) == owner && this.auth.as_ref().is_some_and(|a| !a.signed_in) {
                            cx.emit(SyncEvent::SignIn);
                        }
                    }
                    Err(e) => {
                        this.signing_out = false;
                        this.notice = Some(format!("{e:#}").into());
                        this.toast = true;
                        this.popover = None;
                        if Accounts::active(cx) == owner && this.auth.as_ref().is_some_and(|a| !a.signed_in) {
                            cx.emit(SyncEvent::SignIn);
                        }
                        cx.notify();
                    }
                });
                return;
            }
            let error = match task.await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                // An action the user ran: show its error at once.
                this.notice = Some(error.into());
                this.toast = true;
                this.popover = None;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What stops sync, the sources that failed, the other accounts' problems
    /// and the last failed action.
    pub(crate) fn errors(&self) -> Vec<SharedString> {
        let now = fl_sync::now();
        let sync = self.status.iter().flat_map(|s| {
            let stops = s.error.clone().or_else(|| s.problem.as_ref().map(|p| sync_text::problem(p, now)));
            // Explore is optional: its failure is the status's `note`.
            let sources = s.sources.iter().filter(|s| s.source != SyncSource::Explore);
            stops.into_iter().chain(sources.filter_map(move |s| sync_text::source_problem(s, now)))
        });
        let others = self.others.iter().filter_map(|o| o.problem.clone());
        sync.map(SharedString::from).chain(others).chain(self.notice.clone()).collect()
    }

    pub(crate) fn toggle_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = !self.toast;
        self.popover = None;
        cx.notify();
    }

    /// Close the toast. A failed action's error is gone after that; the sync
    /// error stays behind the icon until the next sync clears it.
    pub(crate) fn close_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = false;
        self.notice = None;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn errors_for_test(&self) -> Vec<SharedString> {
        self.errors()
    }

    #[cfg(test)]
    pub(crate) fn notice(&self) -> Option<&SharedString> {
        self.notice.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn failed_ids(&self) -> Vec<ActionId> {
        self.failed.iter().map(|f| f.id).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Retry(ActionId),
    Discard(ActionId),
    RetryAll,
    DiscardAll,
    SignOut,
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use gpui_kit::test::TestWindowExt as _;

    use fl_types::Scope;

    use crate::test_support::{open_seeded, query_i64, wait_for, write};

    // Two comments that failed for good (their local rows were rolled back).
    const SEED: &str = r#"
        INSERT INTO users(id, login) VALUES (1, 'me');
        INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1, 'R', 'o', 'a', 0);
        INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at)
          VALUES (1,'I',1,1,0,'open','an issue',1,0,10);
        INSERT INTO action_queue(id,kind,payload_json,target_table,target_id,state,attempts,next_attempt_at,last_error,created_at,summary) VALUES
          (7,'comment','{"kind":"comment","issue_id":1,"body_md":"first"}','issues',1,'failed',5,1,'GitHub 422: nope',1,'Comment on o/a#1'),
          (8,'comment','{"kind":"comment","issue_id":1,"body_md":"second"}','issues',1,'failed',5,2,'GitHub 422: nope',2,'Comment on o/a#1');"#;

    /// Pass one second at a time; how often the watch redrew.
    fn redraws(cx: &mut TestAppContext, watch: &gpui_kit::Entity<super::SyncWatch>, secs: u32) -> usize {
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let redraw = count.clone();
        let _watching = cx.update(|cx| cx.observe(watch, move |_, _| redraw.set(redraw.get() + 1)));
        for _ in 0..secs {
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        }
        count.get()
    }

    #[gpui_kit::test]
    fn the_status_redraws_each_second_only_while_it_shows_seconds(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let synced = |ago: i64| {
            let at = fl_sync::now() - ago;
            format!("INSERT OR REPLACE INTO sync_state(key, last_synced_at) VALUES ('notifications', {at}), ('search', {at});")
        };
        let (_, ws) = open_seeded(cx, dir.path(), &synced(0));
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        let age = |cx: &mut TestAppContext| {
            cx.read(|cx| watch.read(cx).status.as_ref().and_then(|s| s.last_synced_at).map(|at| fl_sync::now() - at))
        };
        wait_for(cx, "the status", |cx| age(cx).is_some());
        assert_eq!(redraws(cx, &watch, 5), 5);
        write(cx, &synced(3600), Scope::SYNC);
        wait_for(cx, "the new status", |cx| age(cx).is_some_and(|age| age >= 3600));
        // The clock on the wall may have moved on a little since `synced`.
        let redraws = redraws(cx, &watch, 120);
        assert!((1..=3).contains(&redraws), "{redraws}");
    }

    #[gpui_kit::test]
    fn a_new_pin_counts_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, ws) = open_seeded(cx, dir.path(), SEED);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        let pinned = |cx: &mut TestAppContext| cx.read(|cx| watch.read(cx).status.as_ref().map(|s| s.repos_pinned));
        wait_for(cx, "the status", |cx| pinned(cx) == Some(0));
        write(cx, "UPDATE repos SET pinned = 1", Scope::REPOS);
        // No clock moves here.
        wait_for(cx, "the pin", |cx| pinned(cx) == Some(1));
    }

    #[gpui_kit::test]
    fn retry_and_discard_failed_actions(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        let click = |cx: &mut TestAppContext, id: gpui_kit::ElementId| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        wait_for(cx, "2 failed", |cx| cx.read(|cx| watch.read(cx).status.as_ref().is_some_and(|s| s.failed_actions == 2)));
        click(cx, "sync-failed".into());
        wait_for(cx, "the list loads", |cx| cx.read(|cx| watch.read(cx).failed_ids() == [7, 8]));

        // Retry: back in the queue as pending, and applied locally again.
        click(cx, ("failed-retry", 0usize).into());
        wait_for(cx, "7 retried", |cx| cx.read(|cx| watch.read(cx).failed_ids() == [8]));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue WHERE id = 7 AND state = 'pending'"), 1);
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM comments WHERE issue_id = 1 AND body_md = 'first'"), 1);

        // Discard the last one: gone, and the list closes.
        click(cx, ("failed-discard", 0usize).into());
        wait_for(cx, "8 discarded", |cx| cx.read(|cx| watch.read(cx).popover.is_none()));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue WHERE id = 8"), 0);
        assert!(cx.read(|cx| watch.read(cx).notice.is_none()));
    }

    /// In the rail the dot on the avatar opens the list, not the account menu
    /// below it.
    #[gpui_kit::test]
    fn the_rails_dot_opens_the_failed_list(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        wait_for(cx, "2 failed", |cx| cx.read(|cx| watch.read(cx).status.as_ref().is_some_and(|s| s.failed_actions == 2)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("ctrl-b", cx);
            window.render_frame(cx);
            window.click("sync-failed", cx);
        })
        .unwrap();
        wait_for(cx, "the list loads", |cx| cx.read(|cx| watch.read(cx).failed_ids() == [7, 8]));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(("failed-discard", 0usize), cx);
        })
        .unwrap();
        wait_for(cx, "7 discarded", |cx| cx.read(|cx| watch.read(cx).failed_ids() == [8]));
    }

    #[gpui_kit::test]
    fn retry_all_and_discard_all(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        let click = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let open_list = |cx: &mut TestAppContext| {
            wait_for(cx, "2 failed", |cx| cx.read(|cx| watch.read(cx).status.as_ref().is_some_and(|s| s.failed_actions == 2)));
            click(cx, "sync-failed");
            wait_for(cx, "the list loads", |cx| cx.read(|cx| watch.read(cx).failed_ids() == [7, 8]));
        };

        open_list(cx);
        click(cx, "failed-retry-all");
        wait_for(cx, "both retried", |cx| cx.read(|cx| watch.read(cx).popover.is_none()));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue WHERE state = 'pending'"), 2);
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM comments WHERE issue_id = 1"), 2);

        crate::test_support::write(cx, "UPDATE action_queue SET state = 'failed'", fl_types::Scope::SYNC);
        open_list(cx);
        click(cx, "failed-discard-all");
        wait_for(cx, "both discarded", |cx| cx.read(|cx| watch.read(cx).popover.is_none()));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue"), 0);
        assert!(cx.read(|cx| watch.read(cx).notice.is_none()));
    }

    /// An error is not in the status line: the alert opens a toast with it,
    /// and Close dismisses it.
    #[gpui_kit::test]
    fn the_alert_opens_an_error_toast(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        cx.update(|cx| {
            watch.update(cx, |f, cx| {
                f.notice = Some("GitHub 502: bad gateway".into());
                cx.notify();
            })
        });
        let frame = |cx: &mut TestAppContext, click: Option<&'static str>| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                if let Some(id) = click {
                    window.click(id, cx);
                    window.render_frame(cx);
                }
                window.try_find("sync-toast").is_some()
            })
            .unwrap()
        };
        assert!(!frame(cx, None), "closed until clicked");
        assert!(frame(cx, Some("sync-error")));
        assert!(!frame(cx, Some("sync-toast-close")));
        assert!(cx.read(|cx| watch.read(cx).notice.is_none()));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("sync-error").is_none(), "no errors left");
        })
        .unwrap();
    }
}
