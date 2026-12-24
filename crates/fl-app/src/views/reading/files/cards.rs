//! How comments look in the diff. A review thread hangs off its line as a
//! branch. A resolved or outdated one is one row until it is opened. Drafts
//! and the box to write one hang the same way.

use fl_types::{ReviewThread, ReviewThreadComment};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::DiffAnnotation;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, px, relative,
};

use super::super::SHEET_PADDING;
use super::super::action_bar::CancelReply;
use super::super::conversation::{Body, byline};
use super::FilesTab;
use super::comments::{DRAFT, THREAD, end_of};
use crate::motion::hover_bg;
use crate::parts::{BRANCH_ARM, DOT, composer, dot};
use crate::theme::{ActivePalette as _, Palette, RADIUS_LG, RADIUS_MD, STEM_LINE, TextScale as _, scaled};

/// Where the branch leaves the line above, its dot, and the card beside it.
const STEM: f32 = 40.;
const DOT_CENTER: f32 = 56.;
const CARD_LEFT: f32 = 68.;
const CARD_WIDTH: f32 = 564.;
const CARD_TOP: f32 = 9.;
const CARD_BOTTOM: f32 = 11.;
const CARD_PADDING: f32 = 12.;
/// A folded thread.
const ROW_HEIGHT: f32 = 26.;
const AVATAR: f32 = 22.;
const AVATAR_GAP: f32 = 10.;
/// The kit's padding around an annotation, in rems.
const KIT_PADDING: f32 = 0.75;

impl FilesTab {
    /// What stands at `annotation`: a thread, a draft, or the box of a new one.
    pub(super) fn annotation(&self, annotation: &DiffAnnotation, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        // The branch ends beside the first thing in the card.
        let card = CARD_TOP + CARD_PADDING;
        match annotation.id() {
            ElementId::NamedInteger(name, ix) if name == THREAD => {
                let Some(thread) = self.threads.get(*ix as usize) else { return div().into_any_element() };
                let middle = match (self.folds(thread), self.is_open(thread)) {
                    (false, _) => card + AVATAR / 2.,
                    (true, true) => card + ROW_HEIGHT / 2.,
                    (true, false) => CARD_TOP + ROW_HEIGHT / 2.,
                };
                hang(self.thread(*ix as usize, false, cx), middle, thread_color(thread, p), window, p)
            }
            ElementId::NamedInteger(name, ix) if name == DRAFT => hang(self.draft(*ix as usize, cx), card + 8., p.stem, window, p),
            _ => hang(self.new_draft(cx), card + 8., p.stem, window, p),
        }
    }

    /// Above the diff: a change that failed, and the threads on files that are
    /// not in it.
    pub(super) fn strip(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = cx.palette();
        let away: Vec<usize> = (0..self.threads.len()).filter(|ix| !self.in_diff(&self.threads[*ix])).collect();
        if self.notice.is_none() && away.is_empty() && !self.more_threads {
            return None;
        }
        Some(
            v_flex()
                .id("files-strip")
                .flex_none()
                .max_h(relative(0.5))
                .overflow_y_scroll()
                .px(px(SHEET_PADDING))
                .pb(px(8.))
                .gap(px(4.))
                .text_small()
                .children(
                    self.notice
                        .clone()
                        .map(|notice| div().id("files-notice").test_support().text_color(p.closed.fg).child(notice)),
                )
                .children(away.into_iter().map(|ix| self.thread(ix, true, cx)))
                .when(self.more_threads, |d| d.child(div().text_color(p.text_muted).child("More threads on GitHub.")))
                .into_any_element(),
        )
    }

