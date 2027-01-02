//! Actions of the reading pane, their keys and the buttons of the path line: `A` approve, `R` reply (on
//! an open pull request the box is the review composer: Comment, Approve,
//! Request changes),
//! `X` close / reopen, `E` done, `H` snooze; Merge (button only: it asks
//! for a confirm).
//!
//! `A` and the Approve button wait `UNDO_DONE` before they send; the reply bar
//! shows Undo in that time. Another item, a closed tab or quit sends it at once.
//!
//! Approve, reply, close / reopen and merge go through the optimistic action
//! queue (`fl-sync`). Done is local state of an Inbox notification and is
//! also sent to GitHub (`NotificationDone`); snooze is local only (GitHub has
//! no snooze). The queue hides the row until it updates or the snooze ends.

use fl_db::queries::inbox;
use fl_types::{Action, DraftReviewComment, IssueId, IssueState, ReviewEvent, Scope};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, WeakEntity, Window, actions, div, px,
};
use rusqlite::Connection;

use super::pickers::{EditAssignees, EditLabels};
use super::{Detail, PaneTab, ReadingPane};
use crate::motion::{DropdownMenu as _, hover_bg};
use crate::parts::pill;
use crate::store::Store;
use crate::theme::{ActivePalette as _, RADIUS, RADIUS_MD, TextScale as _, scaled};
use crate::views::queue::UNDO_DONE;
use crate::workspace::is_narrow;

actions!(reading, [Approve, Reply, ToggleState, Done, Snooze, StartMerge, CancelReply]);

/// `H` snoozes for one day.
const SNOOZE_SECS: i64 = 86_400;
/// Done and Snooze are icons only in a window under this width.
const LABELS_FROM: f32 = 1150.;

/// An approve that waits for Undo, with the inline drafts it took.
pub(super) struct Approval {
    /// The account it was made in, also after a switch to another one.
    store: Entity<Store>,
    pr_id: IssueId,
    /// `owner/name#number`, for an error that comes after the item left.
    name: String,
    comments: Vec<DraftReviewComment>,
    /// The same in [`crate::undo::Undos`].
    undo: u64,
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

    /// It is not sent: it leaves the tray and the drafts go back.
    fn take_back(self, cx: &mut App) {
        let store = self.store.read(cx);
        let (undos, drafts) = (store.undos().clone(), store.drafts().clone());
        undos.update(cx, |u, cx| u.remove(self.undo, cx));
        drafts.update(cx, |d, cx| d.restore(self.pr_id, self.comments, cx));
    }

    fn sending(&self, cx: &mut App) {
        self.store.read(cx).undos().clone().update(cx, |u, cx| u.sending(self.undo, cx));
    }

    /// The queue refused it: a notice says so.
    fn failed(self, error: &str, cx: &mut App) {
        Store::notice(&self.store, format!("Approve of {} not sent: {error}", self.name), cx);
        self.take_back(cx);
    }
}

impl ReadingPane {
    /// The open pull request on show, if any.
    pub(super) fn open_pr(&self) -> Option<i64> {
        let pr = self.shown.detail.as_ref().and_then(Detail::pr)?;
        (pr.row.state == IssueState::Open).then_some(pr.row.id)
    }

    /// The viewer wrote the item on show. GitHub refuses an approval or a
    /// request for changes on an own pull request.
    pub(super) fn is_own(&self) -> bool {
        let viewer = self.shown.seen.as_ref().and_then(|seen| seen.viewer.as_ref());
        self.shown.detail.as_ref().is_some_and(|d| Some(&d.row().author) == viewer)
    }

    /// The notification thread id of the Inbox row on show.
    fn notification(&self) -> Option<String> {
        self.inbox.then(|| self.item.as_ref().map(|row| row.key.clone())).flatten()
    }

