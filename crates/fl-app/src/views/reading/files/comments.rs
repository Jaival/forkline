//! Comments of the Files tab: the review threads, their reply box, and the
//! drafts. `cards` draws them.

use fl_types::{Action, DraftReviewComment, ReviewThread};
use gpui_kit::component::diff::{DiffAnnotation, DiffDecoration, DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Window};

use super::super::action_bar::CancelReply;
use super::FilesTab;
use crate::drafts::{self, Field};
use crate::theme::ActivePalette as _;

/// The names of the diff's annotation ids; the number is the index in
/// `threads` or in the drafts.
pub(super) const THREAD: &str = "thread";
pub(super) const DRAFT: &str = "draft";

impl FilesTab {
    /// Open the reply box of thread `id` and focus it.
    pub(super) fn open_reply(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.reply_box(id, window, cx);
        self.return_focus.save(window, cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// The reply box of thread `id`, opened with its text if it is not.
    fn reply_box(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some((_, state)) = self.reply.as_ref().filter(|(open, _)| *open == id) {
            return state.clone();
        }
        let state = super::super::text_box("Reply", 2, 8, window, cx);
        let (field, drafts) = (Field::Thread(id), self.store.read(cx).drafts().clone());
        drafts::fill(&drafts, field, &state, window, cx);
        let events = cx.subscribe_in(&state, window, move |this, state, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { secondary: true, .. } => this.send_reply(window, cx),
            // Another thread or item can take the place of the box before the
            // text is sent.
            InputEvent::Change => {
                let text = state.read(cx).value();
                this.store.read(cx).drafts().clone().update(cx, |d, cx| d.keep_text(field, &text, cx));
                cx.notify();
            }
            _ => {}
        });
        let input = state.clone();
        let text = cx.observe_in(&drafts, window, move |this, drafts, window, cx| {
            if !drafts::fill(&drafts, field, &input, window, cx) {
                this.reply = None;
                this._reply_subscription = None;
            }
        });
        self.reply = Some((id, state.clone()));
        self._reply_subscription = Some(Subscription::join(events, text));
        state
    }

    /// A text that waits for a thread opens the reply box of the thread, and
    /// one for a new comment the comment box; without the focus. While another
    /// reply box is open the text for a thread waits.
    pub(super) fn show_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drafts = self.store.read(cx).drafts().clone();
        if self.reply.is_none() {
            let texts = drafts.read(cx);
            if let Some(id) = self.threads.iter().map(|t| t.id).find(|id| texts.has_text(Field::Thread(*id))) {
                self.reply_box(id, window, cx);
            }
        }
        if self.composer.is_none()
            && let Some(lines) = drafts.read(cx).inline_lines(self.pr_id).cloned()
        {
            self.composer = Some((lines, self.comment_box(window, cx)));
        }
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
        if let Some((id, _)) = self.reply.take() {
            self.store.read(cx).drafts().clone().update(cx, |d, cx| d.keep_text(Field::Thread(id), "", cx));
        }
        self._reply_subscription = None;
        self.return_focus.restore(None, window, cx);
        cx.notify();
    }

