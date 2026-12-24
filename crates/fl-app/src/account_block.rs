//! The account at the bottom of the sidebar or the rail, and what
//! [`SyncWatch`] says about it: "Synced 12 s ago", errors, failed and pending
//! changes. In the rail a dot on the avatar and the tooltip say it. The list
//! of failed changes and the error toast stand above the account.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, WeakEntity,
    Window, deferred, div, px, relative,
};

use crate::accounts::Accounts;
use crate::motion::{self, DropdownMenu as _};
use crate::parts::{self, DOT_LARGE, Floating as _, frame_button};
use crate::rail;
use crate::store::Store;
use crate::sync_watch::{Op, Popover, SyncEvent, SyncWatch};
use crate::theme::{ActivePalette as _, RAIL_BUTTON, TextScale as _, scaled};
use crate::workspace::Workspace;

const AVATAR: f32 = 28.;

pub struct AccountBlock {
    ws: WeakEntity<Workspace>,
    store: Entity<Store>,
    watch: Entity<SyncWatch>,
    /// Drawn in the rail: the avatar alone.
    pub(crate) rail: bool,
    /// The errors last shown in the toast, kept while it fades out.
    toast_shown: Vec<SharedString>,
    _changes: Subscription,
}

/// What needs the user, the most urgent first. A click on it opens the
/// message, the list or the sign-in dialog.
#[derive(Clone, Copy, PartialEq)]
enum Alert {
    Errors(usize),
    Failed(u32),
    SignIn,
}

impl Alert {
    fn id(self) -> &'static str {
        match self {
            Self::Errors(_) => "sync-error",
            Self::Failed(_) => "sync-failed",
            Self::SignIn => "sync-sign-in",
        }
    }

    fn text(self) -> SharedString {
        match self {
            Self::Errors(1) => "1 error".into(),
            Self::Errors(n) => format!("{n} errors").into(),
            Self::Failed(n) => format!("{n} failed").into(),
            Self::SignIn => "Sign in to sync".into(),
        }
    }

    fn open(self, watch: &mut SyncWatch, cx: &mut Context<SyncWatch>) {
        match self {
            Self::Errors(_) => watch.toggle_toast(cx),
            Self::Failed(_) => watch.toggle(Popover::Failed, cx),
            Self::SignIn => cx.emit(SyncEvent::SignIn),
        }
    }
}

/// [`SyncWatch`] in words.
struct Status {
    alerts: Vec<Alert>,
    pending: u32,
    /// "Synced 12 s ago", or how far the first sync is.
    synced: String,
    note: Option<String>,
}

impl Status {
    fn new(watch: &SyncWatch) -> Self {
        let errors = watch.errors().len();
        let signed_out = watch.auth().is_some_and(|a| !a.signed_in);
        let failed = watch.status.as_ref().map_or(0, |s| s.failed_actions);
        let synced = match &watch.status {
            None => "Loading…".to_owned(),
            // Until every pinned repo had its first deep sync, say how far it
            // got: lists fill in over minutes on a first run.
            Some(s) if s.repos_synced < s.repos_pinned => format!("Syncing {} of {}", s.repos_synced, s.repos_pinned),
            Some(s) => s
                .last_synced_at
                .map_or("Not synced yet".to_owned(), |t| format!("Synced {} ago", crate::text::ago(fl_sync::now() - t))),
        };
        Self {
            alerts: [
                (errors > 0).then_some(Alert::Errors(errors)),
                (failed > 0).then_some(Alert::Failed(failed)),
                signed_out.then_some(Alert::SignIn),
            ]
            .into_iter()
            .flatten()
            .collect(),
            pending: watch.status.as_ref().map_or(0, |s| s.pending_actions),
            synced,
            note: watch.status.as_ref().and_then(|s| s.note.clone()),
        }
    }

