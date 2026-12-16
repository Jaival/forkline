//! Action bar of the reading pane and its keys: `A` approve, `R` reply (on
//! an open pull request the box is the review composer: Comment, Approve,
//! Request changes),
//! `X` close / reopen, `E` done, `H` snooze; Merge (button only: it asks
//! for a confirm).
//!
//! `A` and the Approve button wait `UNDO_DONE` before they send; the bar shows
//! Undo in that time. Another item, a closed tab or quit sends it at once.
//!
//! Approve, reply, close / reopen and merge go through the optimistic action
//! queue (`fl-sync`). Done is local state of an Inbox notification and is
//! also sent to GitHub (`NotificationDone`); snooze is local only (GitHub has
//! no snooze). The queue hides the row until it updates or the snooze ends.

use fl_db::queries::{inbox, repo};
use fl_types::{Action, CheckState, DraftReviewComment, IssueId, IssueState, MergeMethod, ReviewEvent, Scope};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use crate::motion::DropdownMenu as _;
use gpui_kit::component::menu::{PopupMenuItem};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _,
    Window, actions, div, px,
};
use rusqlite::Connection;

use super::pickers::{EditAssignees, EditLabels};
use super::{Detail, PaneTab, ReadingPane};
use crate::motion::hover_bg;
use crate::store::Store;
use crate::theme::{ActivePalette as _, RADIUS, RADIUS_SM, TextScale as _, scaled};
use crate::views::queue::UNDO_DONE;

actions!(reading, [Approve, Reply, ToggleState, Done, Snooze, StartMerge, CancelReply]);

/// `H` snoozes for one day.
const SNOOZE_SECS: i64 = 86_400;

const METHODS: [(MergeMethod, &str); 3] = [
    (MergeMethod::Merge, "Merge commit"),
    (MergeMethod::Squash, "Squash and merge"),
    (MergeMethod::Rebase, "Rebase and merge"),
];

fn method_label(method: MergeMethod) -> &'static str {
    METHODS.iter().find(|(m, _)| *m == method).map_or("Merge", |(_, label)| label)
}

/// What the Merge button can do for the item on show.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MergeState {
    /// Not an open pull request with details: no button.
    None,
    Ready,
    /// A disabled button and the reason.
    Blocked(&'static str),
}

/// An approve that waits for Undo, with the inline drafts it took.
pub(super) struct Approval {
    /// The account it was made in, also after a switch to another one.
    store: Entity<Store>,
    pr_id: IssueId,
    /// `owner/name#number`, for an error that comes after the item left.
    name: String,
    comments: Vec<DraftReviewComment>,
    _timer: Task<()>,
}

impl Approval {
    fn action(&self) -> Action {
        Action::SubmitReview {
            pr_id: self.pr_id,
            event: ReviewEvent::Approve,
            body_md: String::new(),
            comments: self.comments.clone(),
        }
    }

    /// The queue refused it: the drafts go back and the footer says so.
    fn failed(self, error: &str, cx: &mut App) {
        self.store.read(cx).drafts().clone().update(cx, |d, cx| d.restore(self.pr_id, self.comments, cx));
        Store::notice(&self.store, format!("Approve of {} not sent: {error}", self.name), cx);
    }
}

impl ReadingPane {
    /// The open pull request on show, if any.
    fn open_pr(&self) -> Option<i64> {
        let pr = self.detail.as_ref().and_then(Detail::pr)?;
        (pr.row.state == IssueState::Open).then_some(pr.row.id)
    }

    /// The notification thread id of the Inbox row on show.
    fn notification(&self) -> Option<String> {
        self.inbox.then(|| self.item.as_ref().map(|row| row.key.clone())).flatten()
    }