    /// Thread `ix`: a card, or one row while it is folded. `away`: its file is
    /// not in the diff, so it names it.
    fn thread(&self, ix: usize, away: bool, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let t = &self.threads[ix];
        let open = self.is_open(t);
        let head = self.folds(t).then(|| self.thread_head(ix, away, open, cx));
        if !open {
            return div().max_w(scaled(CARD_WIDTH)).children(head).into_any_element();
        }
        let id = t.id;
        let reply = self.reply.as_ref().filter(|(open, _)| *open == id).map(|(_, state)| state);
        let actions = h_flex()
            // The label starts under the text.
            .ml(px(AVATAR + AVATAR_GAP - 8.))
            .gap(px(2.))
            .when(!t.is_resolved && reply.is_none(), |d| {
                d.child(
                    Button::new(("thread-reply", ix))
                        .xsmall()
                        .ghost()
                        .text_color(p.text_muted)
                        .label("Reply")
                        .on_click(cx.listener(move |this, _, window, cx| this.open_reply(id, window, cx))),
                )
            })
            .child(
                Button::new(("thread-resolve", ix))
                    .xsmall()
                    .ghost()
                    .text_color(p.text_muted)
                    .label(if t.is_resolved { "Unresolve" } else { "Resolve" })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_resolved(id, cx))),
            )
            .when(t.pending, |d| d.child(syncing(p)));
        let reply = reply.map(|state| {
            let empty = state.read(cx).value().trim().is_empty();
            let buttons = h_flex()
                .flex_none()
                .gap(px(4.))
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
                );
            composer(state, "Ctrl+Enter to send, Esc to cancel", buttons, p)
                .on_action(cx.listener(Self::cancel_reply))
                .p(px(6.))
                .rounded(RADIUS_MD)
                .border_1()
                .border_color(p.border)
                .bg(p.bg)
        });
        card(p)
            .children(head)
            .children(t.comments.iter().map(|c| say(c, p)))
            .children(reply)
            .child(actions)
            .into_any_element()
    }

    /// The row of a thread that folds: why it does; while `open` is false also
    /// who started it and with what. A click opens and folds it.
    fn thread_head(&self, ix: usize, away: bool, open: bool, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let t = &self.threads[ix];
        let id = t.id;
        let outdated = t.is_outdated || t.line.is_none();
        let place = match t.line {
            Some(line) if away => Some(format!("{}:{line}", t.path)),
            None if away => Some(t.path.clone()),
            // Its line is not in the patch.
            Some(line) if !outdated && !self.on_line(t) => Some(format!("Line {line}")),
            _ => None,
        };
        let why = [place, t.is_resolved.then(|| "Resolved".to_owned()), outdated.then(|| "Outdated".to_owned())];
        let replies = t.comments.len().saturating_sub(1);
        let row = h_flex()
            .id(("files-thread", ix))
            .test_support()
            .h(scaled(ROW_HEIGHT))
            .px(px(8.))
            .gap(px(7.))
            .rounded(RADIUS_MD)
            .text_small()
            .text_color(p.text_muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(id, cx)))
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).with_size(px(12.)))
            .when(away, |d| d.child(dot(DOT, thread_color(t, p))))
            .child(div().flex_none().max_w_1_2().truncate().child(why.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ")))
            .when_some(t.comments.first().filter(|_| !open), |d, first| {
                let text = first.body_md.as_deref().unwrap_or("").lines().next().unwrap_or("").to_owned();
                d.child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(p.text_read).child(first.author.clone()))
                    .child(div().flex_1().min_w_0().truncate().child(text))
            })
            .when(!open && replies > 0, |d| {
                d.child(div().flex_none().child(if replies == 1 { "1 reply".to_owned() } else { format!("{replies} replies") }))
            })
            .when(!open && t.pending, |d| d.child(syncing(p)));
        hover_bg(row, p.hover.opacity(0.), Some(p.hover)).into_any_element()
    }

    /// Draft `ix`: it goes with the review.
    fn draft(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some(draft) = self.drafts(cx).get(ix) else { return div().into_any_element() };
        let place = match draft.start_line {
            Some(start) => format!("Pending comment on lines {start}\u{2013}{}", draft.line),
            None => "Pending comment".to_owned(),
        };
        card(p)
            .border_dashed()
            .border_color(p.border_strong)
            .child(
                h_flex()
                    .gap(px(4.))
                    .text_small()
                    .text_color(p.text_muted)
                    .child(div().flex_1().min_w_0().truncate().child(format!("{place} (sent with your review)")))
                    .child(
                        Button::new(("draft-remove", ix))
                            .xsmall()
                            .ghost()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_draft(ix, cx))),
                    ),
            )
            .child(div().text_color(p.text_body).child(draft.body_md.clone()))
            .into_any_element()
    }

    /// The box of a new draft.
    fn new_draft(&self, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let Some((range, state)) = &self.composer else { return div().into_any_element() };
        let empty = state.read(cx).value().trim().is_empty();
        let (_, line) = end_of(range);
        let start = range.start().min(range.end());
        let place = if start < line { format!("Lines {start}\u{2013}{line}") } else { format!("Line {line}") };
        let buttons = h_flex()
            .flex_none()
            .gap(px(4.))
            .child(
                Button::new("draft-cancel")
                    .xsmall()
                    .ghost()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.close_composer(window, cx))),
            )
            .child(
                Button::new("draft-add")
                    .xsmall()
                    .primary()
                    .label("Add to review")
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, window, cx| this.add_draft(window, cx))),
            );
        card(p)
            .child(
                composer(state, format!("{place} \u{b7} Ctrl+Enter adds it to the review"), buttons, p)
                    .on_action(cx.listener(|this, _: &CancelReply, window, cx| this.close_composer(window, cx))),
            )
            .into_any_element()
    }
}

