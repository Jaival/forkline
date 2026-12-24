//! Footer: sync status ("Synced 12 s ago", pending / failed actions, errors),
//! the failed-actions list with Retry / Discard, and Sign out (the account
//! menu in the sidebar and rail, and the palette, call [`Footer::sign_out`]).
//!
//! The footer also watches the sign-in state: it emits
//! [`FooterEvent::SignIn`] when it first reads "signed out" and whenever the
//! state goes from signed in to signed out (GitHub rejected the token). The
//! workspace then shows the sign-in dialog.
//!
//! The other open accounts sync in the background. The footer names one
//! whose token GitHub rejected or whose actions failed, and shows its
//! notices, with its login in front.

use std::time::Duration;

use fl_types::{ActionId, AuthState, FailedAction, Scope, SyncStatus};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    deferred, div, px,
};

use crate::accounts::Accounts;
use crate::motion::hover_bg;
use crate::store::{self, Notice, Store};
use crate::theme::{ActivePalette as _, FOOTER_HEIGHT, RADIUS, RADIUS_SM, TextScale as _, scaled};

/// The relative time ticks once a second; the status itself is refetched on
/// a `sync` change and every `REFETCH_EVERY` ticks.
const TICK: Duration = Duration::from_secs(1);
const REFETCH_EVERY: u32 = 10;

pub enum FooterEvent {
    /// Show the sign-in dialog.
    SignIn,
    /// Sign-out finished and another account is signed in: switch to it (D6).
    Switch(Entity<Store>),
}

