//! The account at the bottom of the sidebar or the rail. In the sidebar the
//! activity tray rises from the avatar and the line under the name says the
//! state of sync; in the rail a ring round the avatar shows it. The error toast
//! stands above the account.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, WeakEntity, Window, deferred,
    div, px, relative,
};

use crate::accounts::Accounts;
use crate::activity::{Ring, State, Tone};
use crate::motion::{self, DropdownMenu as _};
use crate::parts::{self, frame_button};
use crate::rail;
use crate::sidebar;
use crate::store::Store;
use crate::sync_text;
use crate::sync_watch::{SyncEvent, SyncWatch};
use crate::theme::{ActivePalette as _, Palette, RAIL_BUTTON, STEM_LINE, TextScale as _, scaled};
use crate::tray::{self, STEM};
use crate::workspace::Workspace;

const AVATAR: f32 = 28.;
/// The ring round it in the rail.
const RING: f32 = 38.;
/// The height of the account in the sidebar.
pub(crate) const ACCOUNT_ROW: f32 = 44.;

pub struct AccountBlock {
    ws: WeakEntity<Workspace>,
    store: Entity<Store>,
    watch: Entity<SyncWatch>,
    /// Drawn in the rail: the avatar alone.
    pub(crate) rail: bool,
    /// The opened tray shows the tasks instead.
    pub(crate) tray_open: bool,
    /// The errors last shown in the toast, kept while it fades out.
    toast_shown: Vec<SharedString>,
    _changes: Subscription,
}

fn color(tone: Tone, p: &Palette) -> Hsla {
    match tone {
        Tone::Quiet | Tone::Off => p.text_muted,
        Tone::Warn => p.pending.fg,
        Tone::Bad => p.closed.fg,
    }
}

