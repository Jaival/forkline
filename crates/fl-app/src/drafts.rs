//! What the user wrote and did not send yet, for the session: the inline
//! review comments per pull request, and the text of each open field.
//! Each account's `Store` has its own: issue ids are GitHub's, so two
//! accounts can cache the same pull request.
//!
//! Memory only (no database): they outlive an item switch and a closed tab,
//! not the app. The Files tab writes the comments, the `R` / `A` review takes
//! them, queue rows mark PRs that have some, and quit warns. New commits on
//! the PR leave them where they are.
//!
//! A field keeps its text here with each change, and opens with it when it is
//! on show again. The text of a cancelled comment comes back the same way.

use std::collections::{HashMap, HashSet};

use fl_types::{Action, DraftReviewComment, IssueId};
use gpui_kit::component::diff::DiffLineRange;
use gpui_kit::component::input::TextareaState;
use gpui_kit::{App, Context, Entity, Window};

/// A field the user writes in, by what the text is for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// A reply to an issue or pull request.
    Item(IssueId),
    /// A reply to a review thread.
    Thread(i64),
    /// The new inline comment of a pull request, before it is a draft.
    Inline(IssueId),
}

#[derive(Default)]
pub struct Drafts {
    by_pr: HashMap<IssueId, Vec<DraftReviewComment>>,
    /// The texts of the fields, until the user sends or closes the field:
    /// another item can come on show before that. Never blank.
    texts: HashMap<Field, String>,
    /// The lines of the last `Field::Inline`, also after its text is gone.
    inline_lines: HashMap<IssueId, DiffLineRange>,
}

/// How much is not sent yet.
#[derive(Clone, Copy, Default)]
pub struct Unsent {
    pub comments: usize,
    /// The pull requests the inline comments are on.
    pub prs: usize,
    pub replies: usize,
}

impl Unsent {
    /// What the user loses if the drafts go; `None` if that is nothing.
    pub fn warning(self) -> Option<String> {
        let count = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        let mut parts = Vec::new();
        if self.comments > 0 {
            let on = if self.prs > 1 { format!(" on {} pull requests", self.prs) } else { String::new() };
            parts.push(count(self.comments, "inline comment", "inline comments") + &on);
        }
        if self.replies > 0 {
            parts.push(count(self.replies, "reply", "replies"));
        }
        (!parts.is_empty()).then(|| format!("{} not sent yet", parts.join(" and ")))
    }
}

impl std::iter::Sum for Unsent {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), |a, b| Self { comments: a.comments + b.comments, prs: a.prs + b.prs, replies: a.replies + b.replies })
    }
}

impl Drafts {
    /// The drafts of `pr`, in the order written.
    pub fn of(&self, pr: IssueId) -> &[DraftReviewComment] {
        self.by_pr.get(&pr).map_or(&[], Vec::as_slice)
    }

    pub fn count(&self, pr: IssueId) -> usize {
        self.of(pr).len()
    }

    pub fn unsent(&self) -> Unsent {
        let inline: Vec<_> = self.texts.keys().filter_map(|f| if let Field::Inline(pr) = f { Some(pr) } else { None }).collect();
        Unsent {
            comments: self.by_pr.values().map(Vec::len).sum::<usize>() + inline.len(),
            prs: self.by_pr.keys().chain(inline.iter().copied()).collect::<HashSet<_>>().len(),
            replies: self.texts.len() - inline.len(),
        }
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

    /// Take back what the user wrote in `actions`, which were cancelled. The
    /// text the field has already stays.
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

    /// Whether a text waits for `field`.
    pub fn has_text(&self, field: Field) -> bool {
        self.texts.contains_key(&field)
    }

    /// The user changed the text of `field`. Without a text it was removed,
    /// sent or closed.
    pub fn keep_text(&mut self, field: Field, text: &str, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            self.texts.remove(&field);
        } else {
            self.texts.insert(field, text.to_owned());
        }
        cx.notify();
    }

    /// `keep_text` for the new inline comment of `pr`, which is on `lines`.
    pub fn keep_inline(&mut self, pr: IssueId, lines: DiffLineRange, text: &str, cx: &mut Context<Self>) {
        self.inline_lines.insert(pr, lines);
        self.keep_text(Field::Inline(pr), text, cx);
    }

    /// The lines of the new inline comment of `pr`, if it has a text.
    pub fn inline_lines(&self, pr: IssueId) -> Option<&DiffLineRange> {
        self.inline_lines.get(&pr).filter(|_| self.has_text(Field::Inline(pr)))
    }
}

/// Put the text of `field` into its box, which has none yet or an old one: a
/// comment was cancelled, or another view of the item changed it. The user
/// goes on at its end. `false`: the text was sent or closed in another view,
/// and the box goes too.
pub fn fill(drafts: &Entity<Drafts>, field: Field, input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) -> bool {
    let written = input.read(cx).value();
    let Some(text) = drafts.read(cx).texts.get(&field).cloned() else { return written.trim().is_empty() };
    if *written != *text {
        input.update(cx, |input, cx| {
            let end = text.len();
            input.set_value(text, window, cx);
            input.set_selected_range(end..end, cx);
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{Drafts, Field, Unsent};

    #[test]
    fn the_warning_names_what_is_lost() {
        let warning = |comments, prs, replies| Unsent { comments, prs, replies }.warning();
        assert_eq!(warning(0, 0, 0), None);
        assert_eq!(warning(1, 1, 0).unwrap(), "1 inline comment not sent yet");
        assert_eq!(warning(0, 0, 2).unwrap(), "2 replies not sent yet");
        assert_eq!(warning(3, 2, 1).unwrap(), "3 inline comments on 2 pull requests and 1 reply not sent yet");
    }

    /// Issue 3 has a draft and a comment that is not one yet.
    #[test]
    fn an_unfinished_comment_counts_as_a_comment() {
        let draft = fl_types::DraftReviewComment {
            path: "a.txt".into(),
            side: fl_types::DiffSide::Right,
            line: 1,
            start_line: None,
            body_md: "x".into(),
        };
        let texts = [Field::Inline(3), Field::Inline(4), Field::Item(3), Field::Thread(3)].map(|f| (f, "x".to_owned()));
        let drafts = Drafts { by_pr: [(3, vec![draft])].into(), texts: texts.into(), ..Drafts::default() };
        let unsent = drafts.unsent();
        assert_eq!((unsent.comments, unsent.prs, unsent.replies), (3, 2, 2));
    }
}