impl EventEmitter<FooterEvent> for Footer {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popover {
    Failed,
}

pub struct Footer {
    store: Entity<Store>,
    status: Option<SyncStatus>,
    /// `None` until read, and always in a bench run (no sign-in there).
    auth: Option<AuthState>,
    /// Read while the failed list is open.
    failed: Vec<FailedAction>,
    popover: Option<Popover>,
    /// A Retry, Discard or Sign out that failed, or a [`Notice`].
    notice: Option<SharedString>,
    /// The error toast is open (the alert icon toggles it).
    toast: bool,
    /// The errors last shown in the toast, kept while it fades out.
    toast_shown: Vec<SharedString>,
    /// The other open accounts.
    others: Vec<Other>,
    /// A sign-out is running (or handing off to another account): suppress
    /// auto-opening the sign-in dialog until we know whether we stay here.
    signing_out: bool,
    _tick: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// Another open account, as the footer watches it.
struct Other {
    login: SharedString,
    store: Entity<Store>,
    /// What needs the user there: a rejected token, failed actions.
    problem: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl Footer {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let subscription = store::on_change(cx, &store, Scope::SYNC, |this: &mut Self, cx| this.refetch(cx));
        let notices = cx.subscribe(&store, |this, _, ev: &Notice, cx| {
            this.show_notice(ev.0.clone(), cx);
        });
        let accounts = cx.observe_global::<Accounts>(|this, cx| this.watch_others(cx));
        let tick = cx.spawn(async move |this, cx| {
            let mut n = 0u32;
            loop {
                cx.background_executor().timer(TICK).await;
                n += 1;
                let alive = this.update(cx, |this, cx| {
                    if n.is_multiple_of(REFETCH_EVERY) {
                        this.refetch(cx);
                        for ix in 0..this.others.len() {
                            this.refetch_other(ix, cx);
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            store,
            status: None,
            auth: None,
            failed: Vec::new(),
            popover: None,
            notice: None,
            toast: false,
            toast_shown: Vec::new(),
            others: Vec::new(),
            signing_out: false,
            _tick: tick,
            _subscriptions: [subscription, notices, accounts],
        };
        this.refetch(cx);
        this.watch_others(cx);
        this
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

    /// Follow the open accounts other than this footer's (one more opened).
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
            cx.emit(FooterEvent::SignIn);
        }
        self.auth = Some(auth);
    }

    /// Forget the token. If another account is signed in, switch to it (D6);
    /// a failure shows in the footer.
    pub(crate) fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        self.signing_out = true;
        self.run(Op::SignOut, cx);
    }

    fn toggle(&mut self, popover: Popover, cx: &mut Context<Self>) {
        self.popover = (self.popover != Some(popover)).then_some(popover);
        self.notice = None;
        self.toast = false;
        if self.popover == Some(Popover::Failed) {
            self.refetch(cx);
        }
        cx.notify();
    }

    /// Run `op` on the engine; its `sync` change refreshes the footer. A
    /// failure shows in the footer.
    fn run(&mut self, op: Op, cx: &mut Context<Self>) {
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
                        // The switch can fail; this footer must stay usable then.
                        this.signing_out = false;
                        cx.emit(FooterEvent::Switch(next));
                    }
                    Ok(None) => {
                        this.signing_out = false;
                        if Accounts::active(cx) == owner && this.auth.as_ref().is_some_and(|a| !a.signed_in) {
                            cx.emit(FooterEvent::SignIn);
                        }
                    }
                    Err(e) => {
                        this.signing_out = false;
                        this.notice = Some(format!("{e:#}").into());
                        this.toast = true;
                        this.popover = None;
                        if Accounts::active(cx) == owner && this.auth.as_ref().is_some_and(|a| !a.signed_in) {
                            cx.emit(FooterEvent::SignIn);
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

    /// The sync error and the last failed action, if any.
    fn errors(&self) -> Vec<SharedString> {
        let sync = self.status.as_ref().and_then(|s| s.error.clone()).map(SharedString::from);
        let others = self.others.iter().filter_map(|o| o.problem.clone());
        sync.into_iter().chain(others).chain(self.notice.clone()).collect()
    }

    fn toggle_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = !self.toast;
        self.popover = None;
        cx.notify();
    }

    /// Close the toast. A failed action's error is gone after that; the sync
    /// error stays behind the icon until the next sync clears it.
    fn close_toast(&mut self, cx: &mut Context<Self>) {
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

    fn failed_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let rows = self.failed.iter().enumerate().map(|(ix, f)| {
            let id = f.id;
            h_flex()
                .gap_2()
                .py(px(6.))
                .items_start()
                .when(ix > 0, |d| d.border_t_1().border_color(p.border))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(f.summary.clone()))
                        .child(div().truncate().text_color(p.closed.fg).child(f.error.clone())),
                )
                .child(
                    Button::new(("failed-retry", ix))
                        .xsmall()
                        .ghost()
                        .label("Retry")
                        .on_click(cx.listener(move |this, _, _, cx| this.run(Op::Retry(id), cx))),
                )
                .child(
                    Button::new(("failed-discard", ix))
                        .xsmall()
                        .ghost()
                        .label("Discard")
                        .on_click(cx.listener(move |this, _, _, cx| this.run(Op::Discard(id), cx))),
                )
        });
        popover_box("footer-failed-list", cx)
            .left(px(8.))
            .w(px(440.))
            .child(
                h_flex()
                    .gap_2()
                    .pb_1()
                    .items_start()
                    .child(div().flex_1().text_color(p.text_muted).child("These changes did not reach GitHub and were undone."))
                    .when(self.failed.len() > 1, |d| {
                        d.child(
                            Button::new("failed-retry-all")
                                .xsmall()
                                .ghost()
                                .label("Retry all")
                                .on_click(cx.listener(|this, _, _, cx| this.run(Op::RetryAll, cx))),
                        )
                        .child(
                            Button::new("failed-discard-all")
                                .xsmall()
                                .ghost()
                                .label("Discard all")
                                .on_click(cx.listener(|this, _, _, cx| this.run(Op::DiscardAll, cx))),
                        )
                    }),
            )
            .child(div().id("footer-failed-rows").max_h(px(260.)).overflow_y_scroll().children(rows))
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Retry(ActionId),
    Discard(ActionId),
    RetryAll,
    DiscardAll,
    SignOut,
}

/// A box over the dock, just above the footer.
fn popover_box(id: &'static str, cx: &Context<Footer>) -> gpui_kit::Stateful<gpui_kit::Div> {
    let p = cx.palette();
    div()
        .id(id)
        .occlude()
        .absolute()
        .bottom(px(30.))
        .p_2()
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border_strong)
        .bg(p.control)
        .text_color(p.text)
        .text_small()
        .shadow_lg()
}

impl Render for Footer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let errors = self.errors();
        let (synced, pending, failed, note) = match &self.status {
            None => ("Loading…".to_owned(), 0, 0, None),
            Some(s) => (
                // Until every pinned repo had its first deep sync, say how
                // far it got: lists fill in over minutes on a first run.
                if s.repos_synced < s.repos_pinned {
                    format!("Syncing repos: {} of {}", s.repos_synced, s.repos_pinned)
                } else {
                    s.last_synced_at.map_or("Not synced yet".to_owned(), |t| {
                        format!("Synced {} ago", crate::text::ago(fl_sync::now() - t))
                    })
                },
                s.pending_actions,
                s.failed_actions,
                s.note.clone(),
            ),
        };
        let syncing = self.status.as_ref().is_some_and(|s| s.repos_synced < s.repos_pinned);
        let signed_out = self.auth.as_ref().is_some_and(|a| !a.signed_in);
        let (icon, icon_color) = match (!errors.is_empty(), signed_out, &self.status) {
            (true, _, _) => (IconName::TriangleAlert, p.closed.fg),
            (_, true, _) => (IconName::CircleUser, p.text_muted),
            (_, _, Some(s)) if s.last_synced_at.is_some() && !syncing => (IconName::CircleCheck, p.open.fg),
            _ => (IconName::Loader, p.text_muted),
        };
        let left = h_flex()
            .gap(px(8.))
            .items_center()
            .map(|d| {
                let icon = Icon::new(icon).with_size(px(12.)).text_color(icon_color);
                if errors.is_empty() {
                    return d.child(icon);
                }
                // The alert opens the error toast.
                let n = errors.len();
                d.child(
                    div()
                        .id("footer-error")
                        .test_support()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .rounded(RADIUS_SM)
                        .cursor_pointer()
                        .text_color(p.closed.fg)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_toast(cx)))
                        .map(|d| hover_bg(d, if self.toast { p.hover } else { p.hover.opacity(0.) }, Some(p.hover)))
                        .child(icon)
                        .child(if n == 1 { "1 error".to_owned() } else { format!("{n} errors") }),
                )
            })
            .map(|d| {
                if signed_out {
                    d.child(
                        Button::new("footer-sign-in")
                            .xsmall()
                            .link()
                            .label("Sign in to sync")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FooterEvent::SignIn))),
                    )
                } else {
                    d.child(synced)
                }
            })
            .when_some((pending > 0).then_some(pending), |el, n| el.child(format!("{n} pending")))
            .when_some((failed > 0).then_some(failed), |el, n| {
                el.child(
                    div()
                        .id("footer-failed")
                        .test_support()
                        .cursor_pointer()
                        .text_color(p.closed.fg)
                        .hover(|s| s.underline())
                        .child(format!("{n} failed"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(Popover::Failed, cx))),
                )
            })
            .when_some(note, |el, n| {
                el.child(div().id("footer-note").test_support().min_w_0().truncate().text_color(p.text_faint).child(n))
            });
        let hints = ["Ctrl K commands", "j / k move", "Enter open"];
        let mut right = h_flex().gap(px(8.)).items_center().text_color(p.text_faint);
        for (ix, hint) in hints.into_iter().enumerate() {
            if ix > 0 {
                right = right.child("·");
            }
            right = right.child(hint);
        }
        let popover = match self.popover {
            Some(Popover::Failed) if !self.failed.is_empty() => Some(self.failed_list(cx)),
            _ => None,
        };
        // The toast fades in and, once closed (or its errors clear), out.
        let live = self.toast && !errors.is_empty();
        if live {
            self.toast_shown = errors;
        }
        let t = crate::motion::presence("footer-toast", live, crate::motion::MENU, window, cx);
        if t.is_none() {
            self.toast_shown.clear();
        }
        let toast = t.filter(|_| !self.toast_shown.is_empty()).map(|t| {
            let title = if self.toast_shown.len() == 1 { "Error" } else { "Errors" };
            let toast = fl_ui::Toast::error("footer-toast", title, self.toast_shown.clone())
                .on_close({
                    let this = cx.entity().downgrade();
                    move |_, cx| _ = this.update(cx, |this, cx| this.close_toast(cx))
                });
            div().absolute().left(px(8.)).bottom(px(30.)).child(crate::motion::surface(
                div().relative().child(toast).when(!live, |d| d.child(crate::motion::shield())),
                t,
                -6.,
            ))
        });
        div()
            .relative()
            .flex_none()
            .child(
                h_flex()
                    .id("footer")
                    .h(scaled(FOOTER_HEIGHT))
                    .px(px(14.))
                    .gap(px(8.))
                    .items_center()
                    .justify_between()
                    .bg(p.surface)
                    .border_t_1()
                    .border_color(p.border)
                    .text_small()
                    .text_color(p.text_muted)
                    .child(left)
                    .child(right),
            )
            .children(popover.map(|p| deferred(p).with_priority(1)))
            .children(toast.map(|t| deferred(t).with_priority(1)))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use gpui_kit::test::TestWindowExt as _;

    use crate::test_support::{open_seeded, query_i64, wait_for};

    // Two comments that failed for good (their local rows were rolled back).
    const SEED: &str = r#"
        INSERT INTO users(id, login) VALUES (1, 'me');
        INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1, 'R', 'o', 'a', 0);
        INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at)
          VALUES (1,'I',1,1,0,'open','an issue',1,0,10);
        INSERT INTO action_queue(id,kind,payload_json,target_table,target_id,state,attempts,next_attempt_at,last_error,created_at,summary) VALUES
          (7,'comment','{"kind":"comment","issue_id":1,"body_md":"first"}','issues',1,'failed',5,1,'GitHub 422: nope',1,'Comment on o/a#1'),
          (8,'comment','{"kind":"comment","issue_id":1,"body_md":"second"}','issues',1,'failed',5,2,'GitHub 422: nope',2,'Comment on o/a#1');"#;

    #[gpui_kit::test]
    fn retry_and_discard_failed_actions(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let footer = cx.read(|cx| ws.read(cx).footer().clone());
        let click = |cx: &mut TestAppContext, id: gpui_kit::ElementId| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        wait_for(cx, "2 failed", |cx| cx.read(|cx| footer.read(cx).status.as_ref().is_some_and(|s| s.failed_actions == 2)));
        click(cx, "footer-failed".into());
        wait_for(cx, "the list loads", |cx| cx.read(|cx| footer.read(cx).failed_ids() == [7, 8]));

        // Retry: back in the queue as pending, and applied locally again.
        click(cx, ("failed-retry", 0usize).into());
        wait_for(cx, "7 retried", |cx| cx.read(|cx| footer.read(cx).failed_ids() == [8]));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue WHERE id = 7 AND state = 'pending'"), 1);
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM comments WHERE issue_id = 1 AND body_md = 'first'"), 1);

        // Discard the last one: gone, and the list closes.
        click(cx, ("failed-discard", 0usize).into());
        wait_for(cx, "8 discarded", |cx| cx.read(|cx| footer.read(cx).popover.is_none()));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue WHERE id = 8"), 0);
        assert!(cx.read(|cx| footer.read(cx).notice.is_none()));
    }

    #[gpui_kit::test]
    fn retry_all_and_discard_all(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let footer = cx.read(|cx| ws.read(cx).footer().clone());
        let click = |cx: &mut TestAppContext, id: &'static str| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let open_list = |cx: &mut TestAppContext| {
            wait_for(cx, "2 failed", |cx| cx.read(|cx| footer.read(cx).status.as_ref().is_some_and(|s| s.failed_actions == 2)));
            click(cx, "footer-failed");
            wait_for(cx, "the list loads", |cx| cx.read(|cx| footer.read(cx).failed_ids() == [7, 8]));
        };

        open_list(cx);
        click(cx, "failed-retry-all");
        wait_for(cx, "both retried", |cx| cx.read(|cx| footer.read(cx).popover.is_none()));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue WHERE state = 'pending'"), 2);
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM comments WHERE issue_id = 1"), 2);

        crate::test_support::write(cx, "UPDATE action_queue SET state = 'failed'", fl_types::Scope::SYNC);
        open_list(cx);
        click(cx, "failed-discard-all");
        wait_for(cx, "both discarded", |cx| cx.read(|cx| footer.read(cx).popover.is_none()));
        assert_eq!(query_i64(cx, "SELECT COUNT(*) FROM action_queue"), 0);
        assert!(cx.read(|cx| footer.read(cx).notice.is_none()));
    }

    /// An error is not in the footer line: the alert opens a toast with it,
    /// and Close dismisses it.
    #[gpui_kit::test]
    fn the_alert_opens_an_error_toast(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open_seeded(cx, dir.path(), SEED);
        let footer = cx.read(|cx| ws.read(cx).footer().clone());
        cx.update(|cx| {
            footer.update(cx, |f, cx| {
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
                window.try_find("footer-toast").is_some()
            })
            .unwrap()
        };
        assert!(!frame(cx, None), "closed until clicked");
        assert!(frame(cx, Some("footer-error")));
        assert!(!frame(cx, Some("footer-toast-close")));
        assert!(cx.read(|cx| footer.read(cx).notice.is_none()));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("footer-error").is_none(), "no errors left");
        })
        .unwrap();
    }
}
