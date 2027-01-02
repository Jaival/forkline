//! The bar at the bottom of the reading pane: reply, Merge and Approve. A
//! reply is written in it; on an open pull request that is also the review
//! composer: Comment, Approve, Request changes.

use fl_types::{Action, ReviewEvent};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, px,
};

use super::action_bar::{Approve, CancelReply, Reply};
use super::{PaneTab, ReadingPane};
use crate::drafts::{self, Field};
use crate::parts::{Floating as _, composer};
use crate::theme::{ActivePalette as _, RADIUS_MD, TextScale as _, scaled};

/// The bar at the default font size, and its gap to the edges of the sheet.
const BAR_WIDTH: f32 = 720.;
const BAR_HEIGHT: f32 = 47.;
const BAR_MARGIN: f32 = 16.;
/// The reply field is never narrower; the buttons wrap under it instead.
const ASK_MIN: f32 = 96.;
/// The viewer's picture.
const AVATAR: f32 = 26.;

impl ReadingPane {
    /// Open the reply box under the item and focus it.
    pub(crate) fn reply(&mut self, _: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.reply_field() else { return };
        let state = self.reply_box(field, window, cx);
        self.shown.return_focus.save(window, cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// The reply box, opened with the text of `field` if it is not.
    fn reply_box(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some(state) = &self.shown.reply {
            return state.clone();
        }
        let state = super::text_box("Reply", 3, 12, window, cx);
        let drafts = self.store.read(cx).drafts().clone();
        drafts::fill(&drafts, field, &state, window, cx);
        let events = cx.subscribe_in(&state, window, |this, state, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::PressEnter { secondary: true, .. } => this.send_reply(window, cx),
                InputEvent::Change => {
                    let text = state.read(cx).value();
                    this.keep_text(&text, cx);
                    // Request changes needs text.
                    cx.notify();
                }
                _ => {}
            }
        });
        let input = state.clone();
        let text = cx.observe_in(&drafts, window, move |this, drafts, window, cx| {
            if !drafts::fill(&drafts, field, &input, window, cx) {
                this.shown.reply = None;
                this.shown._reply_subscription = None;
            }
        });
        self.shown.reply = Some(state.clone());
        self.shown._reply_subscription = Some(Subscription::join(events, text));
        state
    }

