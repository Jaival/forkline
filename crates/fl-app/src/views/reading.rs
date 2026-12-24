//! Reading pane: one issue or pull request. It sits beside a queue (the
//! selected row) and fills a `ViewRef::Issue` / `ViewRef::Pr` tab.
//!
//! The header shows at once from the queue row; the details are read from
//! SQLite on a background thread. Opening an unread item sets
//! `last_viewed_at`; the value from before is kept while the item is on show
//! and marks what is new (the conversation divider, the tab dots).

mod action_bar;
mod conversation;
mod files;
mod header;
mod merge;
mod pickers;
mod reply;
#[cfg(test)]
mod tests;

use fl_db::queries::{issue, pr, repo};
use fl_types::{IssueDetail, IssueId, IssueRow, IssueThread, MergeMethod, PrDetail, QueueRow, Scope, Timestamp, User};
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::v_flex;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, actions, div, px,
};
use rusqlite::Connection;

pub use self::action_bar::{Approve, CancelReply, Done, Reply, Snooze, StartMerge, ToggleState};
pub use self::pickers::{ClosePicker, EditAssignees, EditLabels};
use self::conversation::{Conversation, strips};
use self::files::FilesTab;
use super::Built;
use crate::bench;
use crate::github::github_url;
use crate::store::{self, Store};
use crate::theme::scaled;
use crate::workspace::{GoBack, NavContext};

/// Where focus goes back when a box or picker closes.
#[derive(Default)]
struct ReturnFocus(Option<FocusHandle>);

impl ReturnFocus {
    /// Remember the focused element, unless one is remembered already.
    fn save(&mut self, window: &Window, cx: &App) {
        if self.0.is_none() {
            self.0 = window.focused(cx);
        }
    }

    /// Focus the remembered element, else `fallback`, and forget it.
    fn restore(&mut self, fallback: Option<&FocusHandle>, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.0.take().or_else(|| fallback.cloned()) {
            window.focus(&focus, cx);
        }
    }
}

/// A textarea that grows from `min` to `max` rows.
fn text_box(placeholder: &'static str, min: usize, max: usize, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| {
        let mut state = TextareaState::new(window, cx).placeholder(placeholder);
        state.set_auto_grow(min, max, cx);
        state
    })
}

/// Everything the pane shows for one item.
#[expect(clippy::large_enum_variant, reason = "one value per pane")]
pub(super) enum Detail {
    Issue { detail: IssueDetail, thread: IssueThread },
    Pr(PrDetail),
}

impl Detail {
    pub(super) fn row(&self) -> &IssueRow {
        match self {
            Self::Issue { detail, .. } => &detail.row,
            Self::Pr(pr) => &pr.row,
        }
    }

    pub(super) fn pr(&self) -> Option<&PrDetail> {
        match self {
            Self::Issue { .. } => None,
            Self::Pr(pr) => Some(pr),
        }
    }
}

/// The item, its assignees, for a PR the merge method last sent in its
/// repository, and the last view.
type Read = (Detail, Vec<User>, Option<MergeMethod>, Seen);

/// When the viewer last opened the item, and who the viewer is.
#[derive(Clone, Debug, Default)]
pub(super) struct Seen {
    /// `None`: never opened, so nothing counts as new.
    pub at: Option<Timestamp>,
    pub viewer: Option<String>,
}

impl Seen {
    /// Made after the last view by someone other than the viewer.
    pub(super) fn is_new(&self, author: Option<&str>, at: Option<Timestamp>) -> bool {
        matches!((self.at, at), (Some(seen), Some(at)) if at > seen)
            && (author.is_none() || author != self.viewer.as_deref())
    }
}

fn read_detail(conn: &Connection, id: IssueId, is_pr: bool) -> rusqlite::Result<Option<Read>> {
    // A pull request without `pr_details` (not synced in depth yet) shows as
    // its conversation alone.
    let pr = if is_pr { pr::get(conn, id)? } else { None };
    let detail = match pr {
        Some(pr) => Detail::Pr(pr),
        None => {
            let Some(detail) = issue::get(conn, id)? else { return Ok(None) };
            Detail::Issue { detail, thread: issue::thread(conn, id)? }
        }
    };
    let merge_method = match &detail {
        Detail::Pr(pr) => repo::merge_method(conn, pr.row.repo_id)?,
        Detail::Issue { .. } => None,
    };
    let (at, viewer) = issue::last_view(conn, id)?;
    Ok(Some((detail, issue::assignees(conn, id)?, merge_method, Seen { at, viewer })))
}