    pub(crate) fn approve(&mut self, _: &Approve, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.shown.detail.as_ref().and_then(Detail::pr).map(|pr| &pr.row) else { return };
        if row.state != IssueState::Open || self.approval.is_some() {
            return;
        }
        if self.is_own() {
            self.shown.notice = Some("You cannot approve your own pull request.".into());
            cx.notify();
            return;
        }
        let (pr_id, name) = (row.id, format!("{}#{}", row.repo, row.number));
        let place = format!("{} #{}", row.repo.rsplit('/').next().unwrap_or(&row.repo), row.number);
        self.shown.notice = None;
        let store = self.store.read(cx);
        let (undos, drafts) = (store.undos().clone(), store.drafts().clone());
        let comments = drafts.update(cx, |d, cx| d.take(pr_id, cx));
        // The tray needs no comments for its words.
        let action = Action::SubmitReview { pr_id, event: ReviewEvent::Approve, body_md: String::new(), comments: Vec::new() };
        let this = cx.weak_entity();
        let take_back = move |cx: &mut App| _ = this.update(cx, |this, cx| this.undo_approval(cx));
        self.approval = Some(Approval {
            store: self.store.clone(),
            pr_id,
            name,
            comments,
            undo: undos.update(cx, |u, cx| u.hold(action, 1, place, UNDO_DONE, take_back, cx)),
            _timer: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNDO_DONE).await;
                let _ = this.update(cx, |this, cx| this.send_approval(cx));
            }),
        });
        self.show_thread(cx);
        cx.notify();
    }

    /// Take back an approve that still waits: nothing was sent.
    pub(super) fn undo_approval(&mut self, cx: &mut Context<Self>) {
        let Some(approval) = self.approval.take() else { return };
        approval.take_back(cx);
        self.show_thread(cx);
        cx.notify();
    }

    /// Queue the waiting approve, if any.
    pub(super) fn send_approval(&mut self, cx: &mut Context<Self>) {
        let Some(approval) = self.approval.take() else { return };
        cx.notify();
        let store = approval.store.read(cx);
        let (engine, action) = (store.sync().clone(), approval.action());
        let task = store.try_run(cx, async move { engine.enqueue(action).await });
        approval.sending(cx);
        // Not bound to the pane: it may show another item, or be gone.
        cx.spawn(async move |this, cx| {
            let Err(error) = task.await else { return };
            cx.update(|cx| approval.failed(&error, cx));
            let _ = this.update(cx, |this, cx| {
                this.show_thread(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The same, in the queue before this returns: the app may exit, or an
    /// action follows that must come after the approve.
    pub(crate) fn send_approval_now(&mut self, cx: &mut App) {
        let Some(approval) = self.approval.take() else { return };
        let store = approval.store.read(cx);
        match store.run_now(store.sync().enqueue(approval.action())) {
            Ok(_) => approval.sending(cx),
            Err(e) => {
                approval.failed(&e.to_string(), cx);
                self.show_thread(cx);
            }
        }
    }

    /// Inline comments drafted for the PR on show, waiting for the review.
    pub(super) fn draft_count(&self, cx: &gpui_kit::App) -> usize {
        let Some(pr) = self.shown.detail.as_ref().and_then(Detail::pr) else { return 0 };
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

    /// `X`: close an open item, reopen a closed one. A merged PR has neither.
    pub(crate) fn toggle_state(&mut self, _: &ToggleState, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.shown.detail.as_ref().map(Detail::row) else { return };
        let state = match row.state {
            IssueState::Open => IssueState::Closed,
            IssueState::Closed => IssueState::Open,
            IssueState::Merged => return,
        };
        let issue_id = row.id;
        self.enqueue(Action::SetState { issue_id, state }, cx);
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
                    this.shown.notice = Some(e.to_string().into());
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
        self.shown.notice = None;
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.try_run(cx, async move { engine.enqueue(action).await });
        cx.spawn(async move |this, cx| {
            let Err(error) = task.await else { return };
            cx.update(on_error);
            let _ = this.update(cx, |this, cx| {
                this.shown.notice = Some(error.into());
                cx.notify();
            });
        })
        .detach();
    }

    /// The buttons that apply to the item on show, at the end of the path line.
    pub(super) fn action_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.palette().text_muted;
        let button = |id: &'static str, icon: IconName| {
            Button::new(id).small().ghost().icon(Icon::new(icon).with_size(px(15.))).text_color(muted)
        };
        // Beside a list in a narrow window, the repository's name needs the room.
        // Over a diff the title does.
        let files = self.files_on_show();
        let labels = files.is_none() && window.viewport_size().width >= px(LABELS_FROM);
        h_flex()
            .flex_none()
            .gap(px(2.))
            .items_center()
            .children(self.mode_toggle(cx))
            .children(files.map(|files| files.update(cx, |files, cx| files.tools(is_narrow(window), cx))))
            .when(self.notification().is_some(), |d| {
                d.child(
                    button("action-done", IconName::Check)
                        .when(labels, |b| b.label("Done"))
                        .tooltip("Done (E)")
                        .on_click(cx.listener(|this, _, window, cx| this.done(&Done, window, cx))),
                )
                .child(
                    button("action-snooze", IconName::Clock)
                        .when(labels, |b| b.label("Snooze"))
                        .tooltip("Snooze for a day (H)")
                        .on_click(cx.listener(|this, _, window, cx| this.snooze(&Snooze, window, cx))),
                )
            })
            .when_some(self.url(), |d, url| {
                d.child(
                    button("open-on-github", IconName::ExternalLink)
                        .tooltip("Open on GitHub (O)")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .when_some(self.shown.detail.as_ref(), |d, detail| {
                let state = detail.row().state;
                let pane = cx.weak_entity();
                d.child(button("reading-more", IconName::Ellipsis).tooltip("More").dropdown_menu(move |menu, _, _| {
                    let toggle = match state {
                        IssueState::Open => Some("Close"),
                        IssueState::Closed => Some("Reopen"),
                        IssueState::Merged => None,
                    };
                    menu.item(menu_item(&pane, "Labels\u{2026}", EditLabels, Self::edit_labels))
                        .item(menu_item(&pane, "Assignees\u{2026}", EditAssignees, Self::edit_assignees))
                        .when_some(toggle, |m, label| {
                            m.separator().item(menu_item(&pane, label, ToggleState, Self::toggle_state))
                        })
                }))
            })
            .into_any_element()
    }

    /// The `Thread | Diff` segmented toggle on a PR.
    fn mode_toggle(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let pr = self.shown.detail.as_ref()?.pr()?;
        let p = *cx.palette();
        let in_diff = self.shown.tab == PaneTab::Files;
        let files = self.shown.files.as_ref().and_then(|f| f.read(cx).file_count()).unwrap_or(pr.changed_files as usize);
        let drafts = self.draft_count(cx);
        // `raised` is almost the frame's grey in light mode.
        let on = p.selected;

        let segment = |id: &'static str, active: bool| {
            h_flex()
                .id(id)
                .test_support()
                .h(scaled(23.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .rounded(RADIUS)
                .border_1()
                .border_color(if active { p.edge } else { p.edge.opacity(0.) })
                .text_small()
                .text_color(if active { p.text_strong } else { p.text_muted })
                .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .cursor_pointer()
        };

        let thread_btn = hover_bg(
            segment("reading-mode-thread", !in_diff)
                .child("Thread")
                .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Thread view (D)").build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.switch_tab(PaneTab::Conversation, window, cx))),
            if !in_diff { on } else { p.surface },
            in_diff.then_some(p.hover),
        );

        let diff_tip = match drafts {
            0 => "Diff view (D)".to_owned(),
            1 => "Diff view (D) · 1 unsent inline comment".to_owned(),
            n => format!("Diff view (D) · {n} unsent inline comments"),
        };
        let diff_btn = hover_bg(
            segment("reading-mode-diff", in_diff)
                .child("Diff")
                .child(div().text_color(p.text_muted).child(files.to_string()))
                .when(drafts > 0, |d| {
                    let s = if drafts == 1 { "" } else { "s" };
                    d.child(
                        pill(format!("{drafts} draft{s}"))
                            .id("reading-mode-drafts")
                            .test_support()
                            .bg(p.pending.fill)
                            .text_color(p.pending.on_fill),
                    )
                })
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(diff_tip.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.switch_tab(PaneTab::Files, window, cx))),
            if in_diff { on } else { p.surface },
            (!in_diff).then_some(p.hover),
        );

        Some(
            h_flex()
                .id("reading-mode-toggle")
                .test_support()
                .flex_none()
                .mr(px(7.))
                .p(px(1.))
                .items_center()
                .rounded(RADIUS_MD)
                .bg(p.surface)
                .border_1()
                .border_color(p.edge)
                .child(thread_btn)
                .child(diff_btn)
                .into_any_element(),
        )
    }
}

/// A menu item that runs `action` on the pane and shows its key. It runs once
/// the menu has closed and given the focus back, so that a picker returns the
/// focus there and not to the closed menu.
fn menu_item<A: gpui_kit::Action + Clone>(
    pane: &WeakEntity<ReadingPane>,
    label: &'static str,
    action: A,
    run: fn(&mut ReadingPane, &A, &mut Window, &mut Context<ReadingPane>),
) -> PopupMenuItem {
    let pane = pane.clone();
    PopupMenuItem::new(label).action(action.boxed_clone()).on_click(move |_, window, cx| {
        let (pane, action) = (pane.clone(), action.clone());
        // The menu asks to close after this handler: the first `defer` comes
        // before that, the second after it.
        window.defer(cx, move |window, cx| {
            window.defer(cx, move |window, cx| {
                let _ = pane.update(cx, |pane, cx| run(pane, &action, window, cx));
            });
        });
    })
}
