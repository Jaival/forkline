//! Inline review comments not sent yet, per pull request, for the session.
//! Each account's `Store` has its own: issue ids are GitHub's, so two
//! accounts can cache the same pull request.
//!
//! Memory only (no database): they outlive an item switch and a closed tab,
//! not the app. The Files tab writes them, the `R` / `A` review takes them,
//! queue rows mark PRs that have some, and quit or closing a PR tab warns.
//! New commits on the PR leave them where they are.
//!
//! It also keeps the text of a cancelled comment until its reply field is on
//! show again.

use std::collections::HashMap;

use fl_types::{Action, DraftReviewComment, IssueId};
use gpui_kit::component::input::TextareaState;
use gpui_kit::{App, Context, Entity, Window};

/// A reply field, by what it answers.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// An issue or pull request.
    Item(IssueId),
    /// A review thread.
    Thread(i64),
}

#[derive(Default)]
pub struct Drafts {
    by_pr: HashMap<IssueId, Vec<DraftReviewComment>>,
    /// The texts of cancelled comments, until the user changes, sends or
    /// closes the field: another item can come on show before that.
    texts: HashMap<Field, String>,
}

impl Drafts {
    /// The drafts of `pr`, in the order written.
    pub fn of(&self, pr: IssueId) -> &[DraftReviewComment] {
        self.by_pr.get(&pr).map_or(&[], Vec::as_slice)
    }

    pub fn count(&self, pr: IssueId) -> usize {
        self.of(pr).len()
    }

    /// `(pull requests, drafts)` with drafts, for the quit warning.
    pub fn totals(&self) -> (usize, usize) {
        (self.by_pr.len(), self.by_pr.values().map(Vec::len).sum())
    }

    /// `(pr_id, draft_count)` for every PR with unsent drafts, sorted by id.
    pub fn prs(&self) -> Vec<(IssueId, usize)> {
        let mut out: Vec<_> = self.by_pr.iter().map(|(&id, v)| (id, v.len())).collect();
        out.sort_by_key(|&(id, _)| id);
        out
    }

    pub fn push(&mut self, pr: IssueId, draft: DraftReviewComment, cx: &mut Context<Self>) {
        self.by_pr.entry(pr).or_default().push(draft);
        cx.notify();
    }

    pub fn remove(&mut self, pr: IssueId, ix: usize, cx: &mut Context<Self>) {
        let Some(drafts) = self.by_pr.get_mut(&pr) else { return };
        if ix < drafts.len() {
            drafts.remove(ix);
            if drafts.is_empty() {
                self.by_pr.remove(&pr);
            }
            cx.notify();
        }
    }

    /// All drafts of `pr`, handed to a review that is being sent.
    pub fn take(&mut self, pr: IssueId, cx: &mut Context<Self>) -> Vec<DraftReviewComment> {
        let drafts = self.by_pr.remove(&pr).unwrap_or_default();
        if !drafts.is_empty() {
            cx.notify();
        }
        drafts
    }

    /// Put back drafts of a review the queue rejected, before any new ones.
    pub fn restore(&mut self, pr: IssueId, mut drafts: Vec<DraftReviewComment>, cx: &mut Context<Self>) {
        if drafts.is_empty() {
            return;
        }
        let newer = self.by_pr.remove(&pr).unwrap_or_default();
        drafts.extend(newer);
        self.by_pr.insert(pr, drafts);
        cx.notify();
    }

    /// Take back what the user wrote in `actions`, which were cancelled. A
    /// text that waits for the same field already stays.
    pub fn take_back(&mut self, actions: Vec<Action>, cx: &mut Context<Self>) {
        for action in actions {
            let (field, text) = match action {
                Action::Comment { issue_id, body_md } => (Field::Item(issue_id), body_md),
                Action::ReplyThread { thread_id, body_md } => (Field::Thread(thread_id), body_md),
                Action::SubmitReview { pr_id, body_md, comments, .. } => {
                    self.restore(pr_id, comments, cx);
                    (Field::Item(pr_id), body_md)
                }
                _ => continue,
            };
            if !text.is_empty() {
                self.texts.entry(field).or_insert(text);
                cx.notify();
            }
        }
    }

    /// Whether a cancelled text waits for `field`.
    pub fn has_text(&self, field: Field) -> bool {
        self.texts.contains_key(&field)
    }

    /// `field` is the user's again: its cancelled text does not come back.
    pub fn forget_text(&mut self, field: Field) {
        self.texts.remove(&field);
    }
}

/// Put the cancelled text for `field` into its box, unless something is
/// written there. The text is dropped then.
pub fn fill(drafts: &Entity<Drafts>, field: Field, input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) {
    let Some(text) = drafts.read(cx).texts.get(&field) else { return };
    let written = input.read(cx).value();
    if written.trim().is_empty() {
        let text = text.clone();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
    } else if *written != **text {
        drafts.update(cx, |d, _| d.forget_text(field));
    }
}

/// The warning text for `(prs, drafts)` unsent drafts.
pub fn warning(prs: usize, drafts: usize) -> String {
    let comments = if drafts == 1 { "1 inline comment".to_owned() } else { format!("{drafts} inline comments") };
    match prs {
        1 => format!("{comments} not sent yet"),
        n => format!("{comments} on {n} pull requests not sent yet"),
    }
}
