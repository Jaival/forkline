//! What needs the user's eye about sync: status, sign-in state, the tasks they
//! wait for, errors and notices. Not drawn itself: [`crate::account_block`]
//! and [`crate::tray`] show it, and the account menus and the palette call
//! [`SyncWatch::sign_out`].
//!
//! It emits [`SyncEvent::SignIn`] when it first reads "signed out" and
//! whenever the state goes from signed in to signed out (GitHub rejected the
//! token). The workspace then shows the sign-in dialog.
//!
//! The other open accounts sync in the background. This names one whose token
//! GitHub rejected or whose actions failed, and passes on its notices, with
//! its login in front.

use std::time::Duration;

use fl_types::{ActionId, AuthState, Scope, SyncStatus, TaskState, Timestamp};
use gpui_kit::{App, Context, Entity, EventEmitter, SharedString, Subscription, Task};

use crate::accounts::Accounts;
use crate::activity::{self, Row, State, Work};
use crate::store::{self, Notice, Store};
use crate::undo::Undos;

/// So long a task that is over stands among the ones that are not.
pub(crate) const FRESH: Duration = Duration::from_secs(3);
/// So many tasks that are over stay in the opened tray.
const EARLIER: usize = 3;

pub enum SyncEvent {
    /// Show the sign-in dialog.
    SignIn,
    /// Sign-out finished and another account is signed in: switch to it (D6).
    Switch(Entity<Store>),
}

impl EventEmitter<SyncEvent> for SyncWatch {}

pub struct SyncWatch {
    store: Entity<Store>,
    pub(crate) status: Option<SyncStatus>,
    /// `None` until read, and always in a bench run (no sign-in there).
    auth: Option<AuthState>,
    /// What the user waits for, and what of it is over.
    tasks: Vec<fl_types::Task>,
    /// The tasks that were over less than [`FRESH`] ago, by key and end.
    fresh: Vec<(String, Timestamp)>,
    /// A Retry, Discard or Sign out that failed, or a [`Notice`].
    notice: Option<SharedString>,
    /// The error toast is open.
    pub(crate) toast: bool,
    /// The other open accounts.
    others: Vec<Other>,
    /// A sign-out is running (or handing off to another account): suppress
    /// auto-opening the sign-in dialog until we know whether we stay here.
    signing_out: bool,
    /// Redraws once a minute, and with it the window and the ages in its lists.
    _tick: Task<()>,
    /// Redraws once a second while something can be undone.
    _countdown: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

/// Another open account, as this one watches it.
struct Other {
    login: SharedString,
    store: Entity<Store>,
    /// What needs the user there: a rejected token, changes GitHub refused.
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
        let accounts = cx.observe_global::<Accounts>(|this, cx| {
            this.watch_others(cx);
            // One that is being removed is a task.
            cx.notify();
        });
        let undos = store.read(cx).undos().clone();
        let undos = cx.observe(&undos, Self::count_down);
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let mut this = Self {
            store,
            status: None,
            auth: None,
            tasks: Vec::new(),
            fresh: Vec::new(),
            notice: None,
            toast: false,
            others: Vec::new(),
            signing_out: false,
            _tick: tick,
            _countdown: None,
            _subscriptions: [subscription, notices, accounts, undos],
        };
        this.refetch(cx);
        this.watch_others(cx);
        this
    }

    /// Sign-in state, once read.
    pub fn auth(&self) -> Option<&AuthState> {
        self.auth.as_ref()
    }

    pub(crate) fn state(&self, cx: &App) -> State {
        let signed_out = self.auth.as_ref().is_some_and(|a| !a.signed_in);
        let others: Vec<&str> = self.others.iter().filter(|o| o.problem.is_some()).map(|o| o.login.as_ref()).collect();
        let work = Work {
            tasks: &self.tasks,
            undo: self.store.read(cx).undos().read(cx).changes(),
            removing: Accounts::removals(cx).iter().filter(|r| !r.over).count(),
        };
        State::new(self.status.as_ref(), signed_out, &others, &work)
    }