/// Mode of a pull request pane. An issue shows the conversation only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PaneTab {
    Conversation,
    Files,
    Commits,
    Checks,
}

actions!(
    reading,
    [
        NextFile,
        PrevFile,
        ToggleViewed,
        ShowConversation,
        ShowFiles,
        ShowCommits,
        ShowChecks,
        ToggleDiff,
        LeaveReading,
        OpenOnGitHub,
        CopyLink,
    ]
);

/// What the pane holds for one item. Another item replaces it as a whole.
pub(super) struct Shown {
    pub(super) detail: Option<Detail>,
    pub(super) assignees: Vec<User>,
    /// The label or assignee picker, while open.
    picker: Option<pickers::Picker>,
    /// The target is not in the local database.
    missing: bool,
    /// The last read failed.
    failed: bool,
    /// The last view before this one: read once per item, so marking the
    /// item viewed does not move what counts as new.
    seen: Option<Seen>,
    pub(super) tab: PaneTab,
    conversation: Conversation,
    /// The Files tab of the PR on show; built when the tab first opens.
    pub(super) files: Option<Entity<FilesTab>>,
    /// Inline Checks strip in PR stream mode (`None` = auto-open if any check failed).
    checks_open: Option<bool>,
    /// Inline Commits strip in PR stream mode.
    commits_open: bool,
    /// The reply box, while open. A draft belongs to the item it was written
    /// for.
    pub(super) reply: Option<Entity<TextareaState>>,
    _reply_subscription: Option<Subscription>,
    /// Focus before `R`; it returns there when the reply box closes. The box
    /// held the focus only if the user clicked into the pane; then it stays
    /// there.
    return_focus: ReturnFocus,
    /// The last action error, shown in the action bar.
    pub(super) notice: Option<SharedString>,
    /// The merge method picked, waiting for Confirm.
    pub(super) merge_confirm: Option<MergeMethod>,
    /// What the Merge button offers: the method last sent in the PR's repo,
    /// else a merge commit.
    pub(super) merge_method: MergeMethod,
}

impl Shown {
    fn new() -> Self {
        Self {
            detail: None,
            assignees: Vec::new(),
            picker: None,
            missing: false,
            failed: false,
            seen: None,
            tab: PaneTab::Conversation,
            conversation: Conversation::new(),
            files: None,
            checks_open: None,
            commits_open: false,
            reply: None,
            _reply_subscription: None,
            return_focus: ReturnFocus::default(),
            notice: None,
            merge_confirm: None,
            merge_method: MergeMethod::Merge,
        }
    }
}

pub struct ReadingPane {
    store: Entity<Store>,
    /// The selected queue row: the header until the details arrive, and all
    /// there is for a row without a cached issue or PR (a release).
    pub(super) item: Option<QueueRow>,
    /// `(issue id, is_pr)` of the item on show.
    target: Option<(IssueId, bool)>,
    pub(super) shown: Shown,
    /// Bumped when a read in flight turns stale.
    generation: u32,
    /// Beside the Inbox queue: the item is a notification, so Done and
    /// Snooze apply.
    inbox: bool,
    /// Full-pane standalone item view (`ViewRef::Pr` / `ViewRef::Issue`),
    /// not embedded beside a queue list.
    standalone: bool,
    /// An approve that Undo can still take back.
    approval: Option<action_bar::Approval>,
    pub focus: FocusHandle,
    _store: Subscription,
    /// The Files tab label and the composer count the PR's drafts.
    _drafts: Subscription,
    /// Closing the tab or the app sends an approve that still waits.
    _close: [Subscription; 2],
}

impl ReadingPane {
    /// `inbox`: the pane sits beside the Inbox queue.
    pub fn new(store: Entity<Store>, inbox: bool, cx: &mut Context<Self>) -> Self {
        let subscription = store::on_change(cx, &store, Scope::ISSUES | Scope::PR, Self::load);
        let drafts = store.read(cx).drafts().clone();
        Self {
            store,
            item: None,
            target: None,
            shown: Shown::new(),
            generation: 0,
            inbox,
            standalone: false,
            approval: None,
            focus: cx.focus_handle(),
            _store: subscription,
            _drafts: cx.observe(&drafts, |_, _, cx| cx.notify()),
            _close: [
                cx.on_release(|this, cx| this.send_approval_now(cx)),
                cx.on_app_quit(|this, cx| {
                    this.send_approval_now(cx);
                    std::future::ready(())
                }),
            ],
        }
    }

