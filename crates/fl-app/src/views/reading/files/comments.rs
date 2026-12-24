//! Comments of the Files tab: the review threads in the rail, the drafts and
//! the boxes to write them in.

use fl_types::{Action, DraftReviewComment};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{DiffAnnotation, DiffDecoration, DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::component::input::{InputEvent, Textarea};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, px,
};

use super::super::action_bar::CancelReply;
use super::FilesTab;
use crate::motion::hover_bg;
use crate::parts::{DOT, dot};
use crate::theme::{ActivePalette as _, RADIUS, TextScale as _};

const RAIL_WIDTH: f32 = 240.;

impl FilesTab {
    /// Open the reply box of thread `id` and focus it.
    pub(super) fn open_reply(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let state = match &self.reply {
            Some((open, state)) if *open == id => state.clone(),
            _ => {
                let state = super::super::text_box("Reply", 2, 8, window, cx);
                let subscription = cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PressEnter { secondary: true, .. } => this.send_reply(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                });
                self.reply = Some((id, state.clone()));
                self._reply_subscription = Some(subscription);
                state
            }
        };
        self.return_focus.save(window, cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((thread_id, state)) = &self.reply else { return };
        let body_md = state.read(cx).value().trim().to_owned();
        if body_md.is_empty() {
            return;
        }
        let thread_id = *thread_id;
        self.close_reply(window, cx);
        self.enqueue(Action::ReplyThread { thread_id, body_md }, cx);
    }

    pub(super) fn cancel_reply(&mut self, _: &CancelReply, window: &mut Window, cx: &mut Context<Self>) {
        self.close_reply(window, cx);
    }