fn thread_color(t: &ReviewThread, p: &Palette) -> Hsla {
    if t.is_resolved { p.stem } else { p.pending.fg }
}

fn syncing(p: &Palette) -> Div {
    div().flex_none().text_color(p.text_muted).child("syncing")
}

fn card(p: &Palette) -> Div {
    v_flex()
        .w_full()
        .max_w(scaled(CARD_WIDTH))
        .p(scaled(CARD_PADDING))
        .gap(px(8.))
        .rounded(RADIUS_LG)
        .border_1()
        .border_color(p.edge)
        .bg(p.raised)
        .text_secondary()
}

/// One comment of a thread.
fn say(c: &ReviewThreadComment, p: &Palette) -> Div {
    // Local rows have negative ids until GitHub confirms them.
    let when = if c.id < 0 { "sending".to_owned() } else { crate::text::ago(fl_sync::now() - c.created_at) };
    let body = Body::new(c.body_md.as_ref(), c.body_html.as_ref());
    h_flex()
        .items_start()
        .gap(px(AVATAR_GAP))
        .child(fl_ui::avatar(&c.author, AVATAR, p.avatar(&c.author)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(byline(&c.author, None, Some(when), p))
                .children(body.map(|body| div().text_color(p.text_body).child(body.view(format!("review-comment-{}", c.id), p)))),
        )
}

/// `content` off a branch in `color`, over the kit's own padding and fill.
/// `middle`: how far down the branch ends. The kit's rows are as wide as the
/// longest line; the content stays in the pane.
fn hang(content: impl IntoElement, middle: f32, color: Hsla, window: &Window, p: &Palette) -> AnyElement {
    let bend = div()
        .absolute()
        .top_0()
        .left(px(STEM - STEM_LINE / 2.))
        .w(px(DOT_CENTER - STEM))
        .h(scaled(middle))
        .border_l_2()
        .border_b_2()
        .rounded_bl(px(BRANCH_ARM))
        .border_color(color);
    let end = dot(DOT, color).absolute().left(px(DOT_CENTER - DOT / 2.)).top(scaled(middle)).mt(px(-(DOT + STEM_LINE) / 2.));
    div()
        .m(window.rem_size() * -KIT_PADDING)
        .bg(p.bg)
        .child(
            div()
                .relative()
                .max_w(window.content_mask().bounds.size.width)
                .pt(scaled(CARD_TOP))
                .pb(scaled(CARD_BOTTOM))
                .pl(px(CARD_LEFT))
                .pr(px(16.))
                .child(bend)
                .child(end)
                .child(content),
        )
        .into_any_element()
}