    /// Everything, one part per line.
    fn tooltip(&self, login: Option<&str>) -> SharedString {
        let signed_out = self.alerts.contains(&Alert::SignIn);
        let account = login.map(|l| if signed_out { format!("{l} (signed out)") } else { format!("Signed in as {l}") });
        let alerts = self.alerts.iter().map(|a| a.text().to_string());
        let pending = (self.pending > 0).then(|| format!("{} pending", self.pending));
        let synced = (!signed_out).then(|| self.synced.clone());
        let lines: Vec<String> = account.into_iter().chain(alerts).chain(pending).chain(synced).chain(self.note.clone()).collect();
        lines.join("\n").into()
    }
}

impl AccountBlock {
    pub fn new(ws: WeakEntity<Workspace>, store: Entity<Store>, watch: Entity<SyncWatch>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&watch, |_, _, cx| cx.notify());
        Self { ws, store, watch, rail: false, toast_shown: Vec::new(), _changes: changes }
    }

    fn login(&self, cx: &App) -> Option<String> {
        match self.watch.read(cx).auth() {
            Some(a) if a.signed_in => Some(a.login.clone().unwrap_or_else(|| "?".to_owned())),
            None if self.store.read(cx).read_only() => None,
            _ => Accounts::login_of(&self.store, cx),
        }
    }

    /// A click handler that changes the watch.
    fn on_watch<E, F>(&self, f: F) -> impl Fn(&E, &mut Window, &mut App) + 'static + use<E, F>
    where
        F: Fn(&mut SyncWatch, &mut Context<SyncWatch>) + 'static,
    {
        let watch = self.watch.clone();
        move |_, _, cx| watch.update(cx, |w, cx| f(w, cx))
    }

    /// `el` opens what `alert` is about. It occludes the account button below.
    fn alert(&self, alert: Alert, el: Div) -> AnyElement {
        el.id(alert.id())
            .occlude()
            .cursor_pointer()
            .on_click(self.on_watch(move |w, cx| alert.open(w, cx)))
            .test_support()
            .into_any_element()
    }

    /// The line below the name: what needs the user, else the last sync.
    fn status_line(&self, status: &Status, cx: &App) -> Div {
        let p = cx.palette();
        let quiet = status.alerts.is_empty() && status.pending == 0;
        h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_small()
            .text_color(p.text_muted)
            .children(status.alerts.iter().map(|&a| {
                let color = if a == Alert::SignIn { p.accent_text } else { p.closed.fg };
                self.alert(a, div().flex_none().text_color(color).hover(|s| s.underline()).child(a.text()))
            }))
            .when(status.pending > 0, |d| d.child(format!("{} pending", status.pending)))
            .when(quiet, |d| {
                let text = status.note.clone().unwrap_or_else(|| status.synced.clone());
                d.child(div().min_w_0().truncate().child(text))
            })
    }

    fn in_sidebar(&self, login: Option<&str>, status: &Status, cx: &App) -> AnyElement {
        let p = cx.palette();
        let line = self.status_line(status, cx);
        let row = h_flex().w_full().min_w_0().gap(px(10.)).items_center();
        let Some(login) = login else {
            return row
                .px(px(8.))
                .h(scaled(44.))
                .child(Icon::new(IconName::CircleUser).with_size(px(16.)).text_color(p.text_muted))
                .child(line)
                .into_any_element();
        };
        let name = div().w_full().truncate().text_secondary().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(login.to_owned());
        let button = frame_button("nav-account", cx)
            .w_full()
            .h(scaled(44.))
            .pl(px(8.))
            .pr(px(2.))
            .justify_start()
            .child(
                row.child(fl_ui::avatar(login, AVATAR, p.avatar(login)))
                    .child(v_flex().flex_1().min_w_0().items_start().child(name).child(line)),
            )
            .tooltip(status.tooltip(Some(login)));
        self.with_menu(button)
    }

    fn in_rail(&self, login: Option<&str>, status: &Status, cx: &App) -> AnyElement {
        let p = cx.palette();
        let button = frame_button("nav-account", cx).size(px(RAIL_BUTTON)).tooltip(status.tooltip(login));
        let button = match login {
            Some(login) => self.with_menu(button.child(fl_ui::avatar(login, AVATAR, p.avatar(login)))),
            None => button
                .icon(Icon::new(IconName::CircleUser).with_size(px(16.)))
                .on_click(self.on_watch(|_, cx| cx.emit(SyncEvent::SignIn)))
                .into_any_element(),
        };
        // The dot is small; the box around it takes the click.
        let dot = |color: Hsla| {
            div().absolute().top(px(-2.)).right(px(-2.)).size(px(16.)).flex().items_center().justify_center().child(
                parts::dot(DOT_LARGE, color).border_2().border_color(p.surface),
            )
        };
        div()
            .relative()
            .child(button)
            .children(status.alerts.first().map(|&a| {
                let color = if a == Alert::SignIn { p.pending.fg } else { p.closed.fg };
                self.alert(a, dot(color))
            }))
            .when(status.alerts.is_empty() && status.pending > 0, |d| d.child(dot(p.pending.fg)))
            .into_any_element()
    }

    fn with_menu(&self, button: Button) -> AnyElement {
        match self.ws.upgrade() {
            Some(ws) => button.dropdown_menu(rail::account_menu(&ws)).into_any_element(),
            None => button.into_any_element(),
        }
    }

    fn failed_list(&self, cx: &Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let failed = &self.watch.read(cx).failed;
        let button = |id: gpui_kit::ElementId, label: &'static str, op: Op| {
            Button::new(id).xsmall().ghost().label(label).on_click(self.on_watch(move |w, cx| w.run(op, cx)))
        };
        let rows = failed.iter().enumerate().map(|(ix, f)| {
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
                .child(button(("failed-retry", ix).into(), "Retry", Op::Retry(f.id)))
                .child(button(("failed-discard", ix).into(), "Discard", Op::Discard(f.id)))
        });
        let header = h_flex()
            .gap_2()
            .pb_1()
            .items_start()
            .child(div().flex_1().text_color(p.text_muted).child("These changes did not reach GitHub and were undone."))
            .when(failed.len() > 1, |d| {
                d.child(button("failed-retry-all".into(), "Retry all", Op::RetryAll))
                    .child(button("failed-discard-all".into(), "Discard all", Op::DiscardAll))
            });
        div()
            .id("sync-failed-list")
            .occlude()
            .w(px(440.))
            .p_2()
            .floating(&p)
            .text_small()
            .child(header)
            .child(div().id("sync-failed-rows").max_h(px(260.)).overflow_y_scroll().children(rows))
            .into_any_element()
    }

    /// The error toast. It fades in and, once closed (or its errors clear),
    /// out.
    fn toast(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let watch = self.watch.read(cx);
        let errors = watch.errors();
        let live = watch.toast && !errors.is_empty();
        if live {
            self.toast_shown = errors;
        }
        let t = motion::presence("sync-toast", live, motion::MENU, window, cx);
        if t.is_none() {
            self.toast_shown.clear();
        }
        let t = t.filter(|_| !self.toast_shown.is_empty())?;
        let title = if self.toast_shown.len() == 1 { "Error" } else { "Errors" };
        let close = self.on_watch::<(), _>(|w, cx| w.close_toast(cx));
        let toast = fl_ui::Toast::error("sync-toast", title, self.toast_shown.clone()).on_close(move |window, cx| close(&(), window, cx));
        let content = div().relative().child(toast).when(!live, |d| d.child(motion::shield()));
        Some(motion::surface(content, t, -6.).into_any_element())
    }
}

/// `content` over the page, just above the account.
fn above(content: AnyElement) -> impl IntoElement {
    deferred(div().absolute().left_0().bottom(relative(1.)).pb(px(6.)).child(content)).with_priority(1)
}

impl Render for AccountBlock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toast = self.toast(window, cx);
        let watch = self.watch.read(cx);
        let failed_list = (watch.popover == Some(Popover::Failed) && !watch.failed.is_empty()).then(|| self.failed_list(cx));
        let status = Status::new(watch);
        let login = self.login(cx);
        let account = if self.rail { self.in_rail(login.as_deref(), &status, cx) } else { self.in_sidebar(login.as_deref(), &status, cx) };
        div().relative().w_full().min_w_0().when(self.rail, |d| d.flex().justify_center()).child(account).children(failed_list.map(above)).children(toast.map(above))
    }
}