    /// The reply field opens with the text that waits for the item. It does
    /// not take the focus.
    pub(super) fn show_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.reply_field() else { return };
        if self.store.read(cx).drafts().read(cx).has_text(field) {
            self.reply_box(field, window, cx);
        }
    }

    /// Another item can come on show before `text` is sent.
    fn keep_text(&self, text: &str, cx: &mut Context<Self>) {
        if let Some(field) = self.reply_field() {
            self.store.read(cx).drafts().clone().update(cx, |d, cx| d.keep_text(field, text, cx));
        }
    }

    fn reply_field(&self) -> Option<Field> {
        Some(Field::Item(self.shown.detail.as_ref()?.row().id))
    }

    /// The text in the reply box, trimmed.
    fn reply_body(&self, cx: &Context<Self>) -> Option<String> {
        Some(self.shown.reply.as_ref()?.read(cx).value().trim().to_owned())
    }

    /// `Ctrl+Enter` / Comment: a comment on the item. On an open PR with
    /// inline drafts it is a `COMMENT` review that carries them.
    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(body_md), Some(detail)) = (self.reply_body(cx), &self.shown.detail) else { return };
        let issue_id = detail.row().id;
        if let Some(pr_id) = self.open_pr().filter(|_| self.draft_count(cx) > 0) {
            self.close_reply(window, cx);
            self.submit_review(pr_id, ReviewEvent::Comment, body_md, cx);
            return;
        }
        if body_md.is_empty() {
            return;
        }
        self.close_reply(window, cx);
        self.enqueue(Action::Comment { issue_id, body_md }, cx);
    }

    /// Approve or Request changes from the composer, with its text as the
    /// review body and the inline drafts. GitHub rejects Request changes with
    /// neither.
    pub(super) fn send_review(&mut self, event: ReviewEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(body_md), Some(pr_id)) = (self.reply_body(cx), self.open_pr()) else { return };
        if body_md.is_empty() && event != ReviewEvent::Approve && self.draft_count(cx) == 0 {
            return;
        }
        self.close_reply(window, cx);
        self.submit_review(pr_id, event, body_md, cx);
    }

    pub(crate) fn cancel_reply(&mut self, _: &CancelReply, window: &mut Window, cx: &mut Context<Self>) {
        self.close_reply(window, cx);
    }

    /// Drop the reply box and give focus back to where `R` was pressed.
    fn close_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_text("", cx);
        self.shown.reply = None;
        self.shown._reply_subscription = None;
        self.shown.return_focus.restore(Some(&self.focus), window, cx);
        cx.notify();
    }

    /// The box at the bottom: the reply field, Merge and Approve; while a
    /// reply is written, its text and what to send it as.
    pub(super) fn reply_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let detail = self.shown.detail.as_ref();
        let notice = self.shown.notice.clone();
        if detail.is_none() && notice.is_none() {
            return None;
        }
        let p = cx.palette();
        let composer = self.composer(cx);
        let writing = composer.is_some();
        // While a reply is written, only what waits for an answer. A merge
        // that waits for its confirm needs the whole bar in a narrow pane.
        let confirm = self.shown.merge_confirm.is_some();
        let idle = !writing && !confirm;
        let merge = if idle || confirm { self.merge_element(cx) } else { None };
        let approve = if idle || self.approval.is_some() { self.approve_element(cx) } else { None };
        let actions = idle || merge.is_some() || approve.is_some();
        let bar = v_flex()
            .id("reply-bar")
            .test_support()
            .occlude()
            .w_full()
            .max_w(scaled(BAR_WIDTH))
            .floating(p)
            .when_some(notice, |d, notice| {
                d.child(div().px(px(14.)).pt(px(8.)).text_small().text_color(p.closed.fg).child(notice))
            })
            .children(composer)
            .when_some(detail.filter(|_| actions), |d, detail| {
                d.child(
                    h_flex()
                        .min_h(scaled(BAR_HEIGHT))
                        .flex_wrap()
                        .justify_end()
                        .py(px(6.))
                        .pl(px(12.))
                        .pr(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .text_secondary()
                        .when(idle, |d| d.child(self.ask(&detail.row().author, cx)))
                        .children(merge)
                        .children(approve),
                )
            });
        // Over the end of the thread, which keeps room for it. A reply can
        // grow, and a diff has no such room: there the bar takes its own.
        let over = self.shown.tab != PaneTab::Files && !writing;
        Some(
            div()
                .px(px(BAR_MARGIN))
                .pb(px(BAR_MARGIN))
                .map(|d| if over { d.absolute().left_0().right_0().bottom_0() } else { d.flex_none().pt(px(8.)) })
                .child(bar)
                .into_any_element(),
        )
    }

    /// The closed reply field: a click opens it.
    fn ask(&self, author: &str, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let hover = p.text;
        let viewer = self.shown.seen.as_ref().and_then(|seen| seen.viewer.as_deref());
        h_flex()
            .id("action-reply")
            .test_support()
            .flex_1()
            .min_w(scaled(ASK_MIN))
            .h(scaled(31.))
            .gap(px(12.))
            .items_center()
            .cursor_text()
            .text_color(p.text_muted)
            .hover(move |s| s.text_color(hover))
            .on_click(cx.listener(|this, _, window, cx| this.reply(&Reply, window, cx)))
            .children(viewer.map(|login| fl_ui::avatar(login, AVATAR, p.avatar(login))))
            .child(div().min_w_0().truncate().child(format!("Reply to {author}")))
            .child(div().flex_none().text_label().text_color(p.text_faint).child("R"))
            .into_any_element()
    }

    /// Approve; Undo while it can be taken back.
    fn approve_element(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = cx.palette();
        if self.approval.is_some() {
            return Some(
                h_flex()
                    .flex_none()
                    .gap(px(5.))
                    .items_center()
                    .text_color(p.open.fg)
                    .child(Icon::new(IconName::Check).with_size(px(14.)))
                    .child("Approved")
                    .child(
                        Button::new("action-approve-undo")
                            .small()
                            .ghost()
                            .label("Undo")
                            .on_click(cx.listener(|this, _, _, cx| this.undo_approval(cx))),
                    )
                    .into_any_element(),
            );
        }
        self.open_pr().filter(|_| !self.is_own())?;
        Some(
            Button::new("action-approve")
                .primary()
                .h(scaled(31.))
                .rounded(RADIUS_MD)
                .icon(IconName::Check)
                .label("Approve")
                .child(div().text_label().opacity(0.72).child("A"))
                .on_click(cx.listener(|this, _, window, cx| this.approve(&Approve, window, cx)))
                .into_any_element(),
        )
    }

    /// The reply being written, if any. On an open pull request it can also be
    /// sent as a review.
    fn composer(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.shown.reply.as_ref()?;
        let review = self.open_pr().is_some();
        let drafts = if review { self.draft_count(cx) } else { 0 };
        let empty = self.reply_body(cx).is_none_or(|b| b.is_empty()) && drafts == 0;
        let buttons = h_flex()
            .flex_none()
            .gap(px(8.))
            .when(drafts > 0, |d| {
                let s = if drafts == 1 { "" } else { "s" };
                d.child(
                    div()
                        .id("review-drafts")
                        .test_support()
                        .text_color(cx.palette().text)
                        .child(format!("{drafts} inline comment{s} go with it")),
                )
            })
            .when(review && !self.is_own(), |d| {
                d.child(
                    Button::new("review-request-changes")
                        .small()
                        .ghost()
                        .label("Request changes")
                        .disabled(empty)
                        .on_click(cx.listener(|this, _, window, cx| this.send_review(ReviewEvent::RequestChanges, window, cx))),
                )
                .child(
                    Button::new("review-approve")
                        .small()
                        .ghost()
                        .label("Approve")
                        .on_click(cx.listener(|this, _, window, cx| this.send_review(ReviewEvent::Approve, window, cx))),
                )
            })
            .child(
                Button::new("reply-send")
                    .small()
                    .primary()
                    .label("Comment")
                    .on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx))),
            );
        Some(
            composer(state, "Ctrl+Enter to send, Esc to cancel", buttons, cx.palette())
                .flex_none()
                .on_action(cx.listener(Self::cancel_reply))
                .p(px(8.))
                .into_any_element(),
        )
    }
}
