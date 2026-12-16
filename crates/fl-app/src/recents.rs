//! The `Ctrl+Tab` recent-item switcher: jump between recent views and pull
//! requests without a tab strip. PRs with unsent inline review drafts stay
//! visible and carry an amber draft badge.

use fl_db::queries::issue::TabLabel;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement,
    KeyBinding, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, actions, div, px,
};

use crate::icons::{ListIcons, Mark};
use crate::motion::hover_bg;
use crate::theme::{ActivePalette as _, RADIUS, RADIUS_LG, RADIUS_SM, TextScale as _, scaled};
use crate::view_ref::ViewRef;

actions!(recents, [Next, Prev, Confirm, Dismiss]);

const CONTEXT: &str = "Recents";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-tab", Next, Some(CONTEXT)),
        KeyBinding::new("down", Next, Some(CONTEXT)),
        KeyBinding::new("j", Next, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", Prev, Some(CONTEXT)),
        KeyBinding::new("up", Prev, Some(CONTEXT)),
        KeyBinding::new("k", Prev, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
    ]);
}

#[derive(Clone)]
pub struct RecentItem {
    pub view_ref: ViewRef,
    pub title: SharedString,
    pub subtitle: Option<SharedString>,
    pub item: Option<TabLabel>,
    pub drafts: usize,
    pub current: bool,
}

pub enum RecentsEvent {
    Dismiss,
    Open(ViewRef),
}

impl EventEmitter<RecentsEvent> for Recents {}

pub struct Recents {
    items: Vec<RecentItem>,
    selected: usize,
    focus: FocusHandle,
}

impl Recents {
    /// Build the switcher for `items` (MRU order, index 0 = current view).
    /// `step_back`: `Ctrl+Shift+Tab` starts at the last item; `Ctrl+Tab` starts
    /// at the previous item (index 1, or 0 if only one item exists).
    pub fn new(items: Vec<RecentItem>, step_back: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let selected = if items.len() <= 1 {
            0
        } else if step_back {
            items.len() - 1
        } else {
            1
        };
        Self { items, selected, focus }
    }

    #[cfg(test)]
    pub(crate) fn selected_ref(&self) -> Option<&ViewRef> {
        self.items.get(self.selected).map(|i| &i.view_ref)
    }

    #[cfg(test)]
    pub(crate) fn items(&self) -> &[RecentItem] {
        &self.items
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let len = self.items.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        cx.notify();
    }

    fn on_next(&mut self, _: &Next, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }

    fn on_prev(&mut self, _: &Prev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.items.get(self.selected) {
            cx.emit(RecentsEvent::Open(item.view_ref.clone()));
        } else {
            cx.emit(RecentsEvent::Dismiss);
        }
    }

    fn on_dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(RecentsEvent::Dismiss);
    }
}

impl Focusable for Recents {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn kbd(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = *cx.palette();
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(RADIUS_SM)
        .border_1()
        .border_color(theme.border)
        .text_small()
        .text_color(theme.text_muted)
        .child(text.into())
        .into_any_element()
}

impl Render for Recents {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let list_icons = ListIcons::get(cx);
        let rows = self.items.iter().enumerate().map(|(ix, entry)| {
            let selected = ix == self.selected;
            let is_pr = matches!(entry.view_ref, ViewRef::Pr { .. });
            let (icon, color) = match &entry.item {
                Some(item) => {
                    let mark = Mark::new(is_pr, item.state, item.draft);
                    (mark.icon(list_icons), mark.color(&p).fg)
                }
                None => (Icon::new(entry.view_ref.icon()), if selected { p.accent_text } else { p.text_muted }),
            };
            let drafts_badge = (entry.drafts > 0).then(|| {
                let s = if entry.drafts == 1 { "" } else { "s" };
                div()
                    .id(("recent-drafts", ix))
                    .test_support()
                    .flex_none()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(RADIUS_SM)
                    .bg(p.pending.fill)
                    .text_color(p.pending.on_fill)
                    .text_label()
                    .child(format!("{} draft{s}", entry.drafts))
            });
            let view_ref = entry.view_ref.clone();
            let base_bg = if selected { p.selected } else { p.control };
            let row = h_flex()
                .id(("recent-item", ix))
                .test_support()
                .h(scaled(38.))
                .px(px(10.))
                .gap(px(10.))
                .items_center()
                .rounded(RADIUS)
                .border_2()
                .border_color(if selected { p.accent } else { p.control.opacity(0.) })
                .cursor_pointer()
                .child(icon.with_size(px(15.)).flex_none().text_color(color))
                .when_some(entry.item.as_ref(), |d, item| d.child(crate::repo_color::dot(&item.repo, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if selected { p.text_strong } else { p.text })
                        .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .child(entry.title.clone()),
                )
                .when_some(entry.subtitle.clone(), |d, sub| {
                    d.child(div().flex_none().max_w(px(160.)).truncate().text_small().text_color(p.text_muted).child(sub))
                })
                .children(drafts_badge)
                .when(entry.current && entry.drafts == 0, |d| {
                    d.child(div().flex_none().text_label().text_color(p.text_faint).child("Current"))
                })
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(RecentsEvent::Open(view_ref.clone()));
                }));
            hover_bg(row, base_bg, (!selected).then_some(p.raised))
        });

        v_flex()
            .id("recents")
            .test_support()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_confirm))
            .on_action(cx.listener(Self::on_dismiss))
            .w(px(520.))
            .overflow_hidden()
            .rounded(RADIUS_LG)
            .border_1()
            .border_color(p.border)
            .bg(p.control)
            .text_color(p.text)
            .text_body()
            .shadow_lg()
            .child(
                h_flex()
                    .px(px(14.))
                    .py(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex_1()
                            .text_label()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_muted)
                            .child("Recent items"),
                    )
                    .child(kbd("Ctrl+Tab", cx)),
            )
            .child(
                v_flex()
                    .id("recents-list")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .p(px(6.))
                    .gap(px(2.))
                    .children(rows),
            )
            .child(
                h_flex()
                    .px(px(12.))
                    .py(px(6.))
                    .gap(px(8.))
                    .items_center()
                    .border_t_1()
                    .border_color(p.border)
                    .text_small()
                    .text_color(p.text_muted)
                    .child(div().flex_1().child("Enter to switch"))
                    .child(kbd("↑ ↓", cx))
                    .child(kbd("Esc", cx)),
            )
    }
}