    /// Say how long something can be undone.
    fn count_down(&mut self, undos: Entity<Undos>, cx: &mut Context<Self>) {
        cx.notify();
        self._countdown = undos.read(cx).waiting().then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
        });
    }

    /// Take back what is in its undo time.
    pub(crate) fn undo(&self, id: u64, cx: &mut App) {
        if let Some(take_back) = self.store.read(cx).undos().read(cx).take_back(id) {
            take_back(cx);
        }
    }

    /// The tasks of now (one that is over stays [`FRESH`] long), the most
    /// urgent first, and the last ones that are over, the youngest first.
    pub(crate) fn rows(&self, cx: &App) -> (Vec<Row>, Vec<Row>) {
        let held = self.status.as_ref().and_then(|s| s.problem.as_ref());
        let clock = cx.background_executor().now();
        let undos = self.store.read(cx).undos().read(cx).list().iter().map(|u| Row::undo(u, clock));
        let removals = Accounts::removals(cx).iter().map(Row::removal);
        let fresh = |row: &Row, at| self.fresh.iter().any(|(key, end)| *end == at && **key == *row.key);
        let (now, mut earlier): (Vec<Row>, Vec<Row>) = activity::rows(&self.tasks, held, undos.chain(removals))
            .into_iter()
            .partition(|row| row.ended_at.is_none_or(|at| fresh(row, at)));
        earlier.sort_by_key(|row| std::cmp::Reverse(row.ended_at));
        earlier.truncate(EARLIER);
        (now, earlier)
    }

    /// The accounts that need the user, and why.
    pub(crate) fn other_problems(&self) -> Vec<(SharedString, SharedString)> {
        self.others.iter().filter_map(|o| Some((o.login.clone(), o.problem.clone()?))).collect()
    }

    fn show_notice(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.notice = Some(text);
        self.toast = true;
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
            let problem = (!parts.is_empty()).then(|| parts.join(" "));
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
        let task = store.run(cx, async move {
            let status = sync.status().await?;
            let auth = if with_auth { Some(sync.auth_state().await?) } else { None };
            Ok::<_, fl_sync::Error>((status, auth, sync.tasks().await))
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok((status, auth, tasks))) = task.await {
                let _ = this.update(cx, |this, cx| {
                    let first = this.status.replace(status).is_none();
                    match tasks {
                        Ok(tasks) => this.set_tasks(tasks, first, cx),
                        // The state is worth more than the list: keep the old one.
                        Err(e) => eprintln!("forkline: cannot read the tasks: {e}"),
                    }
                    if let Some(auth) = auth {
                        this.set_auth(auth, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `first`: what is over now was over before the app looked.
    fn set_tasks(&mut self, tasks: Vec<fl_types::Task>, first: bool, cx: &mut Context<Self>) {
        let ends = |tasks: &[fl_types::Task]| -> Vec<(String, Timestamp)> {
            let end = |t: &fl_types::Task| if let TaskState::Over { at } = t.state { Some((t.key.clone(), at)) } else { None };
            tasks.iter().filter_map(end).collect()
        };
        let known = ends(&self.tasks);
        self.tasks = tasks;
        self.store.read(cx).undos().clone().update(cx, |u, _| u.clear_sent());
        let fresh: Vec<_> = ends(&self.tasks).into_iter().filter(|end| !first && !known.contains(end)).collect();
        if fresh.is_empty() {
            return;
        }
        self.fresh.extend(fresh.iter().cloned());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FRESH).await;
            let _ = this.update(cx, |this, cx| {
                this.fresh.retain(|end| !fresh.contains(end));
                cx.notify();
            });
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

    /// Run `op` on the engine; its `sync` change refreshes the status. A
    /// failure becomes the notice.
    pub(crate) fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        self.notice = None;
        let (owner, signing_out) = (self.store.clone(), matches!(op, Op::SignOut));
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.run(cx, async move {
            match op {
                Op::Retry(ids) => {
                    for id in ids {
                        engine.retry(id).await?;
                    }
                }
                Op::Discard(ids) => {
                    for id in ids {
                        engine.discard(id).await?;
                    }
                }
                Op::SignOut => engine.sign_out().await?,
            }
            Ok::<_, fl_sync::Error>(())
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
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Take back changes that wait. Their text goes back to where it was
    /// written, and their items are read from GitHub: a change that waits after
    /// a network error may have reached it all the same.
    pub(crate) fn cancel(&mut self, ids: Vec<ActionId>, cx: &mut Context<Self>) {
        let owner = self.store.clone();
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.try_run(cx, {
            let engine = engine.clone();
            async move { engine.cancel(ids).await }
        });
        cx.spawn(async move |this, cx| match task.await {
            Ok(Some(cancelled)) => cx.update(|cx| {
                let store = owner.read(cx);
                store.run(cx, async move { engine.refresh(cancelled.items).await }).detach();
                store.drafts().clone().update(cx, |d, cx| d.take_back(cancelled.actions, cx));
            }),
            // It is being sent: the tray shows it.
            Ok(None) => {}
            Err(error) => {
                let _ = this.update(cx, |this, cx| this.show_notice(error.into(), cx));
            }
        })
        .detach();
    }

    /// What the toast says: the other accounts' problems and the last notice.
    pub(crate) fn errors(&self) -> Vec<SharedString> {
        let others = self.other_problems().into_iter().map(|(login, problem)| format!("{login}: {problem}").into());
        others.chain(self.notice.clone()).collect()
    }

    /// Close the toast. The notice is gone after that; what another account
    /// needs stays in the tray.
    pub(crate) fn close_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = false;
        self.notice = None;
        cx.notify();
    }

    /// As if the engine said this.
    #[cfg(test)]
    pub(crate) fn show_for_test(&mut self, status: SyncStatus, tasks: Vec<fl_types::Task>, cx: &mut Context<Self>) {
        self.status = Some(status);
        self.set_tasks(tasks, false, cx);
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
}

pub(crate) enum Op {
    Retry(Vec<ActionId>),
    Discard(Vec<ActionId>),
    SignOut,
}

#[cfg(test)]
mod tests {
    use fl_types::Scope;
    use gpui_kit::TestAppContext;

    use crate::test_support::{open_seeded, wait_for, write};

    #[gpui_kit::test]
    fn a_new_pin_counts_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let repo = "INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1, 'R', 'o', 'a', 0);";
        let (_, ws) = open_seeded(cx, dir.path(), repo);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        let pinned = |cx: &mut TestAppContext| cx.read(|cx| watch.read(cx).status.as_ref().map(|s| s.repos_pinned));
        wait_for(cx, "the status", |cx| pinned(cx) == Some(0));
        write(cx, "UPDATE repos SET pinned = 1", Scope::REPOS);
        // No clock moves here.
        wait_for(cx, "the pin", |cx| pinned(cx) == Some(1));
    }
}