    /// Open the inline comment box for `range` and focus it. A box already
    /// open moves to the new range and keeps its text.
    pub(super) fn open_composer(&mut self, range: DiffLineRange, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.comment_box(window, cx);
        self.composer = Some((range, state.clone()));
        self.keep_comment(cx);
        self.return_focus.save(window, cx);
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// The inline comment box, new with the text that waits if none is open.
    fn comment_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some((_, state)) = &self.composer {
            return state.clone();
        }
        let state = super::super::text_box("Leave a comment", 2, 10, window, cx);
        let (pr, drafts) = (self.pr_id, self.store.read(cx).drafts().clone());
        drafts::fill(&drafts, Field::Inline(pr), &state, window, cx);
        let events = cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { secondary: true, .. } => this.add_draft(window, cx),
            InputEvent::Change => {
                this.keep_comment(cx);
                cx.notify();
            }
            _ => {}
        });
        let input = state.clone();
        let text = cx.observe_in(&drafts, window, move |this, drafts, window, cx| {
            if !drafts::fill(&drafts, Field::Inline(pr), &input, window, cx) {
                this.composer = None;
                this._composer_subscription = None;
            } else if let Some(lines) = drafts.read(cx).inline_lines(pr) {
                // Another view of the pull request can move the box.
                this.composer = Some((lines.clone(), input.clone()));
            }
        });
        self._composer_subscription = Some(Subscription::join(events, text));
        state
    }

    /// Another item can come on show before the comment is a draft.
    fn keep_comment(&self, cx: &mut Context<Self>) {
        let Some((lines, state)) = &self.composer else { return };
        let (lines, text) = (lines.clone(), state.read(cx).value());
        self.store.read(cx).drafts().clone().update(cx, |d, cx| d.keep_inline(self.pr_id, lines, &text, cx));
    }

    /// The Comment button: open the box for the selected lines.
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
        self.store.read(cx).drafts().clone().update(cx, |d, cx| d.keep_text(Field::Inline(self.pr_id), "", cx));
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

    /// Whether the diff has the file `t` is on.
    pub(super) fn in_diff(&self, t: &ReviewThread) -> bool {
        self.lines.contains_key(t.path.as_str())
    }

    /// Whether the diff shows the line `t` is on.
    pub(super) fn on_line(&self, t: &ReviewThread) -> bool {
        let (Some(line), Some([left, right])) = (t.line, self.lines.get(t.path.as_str())) else { return false };
        let ranges = if t.side == fl_types::DiffSide::Left { left } else { right };
        ranges.iter().any(|r| r.contains(&line))
    }

    /// Whether `t` is one row until it is opened: it is resolved or outdated,
    /// or its line is not on show.
    pub(super) fn folds(&self, t: &ReviewThread) -> bool {
        t.is_resolved || t.is_outdated || !self.on_line(t)
    }

    pub(super) fn is_open(&self, t: &ReviewThread) -> bool {
        // A reply that is being written stays in sight.
        !self.folds(t) || self.unfolded.contains(&t.id) || self.reply.as_ref().is_some_and(|(id, _)| *id == t.id)
    }

    pub(super) fn toggle_fold(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.unfolded.remove(&id) {
            self.unfolded.insert(id);
        }
        cx.notify();
    }

    /// Threads, drafts and the open box, under their lines; a thread without a
    /// line under the header of its file.
    pub(super) fn annotations(&self, cx: &App) -> Vec<DiffAnnotation> {
        let threads = self.threads.iter().enumerate().filter(|(_, t)| self.in_diff(t)).map(|(ix, t)| match t.line {
            Some(line) if self.on_line(t) => {
                DiffAnnotation::line((THREAD, ix), DiffLinePosition::new(t.path.clone(), kit_side(t.side), line as usize))
            }
            _ => DiffAnnotation::file((THREAD, ix), t.path.clone()),
        });
        let drafts = self.drafts(cx).iter().enumerate().map(|(ix, d)| {
            DiffAnnotation::line((DRAFT, ix), DiffLinePosition::new(d.path.clone(), kit_side(d.side), d.line as usize))
        });
        let composer = self.composer.as_ref().map(|(range, _)| {
            let (side, line) = end_of(range);
            DiffAnnotation::line("draft-composer", DiffLinePosition::new(range.path().clone(), side, line))
        });
        threads.chain(drafts).chain(composer).collect()
    }

    /// Resolve an open thread, unresolve a resolved one.
    pub(super) fn toggle_resolved(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.iter().find(|t| t.id == id) else { return };
        let resolved = !thread.is_resolved;
        if resolved {
            // It folds, also when it was unfolded before.
            self.unfolded.remove(&id);
        }
        self.enqueue(Action::ResolveThread { thread_id: id, resolved }, cx);
    }

    /// Scroll to thread `id`, open it and select its lines.
    pub(super) fn show_thread(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.iter().find(|t| t.id == id) else { return };
        let path = SharedString::from(thread.path.clone());
        let Some(file) = self.files.iter().position(|f| *f.path() == path) else { return };
        let place = thread.line.filter(|_| self.on_line(thread)).map(|line| {
            (kit_side(thread.side), thread.start_line.unwrap_or(line).min(line) as usize, line as usize)
        });
        if self.folds(thread) {
            self.unfolded.insert(id);
        }
        // Its line, if it has one, is under the header.
        self.select(file, cx);
        if let (Some(diff), Some((side, start, line))) = (&self.diff, place) {
            diff.update(cx, |diff, cx| {
                diff.scroll_to_line(DiffLinePosition::new(path.clone(), side, line), cx);
                diff.set_selected_lines(Some(DiffLineRange::new(path, side, start, line)), cx);
            });
        }
    }

    /// Tint the lines that carry a review thread.
    pub(super) fn decorations(&self, cx: &App) -> Vec<DiffDecoration> {
        let tint = cx.palette().diff_thread;
        self.threads
            .iter()
            .filter(|t| !t.is_resolved)
            .filter_map(|t| {
                let line = t.line? as usize;
                let start = t.start_line.map_or(line, |s| (s as usize).min(line));
                Some(DiffDecoration::new(DiffLineRange::new(t.path.clone(), kit_side(t.side), start, line)).with_background(tint))
            })
            .collect()
    }
}

fn kit_side(side: fl_types::DiffSide) -> DiffSide {
    match side {
        fl_types::DiffSide::Left => DiffSide::Original,
        fl_types::DiffSide::Right => DiffSide::Modified,
    }
}

/// The end line of `range` and its side: where GitHub anchors the comment.
pub(super) fn end_of(range: &DiffLineRange) -> (DiffSide, usize) {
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