    pub(crate) fn approve(&mut self, _: &Approve, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.detail.as_ref().and_then(Detail::pr).map(|pr| &pr.row) else { return };
        if row.state != IssueState::Open || self.approval.is_some() {
            return;
        }
        let (pr_id, name) = (row.id, format!("{}#{}", row.repo, row.number));
        self.notice = None;
        self.approval = Some(Approval {
            store: self.store.clone(),
            pr_id,
            name,
            comments: self.store.read(cx).drafts().clone().update(cx, |d, cx| d.take(pr_id, cx)),
            _timer: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNDO_DONE).await;
                let _ = this.update(cx, |this, cx| this.send_approval(cx));
            }),
        });
        cx.notify();
    }

    /// Take back an approve that still waits: nothing was sent.
    fn undo_approval(&mut self, cx: &mut Context<Self>) {
        let Some(Approval { store, pr_id, comments, .. }) = self.approval.take() else { return };
        store.read(cx).drafts().clone().update(cx, |d, cx| d.restore(pr_id, comments, cx));
        cx.notify();
    }

    /// Queue the waiting approve, if any.
    pub(super) fn send_approval(&mut self, cx: &mut Context<Self>) {
        let Some(approval) = self.approval.take() else { return };
        cx.notify();
        let store = approval.store.read(cx);
        let (engine, action) = (store.sync().clone(), approval.action());
        let task = store.run(cx, async move { engine.enqueue(action).await });
        // Not bound to the pane: it may show another item, or be gone.
        cx.spawn(async move |_, cx| {
            let error = match task.await {
                Ok(Ok(_)) => return,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            cx.update(|cx| approval.failed(&error, cx));
        })
        .detach();
    }

    /// The same, in the queue before this returns: the app may exit, or an
    /// action follows that must come after the approve.
    pub(crate) fn send_approval_now(&mut self, cx: &mut App) {
        let Some(approval) = self.approval.take() else { return };
        let store = approval.store.read(cx);
        if let Err(e) = store.run_now(store.sync().enqueue(approval.action())) {
            approval.failed(&e.to_string(), cx);
        }
    }

    /// Inline comments drafted for the PR on show, waiting for the review.
    pub(super) fn draft_count(&self, cx: &gpui_kit::App) -> usize {
        let Some(pr) = self.detail.as_ref().and_then(Detail::pr) else { return 0 };
        self.store.read(cx).drafts().read(cx).count(pr.row.id)
    }

    /// Send a review with the PR's drafts. The drafts leave the store; a
    /// rejected review puts them back, also when the pane is gone.
    pub(super) fn submit_review(&mut self, pr_id: i64, event: ReviewEvent, body_md: String, cx: &mut Context<Self>) {
        self.send_approval_now(cx);
        let drafts = self.store.read(cx).drafts().clone();
        let comments = drafts.update(cx, |d, cx| d.take(pr_id, cx));
        let back = comments.clone();
        self.enqueue_or(Action::SubmitReview { pr_id, event, body_md, comments }, cx, move |cx| {
            drafts.update(cx, |d, cx| d.restore(pr_id, back, cx));
        });
    }

    pub(super) fn merge_state(&self) -> MergeState {
        let Some(pr) = self.detail.as_ref().and_then(Detail::pr) else { return MergeState::None };
        if pr.row.state != IssueState::Open {
            return MergeState::None;
        }
        // The checks of the Tauri merge box; GitHub checks the rest.
        if pr.is_draft {
            MergeState::Blocked("Draft")
        } else if pr.mergeable.as_deref() == Some("CONFLICTING") {
            MergeState::Blocked("Has conflicts")
        } else if !pr.pending_fields.is_empty() {
            MergeState::Blocked("A change is waiting to sync")
        } else {
            MergeState::Ready
        }
    }

    /// `X`: close an open item, reopen a closed one. A merged PR has neither.
    pub(crate) fn toggle_state(&mut self, _: &ToggleState, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.detail.as_ref().map(Detail::row) else { return };
        let state = match row.state {
            IssueState::Open => IssueState::Closed,
            IssueState::Closed => IssueState::Open,
            IssueState::Merged => return,
        };
        let issue_id = row.id;
        self.enqueue(Action::SetState { issue_id, state }, cx);
    }

    /// A method picked from the Merge menu; the bar then asks to confirm.
    pub(super) fn pick_merge(&mut self, method: MergeMethod, cx: &mut Context<Self>) {
        self.merge_confirm = Some(method);
        cx.notify();
    }

    /// "Merge…" in the palette: the button's click. It only asks to confirm.
    pub(crate) fn start_merge(&mut self, _: &StartMerge, _: &mut Window, cx: &mut Context<Self>) {
        if self.merge_state() == MergeState::Ready {
            self.pick_merge(self.merge_method, cx);
        }
    }

    pub(super) fn confirm_merge(&mut self, cx: &mut Context<Self>) {
        let Some(method) = self.merge_confirm.take() else { return };
        cx.notify();
        if self.merge_state() != MergeState::Ready {
            return;
        }
        let Some(pr_id) = self.open_pr() else { return };
        let Some(repo_id) = self.detail.as_ref().map(|d| d.row().repo_id) else { return };
        self.send_approval_now(cx);
        // Remember it for the repo now, not on GitHub's answer.
        self.merge_method = method;
        let db = self.store.read(cx).db().clone();
        cx.background_spawn(async move { db.write(|c| repo::set_merge_method(c, repo_id, method)) }).detach();
        self.enqueue(Action::Merge { pr_id, method }, cx);
    }

    /// The PR's combined check state, beside Merge.
    pub(super) fn check_state(&self) -> Option<CheckState> {
        let pr = self.detail.as_ref().and_then(Detail::pr)?;
        CheckState::parse(pr.check_state.as_deref()?)
    }

    /// Open the reply box under the item and focus it.
    pub(crate) fn reply(&mut self, _: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail.is_none() {
            return;
        }
        let state = match &self.reply {
            Some(state) => state.clone(),
            None => {
                let state = cx.new(|cx| {
                    let mut state = TextareaState::new(window, cx).placeholder("Reply");
                    state.set_auto_grow(3, 12, cx);
                    state
                });
                let subscription = cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| {
                    match ev {
                        InputEvent::PressEnter { secondary: true, .. } => this.send_reply(window, cx),
                        // Request changes needs text.
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                });
                self.reply = Some(state.clone());
                self._reply_subscription = Some(subscription);
                state
            }
        };
        if self.return_focus.is_none() {
            self.return_focus = window.focused(cx);
        }
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// The text in the reply box, trimmed.
    fn reply_body(&self, cx: &Context<Self>) -> Option<String> {
        Some(self.reply.as_ref()?.read(cx).value().trim().to_owned())
    }

    /// `Ctrl+Enter` / Comment: a comment on the item. On an open PR with
    /// inline drafts it is a `COMMENT` review that carries them.
    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(body_md), Some(detail)) = (self.reply_body(cx), &self.detail) else { return };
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
        self.reply = None;
        self._reply_subscription = None;
        let focus = self.return_focus.take().unwrap_or_else(|| self.focus.clone());
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Done here and on GitHub: the local `done_at` hides the row at once,
    /// `NotificationDone` marks the thread done on GitHub. Both return on
    /// new activity.
    pub(crate) fn done(&mut self, _: &Done, _: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.notification() else { return };
        self.triage(inbox::set_done, cx);
        self.enqueue(Action::NotificationDone { id }, cx);
    }

    pub(crate) fn snooze(&mut self, _: &Snooze, _: &mut Window, cx: &mut Context<Self>) {
        self.triage(|c, id, now| inbox::snooze(c, id, now + SNOOZE_SECS), cx);
    }

    /// Write local triage state of the Inbox row; the queue then drops it.
    fn triage(
        &mut self,
        write: impl FnOnce(&Connection, &str, i64) -> rusqlite::Result<bool> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.notification() else { return };
        let db = self.store.read(cx).db().clone();
        let task = cx.background_spawn(async move { db.write(|c| write(c, &id, fl_sync::now())) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) => Store::emit_changed(&this.store, Scope::INBOX, cx),
                Err(e) => {
                    this.notice = Some(e.to_string().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Queue `action`. It applies to the local rows at once; a rejected
    /// action shows its error in the bar.
    pub(super) fn enqueue(&mut self, action: Action, cx: &mut Context<Self>) {
        self.enqueue_or(action, cx, |_| {});
    }

    /// `enqueue`, then `on_error` when the queue rejects the action, even if
    /// the pane is gone by then.
    fn enqueue_or(
        &mut self,
        action: Action,
        cx: &mut Context<Self>,
        on_error: impl FnOnce(&mut App) + 'static,
    ) {
        self.notice = None;
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.run(cx, async move { engine.enqueue(action).await });
        cx.spawn(async move |this, cx| {
            let error = match task.await {
                Ok(Ok(_)) => return,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            cx.update(on_error);
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(error.into());
                cx.notify();
            });
        })
        .detach();
    }

    /// The buttons that apply to the item on show; `None` when none does.
    pub(super) fn action_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let approve = self.open_pr().is_some();
        let reply = self.detail.is_some();
        let triage = self.notification().is_some();
        if !(approve || reply || triage) {
            return None;
        }
        let state_button = match self.detail.as_ref().map(|d| d.row().state) {
            Some(IssueState::Open) => Some(("action-close", "Close")),
            Some(IssueState::Closed) => Some(("action-reopen", "Reopen")),
            _ => None,
        };
        let merge = self.merge_element(cx);
        let mode_toggle = self.mode_toggle(cx);
        let p = *cx.palette();
        // Approve is the one primary button; the rest are outlined, each with its key.
        let button = |id: &'static str, label: &'static str, key: &'static str| {
            Button::new(id)
                .small()
                .outline()
                .label(label)
                .when(!key.is_empty(), |b| b.child(div().text_label().text_color(p.text_muted).child(key)))
        };
        let has_stream_bar = self.detail.as_ref().and_then(Detail::pr).is_some();
        Some(
            h_flex()
                .flex_none()
                .flex_wrap()
                .px(px(24.))
                .pb(px(14.))
                .gap(px(8.))
                .items_center()
                .text_body()
                .when(has_stream_bar, |d| d.border_b_1().border_color(p.border))
                .when(self.approval.is_some(), |d| {
                    d.child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .text_small()
                            .text_color(p.open.fg)
                            .child(Icon::new(IconName::Check).with_size(px(12.)))
                            .child("Approved"),
                    )
                    .child(
                        Button::new("action-approve-undo")
                            .small()
                            .outline()
                            .label("Undo")
                            .on_click(cx.listener(|this, _, _, cx| this.undo_approval(cx))),
                    )
                })
                .when(approve && self.approval.is_none(), |d| {
                    d.child(
                        Button::new("action-approve")
                            .small()
                            .primary()
                            .icon(IconName::Check)
                            .label("Approve")
                            .child(
                                div()
                                    .px(px(5.))
                                    .rounded(RADIUS_SM)
                                    .bg(p.on_accent.opacity(0.22))
                                    .text_label()
                                    .child("A"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.approve(&Approve, window, cx))),
                    )
                })
                .when(reply, |d| {
                    d.child(
                        button("action-reply", "Reply", "R")
                            .on_click(cx.listener(|this, _, window, cx| this.reply(&Reply, window, cx))),
                    )
                })
                .when(reply, |d| {
                    d.child(
                        button("action-labels", "Labels", "L")
                            .on_click(cx.listener(|this, _, window, cx| this.edit_labels(&EditLabels, window, cx))),
                    )
                    .child(button("action-assignees", "Assignees", "").on_click(
                        cx.listener(|this, _, window, cx| this.edit_assignees(&EditAssignees, window, cx)),
                    ))
                })
                .when_some(state_button, |d, (id, label)| {
                    d.child(
                        button(id, label, "X")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_state(&ToggleState, window, cx))),
                    )
                })
                .when(triage, |d| {
                    d.child(
                        button("action-done", "Done", "E")
                            .on_click(cx.listener(|this, _, window, cx| this.done(&Done, window, cx))),
                    )
                    .child(
                        button("action-snooze", "Snooze", "H")
                            .on_click(cx.listener(|this, _, window, cx| this.snooze(&Snooze, window, cx))),
                    )
                })
                .children(merge)
                .child(div().flex_1())
                .when_some(self.notice.clone(), |d, notice: SharedString| {
                    d.child(div().truncate().min_w_0().text_small().text_color(p.closed.fg).child(notice))
                })
                .children(mode_toggle)
                .into_any_element(),
        )
    }

    /// The `Thread | Diff` segmented toggle on a PR.
    fn mode_toggle(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let pr = self.detail.as_ref()?.pr()?;
        let p = *cx.palette();
        let in_diff = self.tab == PaneTab::Files;
        let files = self.files.as_ref().and_then(|f| f.read(cx).file_count()).unwrap_or(pr.changed_files as usize);
        let drafts = self.draft_count(cx);

        let segment = |id: &'static str, active: bool| {
            h_flex()
                .id(id)
                .test_support()
                .h(scaled(24.))
                .px(px(10.))
                .gap(px(5.))
                .items_center()
                .rounded(RADIUS_SM)
                .border_1()
                .border_color(if active { p.border } else { p.surface.opacity(0.) })
                .text_small()
                .text_color(if active { p.text_strong } else { p.text_muted })
                .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .cursor_pointer()
        };

        let thread_btn = hover_bg(
            segment("reading-mode-thread", !in_diff)
                .child("Thread")
                .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Thread view (D)").build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.set_tab(PaneTab::Conversation, cx))),
            if !in_diff { p.control } else { p.surface },
            in_diff.then_some(p.raised),
        );

        let diff_tip = match drafts {
            0 => "Diff view (D)".to_owned(),
            1 => "Diff view (D) · 1 unsent inline comment".to_owned(),
            n => format!("Diff view (D) · {n} unsent inline comments"),
        };
        let diff_btn = hover_bg(
            segment("reading-mode-diff", in_diff)
                .child("Diff")
                .child(
                    div()
                        .px(px(5.))
                        .rounded(RADIUS_SM)
                        .bg(if in_diff { p.raised } else { p.raised.opacity(0.65) })
                        .text_color(if in_diff { p.text } else { p.text_muted })
                        .text_label()
                        .child(files.to_string()),
                )
                .when(drafts > 0, |d| {
                    let s = if drafts == 1 { "" } else { "s" };
                    d.child(
                        div()
                            .id("reading-mode-drafts")
                            .test_support()
                            .px(px(5.))
                            .rounded(RADIUS_SM)
                            .bg(p.pending.fill)
                            .text_color(p.pending.on_fill)
                            .text_label()
                            .child(format!("{drafts} draft{s}")),
                    )
                })
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(diff_tip.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.set_tab(PaneTab::Files, cx))),
            if in_diff { p.control } else { p.surface },
            (!in_diff).then_some(p.raised),
        );

        Some(
            h_flex()
                .id("reading-mode-toggle")
                .test_support()
                .flex_none()
                .p(px(2.))
                .gap(px(2.))
                .items_center()
                .rounded(RADIUS)
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .child(thread_btn)
                .child(diff_btn)
                .into_any_element(),
        )
    }

    /// Merge: the repo's method as a button and the other methods in a menu,
    /// then Confirm / Cancel; disabled with the reason when GitHub would
    /// refuse. The PR's check state sits beside it.
    fn merge_element(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = *cx.palette();
        let checks = self.check_state().map(|state| {
            let (icon, color, text) = match state {
                CheckState::Success => (IconName::Check, p.open.fg, "Checks pass"),
                CheckState::Failure => (IconName::X, p.closed.fg, "Checks fail"),
                CheckState::Pending => (IconName::Clock, p.pending.fg, "Checks running"),
            };
            h_flex()
                .id("merge-checks")
                .test_support()
                .gap(px(3.))
                .items_center()
                .text_small()
                .text_color(color)
                .child(Icon::new(icon).with_size(px(12.)))
                .child(text)
        });
        let el = match (self.merge_state(), self.merge_confirm) {
            (MergeState::None, _) => return None,
            (MergeState::Blocked(reason), _) => h_flex()
                .gap(px(6.))
                .items_center()
                .child(Button::new("action-merge").small().outline().label("Merge").disabled(true))
                .child(div().text_small().text_color(p.text_muted).child(reason))
                .into_any_element(),
            (MergeState::Ready, Some(method)) => h_flex()
                .gap(px(2.))
                .items_center()
                .child(
                    Button::new("action-merge-confirm")
                        .small()
                        .primary()
                        .label(format!("Confirm: {}", method_label(method)))
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_merge(cx))),
                )
                .child(
                    Button::new("action-merge-cancel")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merge_confirm = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
            (MergeState::Ready, None) => {
                let pane = cx.weak_entity();
                let current = self.merge_method;
                h_flex()
                    .items_center()
                    .child(
                        Button::new("action-merge")
                            .small()
                            .outline()
                            .label(method_label(current))
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_merge(current, cx))),
                    )
                    .child(Button::new("action-merge-method").small().outline().dropdown_caret(true).dropdown_menu(
                        move |mut menu, _, _| {
                            for (method, label) in METHODS {
                                let pane = pane.clone();
                                menu = menu.item(PopupMenuItem::new(label).checked(method == current).on_click(
                                    move |_, _, cx| {
                                        let _ = pane.update(cx, |pane, cx| pane.pick_merge(method, cx));
                                    },
                                ));
                            }
                            menu
                        },
                    ))
                    .into_any_element()
            }
        };
        Some(h_flex().gap(px(6.)).items_center().child(el).children(checks).into_any_element())
    }

    /// The reply box, when open. On an open pull request it also submits a
    /// review.
    pub(super) fn reply_box(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.reply.as_ref()?;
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
