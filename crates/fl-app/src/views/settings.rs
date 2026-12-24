//! Settings: app behaviour that is not appearance. One switch so far.

use fl_db::queries::layout;
use fl_types::Scope;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div, px,
};

use super::Built;
use crate::store::{self, Store};
use crate::theme::{ActivePalette as _, TextScale as _};

/// Settings key: `false` keeps the last active tab at launch; anything else
/// (or no row) opens Home.
pub const OPEN_HOME_KEY: &str = "open_home";

/// Whether launch opens Home.
pub fn open_home(store: &Entity<Store>, cx: &App) -> bool {
    store.read(cx).db().read(|c| layout::setting(c, OPEN_HOME_KEY)).ok().flatten().as_deref()
        != Some("false")
}

/// Save the launch choice.
pub fn set_open_home(store: &Entity<Store>, on: bool, cx: &mut App) {
    let db = store.read(cx).db().clone();
    let value = if on { "true" } else { "false" };
    if let Err(e) = db.write(|c| layout::set_setting(c, OPEN_HOME_KEY, value)) {
        eprintln!("forkline: cannot save settings: {e:#}");
    }
    Store::emit_changed(store, Scope::SETTINGS, cx);
}

pub struct SettingsView {
    store: Entity<Store>,
    open_home: bool,
    focus: FocusHandle,
}

impl SettingsView {
    pub fn build(store: Entity<Store>, cx: &mut App) -> Built {
        let on = open_home(&store, cx);
        let view = cx.new(|cx| {
            store::on_change(cx, &store, Scope::SETTINGS, |this: &mut Self, cx| {
                this.open_home = open_home(&this.store, cx);
                cx.notify();
            })
            .detach();
            Self { store, open_home: on, focus: cx.focus_handle() }
        });
        let focus = view.read(cx).focus.clone();
        Built { view: view.into(), focus }
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .bg(p.bg)
            .p(px(24.))
            .gap(px(16.))
            .text_body()
            .child(div().text_pane_title().font_weight(FontWeight::SEMIBOLD).child("Settings"))
            .child(
                h_flex()
                    .max_w(px(560.))
                    .gap(px(16.))
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(2.))
                            .child(div().text_color(p.text_strong).child("Open Home on launch"))
                            .child(
                                div()
                                    .text_small()
                                    .text_color(p.text_muted)
                                    .child("Off: the app opens on the tab that was active when it closed."),
                            ),
                    )
                    .child(Switch::new("settings-open-home").checked(self.open_home).on_click(cx.listener(
                        |this, on: &bool, _, cx| {
                            this.open_home = *on;
                            set_open_home(&this.store, *on, cx);
                            cx.notify();
                        },
                    ))),
            )
    }
}