    /// The view of a standalone `ViewRef::Issue` / `ViewRef::Pr`.
    pub fn build(store: Entity<Store>, id: IssueId, is_pr: bool, cx: &mut App) -> Built {
        let view = cx.new(|cx| {
            let mut this = Self::new(store, false, cx);
            this.standalone = true;
            this.show(Some((id, is_pr)), cx);
            this
        });
        let focus = view.read(cx).focus.clone();
        Built { view: view.into(), focus }
    }

    /// Show the selected queue row.
    pub fn set_item(&mut self, item: Option<QueueRow>, cx: &mut Context<Self>) {
        let target = item.as_ref().and_then(|row| Some((row.issue_id?, row.is_pr)));
        self.item = item;
        self.show(target, cx);
        cx.notify();
    }

    fn show(&mut self, target: Option<(IssueId, bool)>, cx: &mut Context<Self>) {
        if self.target == target {
            return;
        }
        self.target = target;
        self.send_approval(cx);
        self.shown = Shown::new();
        self.generation += 1;
        self.load(cx);
    }

    /// Read the target again. The same item keeps its tab and scroll position.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((id, is_pr)) = self.target else { return };
        self.generation += 1;
        let generation = self.generation;
        let task = self.store.read(cx).read(cx, move |c| read_detail(c, id, is_pr));
        cx.spawn(async move |this, cx| {
            let detail = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.shown.failed = detail.is_err();
                let Ok(detail) = detail else {
                    // The details on show, if any, stay.
                    cx.notify();
                    return;
                };
                let (detail, assignees, merge_method) = match detail {
                    Some((detail, assignees, method, seen)) => {
                        this.shown.seen.get_or_insert(seen);
                        (Some(detail), assignees, method)
                    }
                    None => (None, Vec::new(), None),
                };
                this.shown.assignees = assignees;
                this.shown.merge_method = merge_method.unwrap_or(MergeMethod::Merge);
                this.shown.missing = detail.is_none();
                if let Some(detail) = &detail {
                    this.shown.conversation.set(detail, this.shown.seen.as_ref().unwrap_or(&Seen::default()), cx);
                    if let (Some(files), Some(pr)) = (&this.shown.files, detail.pr()) {
                        let checks = pr.checks.clone();
                        files.update(cx, |files, cx| files.set_checks(checks, cx));
                    }
                    if detail.row().unread {
                        this.mark_viewed(id, is_pr, cx);
                    }
                }
                this.shown.detail = detail;
                cx.notify();
            });
        })
        .detach();
    }

    /// Clear the unread mark (local only), then tell the lists.
    fn mark_viewed(&self, id: IssueId, is_pr: bool, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        // A bench run leaves its database as it found it.
        if store.read_only() {
            return;
        }
        let db = store.db().clone();
        let store = self.store.clone();
        let write = cx.background_spawn(async move {
            db.write(|c| {
                if is_pr { pr::mark_viewed(c, id, fl_sync::now()) } else { issue::mark_viewed(c, id, fl_sync::now()) }
            })
        });
        cx.spawn(async move |_, cx| {
            if write.await.is_ok() {
                cx.update(|cx| Store::emit_changed(&store, Scope::ISSUES, cx));
            }
        })
        .detach();
    }

    pub(super) fn set_tab(&mut self, tab: PaneTab, cx: &mut Context<Self>) {
        self.shown.tab = tab;
        match tab {
            PaneTab::Commits => self.shown.commits_open = true,
            PaneTab::Checks => self.shown.checks_open = Some(true),
            PaneTab::Files => {
                if self.shown.files.is_none()
                    && let Some(pr) = self.shown.detail.as_ref().and_then(Detail::pr)
                {
                    let (id, checks) = (pr.row.id, pr.checks.clone());
                    self.shown.files = Some(cx.new(|cx| FilesTab::new(self.store.clone(), id, checks, cx)));
                }
            }
            PaneTab::Conversation => {}
        }
        cx.notify();
    }

    pub(crate) fn has_reply(&self) -> bool {
        self.shown.reply.is_some()
    }

    pub(crate) fn toggle_diff(&mut self, _: &ToggleDiff, _: &mut Window, cx: &mut Context<Self>) {
        if self.shown.detail.as_ref().and_then(Detail::pr).is_none() {
            return;
        }
        let next = if self.shown.tab == PaneTab::Files { PaneTab::Conversation } else { PaneTab::Files };
        self.set_tab(next, cx);
    }

    fn leave_reading(&mut self, _: &LeaveReading, window: &mut Window, cx: &mut Context<Self>) {
        if self.standalone && self.shown.reply.is_none() && self.shown.picker.is_none() {
            window.dispatch_action(Box::new(GoBack), cx);
        }
    }

    fn checks_expanded(&self, pr: &PrDetail) -> bool {
        self.shown.checks_open.unwrap_or_else(|| strips::has_failed_check(pr))
    }

    /// Inline Checks and Commits strips shown above the conversation in PR stream mode.
    fn pr_strips(&self, pr: &PrDetail, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        if pr.checks.is_empty() && pr.commits.is_empty() {
            return None;
        }
        let seen = self.shown.seen.clone().unwrap_or_default();
        let new_commits = pr.commits.iter().any(|c| seen.is_new(c.author.as_deref(), c.authored_at));
        let new_checks = pr.checks.iter().any(|c| seen.is_new(None, c.at));

        let checks = (!pr.checks.is_empty()).then(|| {
            let expanded = self.checks_expanded(pr);
            let pane = cx.weak_entity();
            strips::checks_strip(
                pr,
                expanded,
                new_checks,
                move |_, cx| {
                    let _ = pane.update(cx, |this, cx| {
                        this.shown.checks_open = Some(!expanded);
                        cx.notify();
                    });
                },
                cx,
            )
        });
        let commits = (!pr.commits.is_empty()).then(|| {
            let expanded = self.shown.commits_open;
            let pane = cx.weak_entity();
            strips::commits_strip(
                pr,
                expanded,
                new_commits,
                move |_, cx| {
                    let _ = pane.update(cx, |this, cx| {
                        this.shown.commits_open = !this.shown.commits_open;
                        cx.notify();
                    });
                },
                cx,
            )
        });
        Some(
            div()
                .flex_none()
                .w_full()
                .px(px(24.))
                .pt(px(12.))
                .pb(px(4.))
                .child(
                    v_flex()
                        .w_full()
                        .max_w(scaled(860.))
                        .gap(px(6.))
                        .children(checks)
                        .children(commits),
                )
                .into_any_element(),
        )
    }

    /// The Files tab, while it is on show.
    fn files_on_show(&self) -> Option<Entity<FilesTab>> {
        (self.shown.tab == PaneTab::Files).then(|| self.shown.files.clone()).flatten()
    }

    pub(crate) fn next_file(&mut self, _: &NextFile, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(files) = self.files_on_show() {
            files.update(cx, |files, cx| files.step(true, cx));
        }
    }

    pub(crate) fn prev_file(&mut self, _: &PrevFile, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(files) = self.files_on_show() {
            files.update(cx, |files, cx| files.step(false, cx));
        }
    }

    pub(crate) fn toggle_viewed(&mut self, _: &ToggleViewed, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(files) = self.files_on_show() {
            files.update(cx, |files, cx| files.toggle_current(cx));
        }
    }

    /// Open `tab` of the PR on show (from the palette; the bench opens Files).
    fn show_pr_tab(&mut self, tab: PaneTab, cx: &mut Context<Self>) {
        if self.shown.detail.as_ref().and_then(Detail::pr).is_some() {
            self.set_tab(tab, cx);
        }
    }

    pub(crate) fn show_conversation(&mut self, _: &ShowConversation, _: &mut Window, cx: &mut Context<Self>) {
        self.show_pr_tab(PaneTab::Conversation, cx);
    }

    pub(crate) fn show_files(&mut self, _: &ShowFiles, _: &mut Window, cx: &mut Context<Self>) {
        self.show_pr_tab(PaneTab::Files, cx);
    }

    pub(crate) fn show_commits(&mut self, _: &ShowCommits, _: &mut Window, cx: &mut Context<Self>) {
        self.show_pr_tab(PaneTab::Commits, cx);
    }

    pub(crate) fn show_checks(&mut self, _: &ShowChecks, _: &mut Window, cx: &mut Context<Self>) {
        self.show_pr_tab(PaneTab::Checks, cx);
    }

    /// The GitHub page of the item on show. A row without an issue or pull
    /// request (a release) links to its repository.
    fn url(&self) -> Option<String> {
        let (repo, number, is_pr) = match (&self.shown.detail, &self.item) {
            (Some(detail), _) => (&detail.row().repo, Some(detail.row().number), detail.row().is_pr),
            (None, Some(row)) => (&row.repo, row.number, row.is_pr),
            (None, None) => return None,
        };
        (!repo.is_empty()).then(|| github_url(repo, number, is_pr))
    }

    pub(crate) fn open_on_github(&mut self, _: &OpenOnGitHub, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.url() {
            cx.open_url(&url);
        }
    }

    pub(crate) fn copy_link(&mut self, _: &CopyLink, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.url() {
            cx.write_to_clipboard(ClipboardItem::new_string(url));
        }
    }

    /// What the pane says without details.
    fn empty_text(&self) -> &'static str {
        match self.target {
            None => "This notification has no cached issue or pull request.",
            Some(_) if self.shown.failed => "Could not read the local cache.",
            Some(_) if self.shown.missing => "This item is not in the local cache.",
            // Loading takes a frame or two; show no text that would flash.
            Some(_) => "",
        }
    }

    fn header_extra(&self, cx: &App) -> header::Extra<'_> {
        let back_label = self
            .standalone
            .then(|| cx.try_global::<NavContext>().and_then(|n| n.back_label.clone()))
            .flatten();
        header::Extra {
            url: self.url(),
            assignees: &self.shown.assignees,
            labels_pending: self.field_pending(pickers::PickerKind::Labels),
            assignees_pending: self.field_pending(pickers::PickerKind::Assignees),
            back_label,
        }
    }

}