impl AccountBlock {
    pub fn new(ws: WeakEntity<Workspace>, store: Entity<Store>, watch: Entity<SyncWatch>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&watch, |_, _, cx| cx.notify());
        Self { ws, store, watch, rail: false, tray_open: false, toast_shown: Vec::new(), _changes: changes }
    }

    fn login(&self, cx: &App) -> Option<String> {
        match self.watch.read(cx).auth() {
            Some(a) if a.signed_in => Some(a.login.clone().unwrap_or_else(|| "?".to_owned())),
            None if self.store.read(cx).read_only() => None,
            _ => Accounts::login_of(&self.store, cx),
        }
    }

    /// Who it is and the state of sync, one part per line.
    fn tooltip(&self, login: Option<&str>, state: &State, cx: &App) -> SharedString {
        let account = login.map(|l| if *state == State::SignedOut { format!("{l} (signed out)") } else { format!("Signed in as {l}") });
        let problem = self.watch.read(cx).status.as_ref().and_then(|s| s.problem.as_ref()).map(sync_text::problem);
        let lines: Vec<String> = account.into_iter().chain([state.sentence()]).chain(problem).collect();
        lines.join("\n").into()
    }

    /// The state of sync under the name. A click opens the tray, or the sign-in
    /// dialog; it occludes the account button below.
    fn line(&self, state: &State, cx: &App) -> impl IntoElement + use<> {
        let p = cx.palette();
        let text = state.line();
        let signed_out = *state == State::SignedOut;
        let (ws, watch) = (self.ws.clone(), self.watch.clone());
        h_flex().w_full().min_w_0().child(
            div()
                .id(if signed_out { "sync-sign-in" } else { "sync-line" })
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .truncate()
                .text_small()
                .text_color(color(state.tone(), p))
                .occlude()
                .cursor_pointer()
                .hover(|s| s.underline())
                .when(!signed_out, |d| d.tooltip(tray::tip(format!("{}\nActivity (Ctrl+J)", state.sentence()))))
                .on_click(move |_, window, cx| match signed_out {
                    true => watch.update(cx, |_, cx| cx.emit(SyncEvent::SignIn)),
                    false => _ = ws.update(cx, |ws, cx| ws.toggle_activity(window, cx)),
                })
                .child(text),
        )
    }

    fn in_sidebar(&self, login: Option<&str>, state: &State, cx: &App) -> AnyElement {
        let p = cx.palette();
        let line = self.line(state, cx);
        let row = h_flex().w_full().min_w_0().gap(px(10.)).items_center();
        let account = match login {
            None => row
                .px(px(8.))
                .h(scaled(ACCOUNT_ROW))
                .child(h_flex().w(px(AVATAR)).flex_none().justify_center().child(self.no_account(p)))
                .child(line)
                .into_any_element(),
            Some(login) => {
                let name =
                    div().w_full().truncate().text_secondary().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(login.to_owned());
                let button = frame_button("nav-account", cx)
                    .w_full()
                    .h(scaled(ACCOUNT_ROW))
                    .pl(px(8.))
                    .pr(px(2.))
                    .justify_start()
                    .child(
                        row.child(fl_ui::avatar(login, AVATAR, p.avatar(login)))
                            .child(v_flex().flex_1().min_w_0().items_start().child(name).child(line)),
                    )
                    .tooltip(self.tooltip(Some(login), state, cx));
                self.with_menu(button)
            }
        };
        let tray = if self.tray_open { None } else { tray::closed(&self.watch.read(cx).rows(cx).0, p) };
        // The tray's line goes on to the avatar.
        let stem = tray.is_some().then(|| {
            div()
                .absolute()
                .left(px(STEM - STEM_LINE / 2.))
                .w(px(STEM_LINE))
                .top_0()
                .bottom(relative(0.5))
                .mb(px(AVATAR / 2.))
                .bg(p.stem)
        });
        let ws = self.ws.clone();
        let tray = tray.map(|tray| {
            let tray = tray
                .tooltip(tray::tip("Activity (Ctrl+J)"))
                .on_click(move |_, window, cx| _ = ws.update(cx, |ws, cx| ws.toggle_activity(window, cx)));
            motion::hover_bg(tray, p.hover.opacity(0.), Some(p.hover))
        });
        v_flex()
            .w_full()
            .children(tray)
            .child(
                h_flex()
                    .relative()
                    .gap(px(4.))
                    .items_center()
                    .children(stem)
                    .child(div().flex_1().min_w_0().child(account))
                    .children(self.ws.upgrade().map(|ws| sidebar::theme_button(&ws, cx))),
            )
            .into_any_element()
    }

    fn in_rail(&self, login: Option<&str>, state: &State, cx: &App) -> AnyElement {
        let p = cx.palette();
        let button = frame_button("nav-account", cx).size(px(RAIL_BUTTON)).tooltip(self.tooltip(login, state, cx));
        let watch = self.watch.clone();
        let button = match login {
            Some(login) => self.with_menu(button.child(fl_ui::avatar(login, AVATAR, p.avatar(login)))),
            None => button
                .icon(self.no_account(p))
                .on_click(move |_, _, cx| watch.update(cx, |_, cx| cx.emit(SyncEvent::SignIn)))
                .into_any_element(),
        };
        let color = color(state.tone(), p);
        let ring = match state.ring() {
            Ring::None => None,
            Ring::Part(part) => Some(parts::ring(RING, p.stem, p.accent, 0., part).into_any_element()),
            Ring::Turns => Some(tray::turning("sync-ring-turns".into(), RING, p).into_any_element()),
            Ring::Full => Some(parts::ring(RING, color, color, 0., 0.).into_any_element()),
        };
        let offset = px((RAIL_BUTTON - RING) / 2.);
        div()
            .relative()
            .children(ring.map(|ring| {
                div().id("sync-ring").test_support().aria_label(state.line()).absolute().top(offset).left(offset).child(ring)
            }))
            .child(button)
            .into_any_element()
    }

    fn no_account(&self, p: &Palette) -> Icon {
        Icon::new(IconName::CircleUser).with_size(px(16.)).text_color(p.text_muted)
    }

    fn with_menu(&self, button: Button) -> AnyElement {
        match self.ws.upgrade() {
            Some(ws) => button.dropdown_menu(rail::account_menu(&ws)).into_any_element(),
            None => button.into_any_element(),
        }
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
        let watch = self.watch.clone();
        let toast = fl_ui::Toast::error("sync-toast", title, self.toast_shown.clone())
            .on_close(move |_, cx| watch.update(cx, |w, cx| w.close_toast(cx)));
        let content = div().relative().child(toast).when(!live, |d| d.child(motion::shield()));
        Some(motion::surface(content, t, -6.).into_any_element())
    }
}

/// `content` over the page and the opened tray, just above the account.
fn above(content: AnyElement) -> impl IntoElement {
    deferred(div().absolute().left_0().bottom(relative(1.)).pb(px(6.)).child(content)).with_priority(2)
}

impl Render for AccountBlock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toast = self.toast(window, cx);
        let state = self.watch.read(cx).state(cx);
        let login = self.login(cx);
        let account = if self.rail { self.in_rail(login.as_deref(), &state, cx) } else { self.in_sidebar(login.as_deref(), &state, cx) };
        div().relative().w_full().min_w_0().when(self.rail, |d| d.flex().justify_center()).child(account).children(toast.map(above))
    }
}