    pub(super) fn close_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reply = None;
        self._reply_subscription = None;
        self.return_focus.restore(None, window, cx);
        cx.notify();
    }

    /// Open the inline comment box for `range` and focus it. A box already
    /// open moves to the new range and keeps its text.
    pub(super) fn open_composer(&mut self, range: DiffLineRange, window: &mut Window, cx: &mut Context<Self>) {
        let state = match self.composer.take() {
            Some((_, state)) => state,
            None => {
                let state = super::super::text_box("Leave a comment", 2, 10, window, cx);
                self._composer_subscription =
                    Some(cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| match ev {
                        InputEvent::PressEnter { secondary: true, .. } => this.add_draft(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }));
                state
            }
        };
        self.composer = Some((range, state.clone()));
        self.return_focus.save(window, cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Toolbar Comment: open the box for the selected lines.
    pub(super) fn comment_on_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.diff.as_ref().and_then(|d| d.read(cx).selected_lines()) else { return };
        self.open_composer(range, window, cx);
    }

    /// Keep the open box as a draft for the review.
    pub(super) fn add_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((range, state)) = &self.composer else { return };
        let body_md = state.read(cx).value().trim().to_owned();
        if body_md.is_empty() {
            return;
        }
        let (pr, draft) = (self.pr_id, draft_for(range, body_md));
        self.store.read(cx).drafts().clone().update(cx, |d, cx| d.push(pr, draft, cx));
        self.close_composer(window, cx);
    }

    pub(super) fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer = None;
        self._composer_subscription = None;
        self.return_focus.restore(None, window, cx);
        cx.notify();
    }

    pub(super) fn remove_draft(&mut self, ix: usize, cx: &mut Context<Self>) {
        let pr = self.pr_id;
        self.store.read(cx).drafts().clone().update(cx, |d, cx| d.remove(pr, ix, cx));
    }

    /// The drafts of this PR, in the order written.
    pub(super) fn drafts<'a>(&self, cx: &'a App) -> &'a [DraftReviewComment] {
        self.store.read(cx).drafts().clone().read(cx).of(self.pr_id)
    }

    /// Draft cards and the open box, under their lines.
    pub(super) fn annotations(&self, cx: &App) -> Vec<DiffAnnotation> {
        let drafts = self.drafts(cx).iter().enumerate().map(|(ix, d)| {
            let side = match d.side {
                fl_types::DiffSide::Left => DiffSide::Original,
                fl_types::DiffSide::Right => DiffSide::Modified,
            };
            DiffAnnotation::line(("draft", ix), DiffLinePosition::new(d.path.clone(), side, d.line as usize))
        });
        let composer = self.composer.as_ref().map(|(range, _)| {
            let (side, line) = end_of(range);
            DiffAnnotation::line("draft-composer", DiffLinePosition::new(range.path().clone(), side, line))
        });
        drafts.chain(composer).collect()
    }

    /// Resolve an open thread, unresolve a resolved one.
    pub(super) fn toggle_resolved(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.iter().find(|t| t.id == id) else { return };
        let resolved = !thread.is_resolved;
        self.enqueue(Action::ResolveThread { thread_id: id, resolved }, cx);
    }

    /// Scroll to thread `id` and select its lines.
    pub(super) fn show_thread(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.iter().find(|t| t.id == id) else { return };
        let path = SharedString::from(thread.path.clone());
        let Some(file) = self.files.iter().position(|f| *f.path() == path) else { return };
        // An outdated thread has no line: its file has to do.
        let Some(line) = thread.line else { return self.select(file, cx) };
        let side = match thread.side {
            fl_types::DiffSide::Left => DiffSide::Original,
            fl_types::DiffSide::Right => DiffSide::Modified,
        };
        let start = thread.start_line.unwrap_or(line).min(line) as usize;
        self.select(file, cx);
        if let Some(diff) = &self.diff {
            diff.update(cx, |diff, cx| {
                diff.scroll_to_line(DiffLinePosition::new(path.clone(), side, line as usize), cx);
                diff.set_selected_lines(Some(DiffLineRange::new(path, side, start, line as usize)), cx);
            });
        }
        cx.notify();
    }

    pub(super) fn rail(&self, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.palette();
        let open = self.threads.iter().filter(|t| !t.is_resolved).count();
        let cards = self.threads.iter().enumerate().map(|(ix, t)| {
            let place = match t.line {
                Some(line) => format!("{}:{line}", t.path.rsplit('/').next().unwrap_or(&t.path)),
                None => format!("{} (outdated)", t.path.rsplit('/').next().unwrap_or(&t.path)),
            };
            // A resolved thread shows its first comment only, as on GitHub.
            let shown = if t.is_resolved { 1 } else { t.comments.len() };
            let comments = t.comments.iter().take(shown).map(|c| {
                let body: String = c.body_md.as_deref().unwrap_or("").chars().take(280).collect();
                div()
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .child(div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(c.author.clone()))
                            // Local rows have negative ids until GitHub confirms them.
                            .when(c.id < 0, |d| d.child(div().text_color(theme.text_muted).child("sending"))),
                    )
                    .child(div().text_color(theme.text).child(body))
            });
            let (id, resolved) = (t.id, t.is_resolved);
            let reply = self.reply.as_ref().filter(|(open, _)| *open == id).map(|(_, state)| state.clone());
            let actions = h_flex()
                .px(px(4.))
                .pb(px(4.))
                .gap(px(2.))
                .when(!resolved && reply.is_none(), |d| {
                    d.child(
                        Button::new(("thread-reply", ix))
                            .xsmall()
                            .ghost()
                            .label("Reply")
                            .on_click(cx.listener(move |this, _, window, cx| this.open_reply(id, window, cx))),
                    )
                })
                .child(
                    Button::new(("thread-resolve", ix))
                        .xsmall()
                        .ghost()
                        .label(if resolved { "Unresolve" } else { "Resolve" })
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_resolved(id, cx))),
                );
            v_flex()
                .flex_none()
                .rounded(RADIUS)
                .border_1()
                .border_color(theme.border)
                .text_small()
                .child(
                    v_flex()
                        .id(("files-thread", ix))
                        .when(resolved, |d| d.opacity(0.6))
                        .when(t.line.is_some(), |d| d.cursor_pointer())
                        .on_click(cx.listener(move |this, _, _, cx| this.show_thread(id, cx)))
                        .map(|d| hover_bg(d, theme.raised.opacity(0.), t.line.map(|_| theme.raised)))
                        .child(
                            h_flex()
                                .px(px(8.))
                                .py(px(4.))
                                .gap(px(6.))
                                .border_b_1()
                                .border_color(theme.border)
                                .bg(theme.raised)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .child(place),
                                )
                                .when(t.pending, |d| d.child(div().text_color(theme.text_muted).child("syncing")))
                                .when(resolved, |d| d.child(div().text_color(theme.text_muted).child("resolved"))),
                        )
                        .child(v_flex().px(px(8.)).py(px(6.)).gap(px(6.)).children(comments).when(
                            shown < t.comments.len(),
                            |d| {
                                let n = t.comments.len() - shown;
                                d.child(div().text_color(theme.text_muted).child(format!("{n} more replies")))
                            },
                        )),
                )
                .when_some(reply, |d, state| {
                    let empty = state.read(cx).value().trim().is_empty();
                    d.child(
                        v_flex()
                            .key_context("Reply")
                            .on_action(cx.listener(Self::cancel_reply))
                            .px(px(6.))
                            .pb(px(6.))
                            .gap(px(4.))
                            .child(Textarea::new(&state))
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .items_center()
                                    .text_color(theme.text_muted)
                                    .child("Ctrl+Enter")
                                    .child(div().flex_1())
                                    .child(
                                        Button::new("thread-reply-cancel")
                                            .xsmall()
                                            .ghost()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, window, cx| this.close_reply(window, cx))),
                                    )
                                    .child(
                                        Button::new("thread-reply-send")
                                            .xsmall()
                                            .primary()
                                            .label("Reply")
                                            .disabled(empty)
                                            .on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx))),
                                    ),
                            ),
                    )
                })
                .child(actions)
        });
        let checks = self.checks.iter().map(|c| {
            let color = match c.conclusion.as_deref() {
                Some("SUCCESS") => theme.open.fg,
                Some("FAILURE" | "TIMED_OUT" | "CANCELLED") => theme.closed.fg,
                None => theme.pending.fg,
                Some(_) => theme.text_muted,
            };
            h_flex()
                .gap(px(6.))
                .items_center()
                .text_small()
                .child(dot(DOT, color))
                .child(div().flex_1().min_w_0().truncate().child(c.name.clone()))
        });
        v_flex()
            .id("files-rail")
            .w(px(RAIL_WIDTH))
            .flex_none()
            .h_full()
            .p(px(8.))
            .gap(px(8.))
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap(px(6.))
                    .text_body()
                    .child(div().font_weight(gpui_kit::FontWeight::SEMIBOLD).child("Threads"))
                    .child(div().text_small().text_color(theme.text_muted).child(format!("{open} open"))),
            )
            .when_some(self.notice.clone(), |d, notice| {
                d.child(div().id("files-notice").test_support().text_small().text_color(theme.closed.fg).child(notice))
            })
            .when(self.threads.is_empty(), |d| {
                d.child(div().text_small().text_color(theme.text_muted).child("No review threads."))
            })
            .children(cards)
            .when(self.more_threads, |d| {
                d.child(div().text_small().text_color(theme.text_muted).child("More threads on GitHub."))
            })
            .when(!self.checks.is_empty(), |d| {
                d.child(div().pt(px(4.)).text_small().text_color(theme.text_muted).child("CHECKS")).children(checks)
            })
            .into_any_element()
    }

    /// Tint the lines that carry a review thread.
    pub(super) fn decorations(&self, cx: &App) -> Vec<DiffDecoration> {
        let tint = cx.palette().diff_thread;
        self.threads
            .iter()
            .filter(|t| !t.is_resolved)
            .filter_map(|t| {
                let line = t.line? as usize;
                let side = match t.side {
                    fl_types::DiffSide::Left => DiffSide::Original,
                    fl_types::DiffSide::Right => DiffSide::Modified,
                };
                let start = t.start_line.map_or(line, |s| (s as usize).min(line));
                Some(DiffDecoration::new(DiffLineRange::new(t.path.clone(), side, start, line)).with_background(tint))
            })
            .collect()
    }
}