impl Render for ReadingPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key_ctx = if self.standalone { "Reading StandaloneReading" } else { "Reading" };
        let root = v_flex()
            .key_context(key_ctx)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::approve))
            .on_action(cx.listener(Self::reply))
            .on_action(cx.listener(Self::toggle_state))
            .on_action(cx.listener(Self::edit_labels))
            .on_action(cx.listener(Self::edit_assignees))
            .on_action(cx.listener(Self::done))
            .on_action(cx.listener(Self::snooze))
            .on_action(cx.listener(Self::next_file))
            .on_action(cx.listener(Self::prev_file))
            .on_action(cx.listener(Self::toggle_viewed))
            .on_action(cx.listener(Self::start_merge))
            .on_action(cx.listener(Self::show_conversation))
            .on_action(cx.listener(Self::show_files))
            .on_action(cx.listener(Self::show_commits))
            .on_action(cx.listener(Self::show_checks))
            .on_action(cx.listener(Self::toggle_diff))
            .on_action(cx.listener(Self::leave_reading))
            .on_action(cx.listener(Self::open_on_github))
            .on_action(cx.listener(Self::copy_link))
            .size_full();
        if self.item.is_none() && self.target.is_none() {
            return root.child(super::empty_state(&["Select an item"], cx));
        }
        let root = root
            .child(header::render(self.item.as_ref(), self.shown.detail.as_ref(), self.header_extra(cx), cx))
            .children(self.action_bar(cx))
            .children(self.picker_box(cx));
        let Some(detail) = &self.shown.detail else {
            return root.child(super::empty_state(&[self.empty_text()], cx));
        };
        bench::ready("item", window, cx);
        let body = match (self.shown.tab, detail.pr()) {
            (PaneTab::Files, Some(_)) => match &self.shown.files {
                Some(files) => files.clone().into_any_element(),
                None => super::empty_state(&[], cx).into_any_element(),
            },
            (_, Some(pr)) => v_flex()
                .size_full()
                .children(self.pr_strips(pr, cx))
                .child(div().flex_1().min_h_0().child(self.shown.conversation.render(cx)))
                .into_any_element(),
            _ => self.shown.conversation.render(cx),
        };
        root.child(div().flex_1().min_h_0().child(body))
            .children(self.reply_box(cx))
    }
}
