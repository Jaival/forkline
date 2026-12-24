//! The reply box. On an open pull request it is also the review composer:
//! Comment, Approve, Request changes.

use fl_types::{Action, ReviewEvent};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, TestSupportExt as _, Window,
    div, px,
};

use super::ReadingPane;
use super::action_bar::{CancelReply, Reply};
use crate::theme::{ActivePalette as _, TextScale as _};

impl ReadingPane {
    /// Open the reply box under the item and focus it.
    pub(crate) fn reply(&mut self, _: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.detail.is_none() {
            return;
        }
        let state = match &self.shown.reply {
            Some(state) => state.clone(),
            None => {
                let state = super::text_box("Reply", 3, 12, window, cx);
                let subscription = cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| {
                    match ev {
                        InputEvent::PressEnter { secondary: true, .. } => this.send_reply(window, cx),
                        // Request changes needs text.
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                });
                self.shown.reply = Some(state.clone());
                self.shown._reply_subscription = Some(subscription);
                state
            }
        };
        self.shown.return_focus.save(window, cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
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
        self.shown.reply = None;
        self.shown._reply_subscription = None;
        self.shown.return_focus.restore(Some(&self.focus), window, cx);
        cx.notify();
    }

    /// The reply box, when open. On an open pull request it also submits a
    /// review.
    pub(super) fn reply_box(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.shown.reply.as_ref()?;
        let review = self.open_pr().is_some();
        let drafts = if review { self.draft_count(cx) } else { 0 };
        let empty = self.reply_body(cx).is_none_or(|b| b.is_empty()) && drafts == 0;
        let p = *cx.palette();
        Some(
            v_flex()
                .flex_none()
                .key_context("Reply")
                .on_action(cx.listener(Self::cancel_reply))
                .p(px(8.))
                .gap(px(6.))
                .border_t_1()
                .border_color(p.border)
                .child(Textarea::new(state))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .text_small()
                        .text_color(p.text_muted)
                        .child("Ctrl+Enter to send, Esc to cancel")
                        .when(drafts > 0, |d| {
                            let s = if drafts == 1 { "" } else { "s" };
                            d.child(
                                div()
                                    .id("review-drafts")
                                    .test_support()
                                    .text_color(p.text)
                                    .child(format!("{drafts} inline comment{s} go with it")),
                            )
                        })
                        .child(div().flex_1())
                        .when(review, |d| {
                            d.child(
                                Button::new("review-request-changes")
                                    .small()
                                    .ghost()
                                    .label("Request changes")
                                    .disabled(empty)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_review(ReviewEvent::RequestChanges, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("review-approve")
                                    .small()
                                    .ghost()
                                    .label("Approve")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_review(ReviewEvent::Approve, window, cx)
                                    })),
                            )
                        })
                        .child(
                            Button::new("reply-send")
                                .small()
                                .primary()
                                .label("Comment")
                                .on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx))),
                        ),
                )
                .into_any_element(),
        )
    }
}