/// The end line of `range` and its side: where GitHub anchors the comment.
fn end_of(range: &DiffLineRange) -> (DiffSide, usize) {
    if range.side() == range.end_side() {
        (range.side(), range.start().max(range.end()))
    } else {
        (range.end_side(), range.end())
    }
}

/// A draft for `range`. A range on one side is a multi-line comment; one
/// that crosses sides (a Unified selection over removed and added lines) is
/// sent as a comment on its last line.
pub(super) fn draft_for(range: &DiffLineRange, body_md: String) -> DraftReviewComment {
    let (side, line) = end_of(range);
    let start = range.start().min(range.end());
    let start_line = (range.side() == range.end_side() && start < line).then_some(start as u32);
    DraftReviewComment {
        path: range.path().to_string(),
        side: match side {
            DiffSide::Original => fl_types::DiffSide::Left,
            DiffSide::Modified => fl_types::DiffSide::Right,
        },
        line: line as u32,
        start_line,
        body_md,
    }
}

/// A draft card (Remove) or the open box (Add to review / Cancel).
pub(super) fn annotation_element(tab: &Entity<FilesTab>, annotation: &DiffAnnotation, cx: &mut App) -> AnyElement {
    let theme = *cx.palette();
    let weak = tab.downgrade();
    let card = v_flex()
        .mx(px(12.))
        .my(px(4.))
        .p(px(8.))
        .gap(px(4.))
        .rounded(RADIUS)
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg)
        .text_small();
    if annotation.id() == &gpui_kit::ElementId::from("draft-composer") {
        let Some((range, state)) = tab.read(cx).composer.clone() else { return div().into_any_element() };
        let empty = state.read(cx).value().trim().is_empty();
        let (_, line) = end_of(&range);
        let start = range.start().min(range.end());
        let place = if start < line { format!("Lines {start}\u{2013}{line}") } else { format!("Line {line}") };
        let (w1, w2, w3) = (weak.clone(), weak.clone(), weak);
        return card
            .key_context("Reply")
            .on_action(move |_: &CancelReply, window, cx| {
                let _ = w1.update(cx, |this, cx| this.close_composer(window, cx));
            })
            .child(Textarea::new(&state))
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .text_color(theme.text_muted)
                    .child(format!("{place} \u{b7} Ctrl+Enter adds it to the review"))
                    .child(div().flex_1())
                    .child(Button::new("draft-cancel").xsmall().ghost().label("Cancel").on_click(move |_, window, cx| {
                        let _ = w2.update(cx, |this, cx| this.close_composer(window, cx));
                    }))
                    .child(
                        Button::new("draft-add")
                            .xsmall()
                            .primary()
                            .label("Add to review")
                            .disabled(empty)
                            .on_click(move |_, window, cx| {
                                let _ = w3.update(cx, |this, cx| this.add_draft(window, cx));
                            }),
                    ),
            )
            .into_any_element();
    }
    let ix = tab.read(cx).annotations(cx).iter().position(|a| a.id() == annotation.id());
    let Some(draft) = ix.and_then(|ix| tab.read(cx).drafts(cx).get(ix)).cloned() else {
        return div().into_any_element();
    };
    let ix = ix.unwrap_or_default();
    let place = match draft.start_line {
        Some(start) => format!("Pending comment on lines {start}\u{2013}{}", draft.line),
        None => "Pending comment".to_owned(),
    };
    card.border_dashed()
        .child(
            h_flex()
                .gap(px(4.))
                .items_center()
                .text_color(theme.text_muted)
                .child(format!("{place} (sent with your review)"))
                .child(div().flex_1())
                .child(Button::new(("draft-remove", ix)).xsmall().ghost().label("Remove").on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.remove_draft(ix, cx));
                })),
        )
        .child(div().text_color(theme.text).child(draft.body_md.clone()))
        .into_any_element()
}
