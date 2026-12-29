//! "Merge all green" dialog: Home's bot PRs that pass every batch rule
//! (`fl_db::queries::queue::merge_batch`), one merge method for all, and
//! one confirm. Nothing is sent before Confirm.
//!
//! On open it fetches the listed PRs from GitHub again; a PR that is no
//! longer green stays in the list, greyed out with its reason, and is left
//! out. After Confirm the merges go out one at a time through the action
//! queue; one toast reports the batch when every merge has finished.
//!
//! Like the sign-in dialog it never closes itself: it emits
//! [`MergeBatchEvent`] and the workspace closes it.

use std::time::Duration;

use fl_db::queries::queue;
use fl_types::{Action, BatchPr, IssueId, MergeMethod};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AsyncApp, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity, Window,
    actions, div, px,
};

use crate::store::Store;
use crate::parts::{Floating as _, dialog_title, segment, segments};
use crate::theme::{ActivePalette as _, RADIUS, TextScale as _, scaled};

#[cfg(test)]
pub(crate) mod tests;

actions!(merge_batch, [CloseMergeBatch, ConfirmMergeBatch]);

/// Each method with the id and the label of its button.
const METHODS: [(MergeMethod, &str, &str); 3] = [
    (MergeMethod::Merge, "merge-batch-method-merge", "Merge commit"),
    (MergeMethod::Squash, "merge-batch-method-squash", "Squash"),
    (MergeMethod::Rebase, "merge-batch-method-rebase", "Rebase"),
];

/// How often the result toast checks whether the batch has finished.
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseMergeBatch, Some("MergeBatch")),
        KeyBinding::new("enter", ConfirmMergeBatch, Some("MergeBatch")),
    ]);
}

pub enum MergeBatchEvent {
    /// Cancel, `Esc`, or the batch was queued.
    Close,
}

impl EventEmitter<MergeBatchEvent> for MergeBatch {}

pub struct MergeBatch {
    store: Entity<Store>,
    ids: Vec<IssueId>,
    rows: Vec<BatchPr>,
    method: MergeMethod,
    /// The PRs are being fetched from GitHub again.
    refreshing: bool,
    message: Option<SharedString>,
    focus: FocusHandle,
}

/// The result toast's text for `total` merges of which `failed` failed.
pub fn result_text(total: usize, failed: usize, error: Option<&str>) -> String {
    let merged = total - failed;
    if failed == 0 {
        if total == 1 { "Merged 1 pull request.".into() } else { format!("Merged {total} pull requests.") }
    } else {
        format!("Merged {merged} of {total}. {failed} failed: {}", error.unwrap_or("unknown error"))
    }
}

impl MergeBatch {
    pub fn new(store: Entity<Store>, ids: Vec<IssueId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let db = store.read(cx).db().clone();
        let read_only = store.read(cx).read_only();
        let read_ids = ids.clone();
        let (rows, method) = db
            .read(|c| {
                let rows = queue::merge_batch(c, &read_ids)?;
                let repos: Vec<i64> = rows.iter().map(|r| r.repo_id).collect();
                Ok((rows, queue::batch_method(c, &repos)?))
            })
            .unwrap_or((Vec::new(), MergeMethod::Merge));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self { store, ids, rows, method, refreshing: false, message: None, focus };
        if !read_only {
            this.refresh(cx);
        }
        this
    }

    /// Fetch the PRs from GitHub, then read the rules again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshing = true;
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let ids = self.ids.clone();
        let task = store.run(cx, async move { engine.refresh(ids).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                this.message = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(format!("Could not check on GitHub: {e}. The list shows cached data.").into()),
                    Err(e) => Some(format!("Could not check on GitHub: {e}. The list shows cached data.").into()),
                };
                this.reread(cx);
            });
        })
        .detach();
    }

    fn reread(&mut self, cx: &mut Context<Self>) {
        let ids = self.ids.clone();
        let task = self.store.read(cx).read(cx, move |c| queue::merge_batch(c, &ids));
        cx.spawn(async move |this, cx| {
            if let Ok(rows) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.rows = rows;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn green(&self) -> impl Iterator<Item = &BatchPr> {
        self.rows.iter().filter(|r| r.blocker.is_none())
    }

    pub(crate) fn green_count(&self) -> usize {
        self.green().count()
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> &[BatchPr] {
        &self.rows
    }

    #[cfg(test)]
    pub(crate) fn refreshing(&self) -> bool {
        self.refreshing
    }

    pub(crate) fn set_method(&mut self, method: MergeMethod, cx: &mut Context<Self>) {
        self.method = method;
        cx.notify();
    }

    fn close(&mut self, _: &CloseMergeBatch, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(MergeBatchEvent::Close);
    }

    fn on_confirm(&mut self, _: &ConfirmMergeBatch, _: &mut Window, cx: &mut Context<Self>) {
        self.confirm(cx);
    }

    /// Queue one merge per green PR, remember the method for each repo, and
    /// close. A detached task shows the result toast when all have finished.
    pub(crate) fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        let green: Vec<&BatchPr> = self.green().collect();
        if green.is_empty() {
            return;
        }
        let method = self.method;
        let mut repos: Vec<i64> = green.iter().map(|r| r.repo_id).collect();
        repos.dedup();
        let prs: Vec<IssueId> = green.iter().map(|r| r.issue_id).collect();
        let actions: Vec<Action> = prs.iter().map(|&pr_id| Action::Merge { pr_id, method }).collect();
        Store::save_merge_method(&self.store, repos, method, cx);
        let store = self.store.read(cx);
        let engine = store.sync().clone();
        let task = store.run(cx, async move { engine.enqueue_all(actions).await });
        // The store it was queued on, also after a switch to another account.
        // Weak: a removed account must not stay open for its report.
        let store = self.store.downgrade();
        cx.spawn(async move |_, cx| report(&store, task.await, prs, cx).await).detach();
        cx.emit(MergeBatchEvent::Close);
    }
}

/// Wait until every queued merge is done or failed, then show one toast. A
/// merge the user took back in the tray does not count.
async fn report(
    store: &WeakEntity<Store>,
    queued: Result<fl_sync::Result<fl_sync::queue::Batch>, tokio::task::JoinError>,
    prs: Vec<IssueId>,
    cx: &mut AsyncApp,
) {
    let mut total = prs.len();
    let batch = match queued {
        Ok(Ok(batch)) => batch,
        Ok(Err(e)) => return notice(store, result_text(total, total, Some(&e.to_string())), cx),
        Err(e) => return notice(store, result_text(total, total, Some(&e.to_string())), cx),
    };
    let (mut failed, mut error) = (batch.failed, batch.first_error);
    if !batch.ids.is_empty() {
        loop {
            cx.background_executor().timer(PROGRESS_EVERY).await;
            let ids = batch.ids.clone();
            let task = cx.update(|cx| {
                let store = store.upgrade()?;
                let store = store.read(cx);
                let engine = store.sync().clone();
                Some(store.run(cx, async move { engine.progress(ids).await }))
            });
            // The account was removed: no toast.
            let Some(task) = task else { return };
            match task.await {
                Ok(Ok(p)) if p.pending == 0 => {
                    failed += p.failed;
                    error = error.or(p.first_error);
                    // Now, not before: until then a merge shows as done here.
                    let merged = cx.update(|cx| {
                        Some(store.upgrade()?.read(cx).read(cx, move |c| queue::merge_batch(c, &prs)))
                    });
                    let Some(merged) = merged else { return };
                    let Ok(rows) = merged.await else { return };
                    total = failed + rows.iter().filter(|r| r.blocker.as_deref() == Some("Merged")).count();
                    break;
                }
                Ok(Ok(_)) => {}
                // The database went away (app closing): no toast.
                _ => return,
            }
        }
    }
    if total > 0 {
        notice(store, result_text(total, failed, error.as_deref()), cx);
    }
}

fn notice(store: &WeakEntity<Store>, text: String, cx: &mut AsyncApp) {
    if let Some(store) = store.upgrade() {
        cx.update(|cx| Store::notice(&store, text, cx));
    }
}

impl Render for MergeBatch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let count = self.green_count();
        let status = if self.refreshing {
            Some(SharedString::from("Checking each pull request on GitHub\u{2026}"))
        } else {
            self.message.clone()
        };
        let methods = segments(&p).w(scaled(310.)).children(METHODS.map(|(method, id, label)| {
            segment(id, label, self.method == method, &p, cx.listener(move |this, _, _, cx| this.set_method(method, cx)))
        }));
        let list = v_flex()
            .id("merge-batch-list")
            .max_h(px(320.))
            .overflow_y_scroll()
            .py_1()
            .border_1()
            .border_color(p.edge)
            .rounded(RADIUS)
            .bg(p.surface)
            .children(self.rows.iter().map(|r| {
                let blocked = r.blocker.is_some();
                h_flex()
                    .id(("merge-batch-row", r.issue_id as u64))
                    .test_support()
                    .px_3()
                    .py(px(6.))
                    .gap_2()
                    .items_center()
                    .when(blocked, |d| d.text_color(p.text_faint))
                    .child(div().flex_none().text_color(if blocked { p.text_faint } else { p.text_muted }).child(format!("{}#{}", r.repo, r.number)))
                    .child(div().flex_1().min_w_0().truncate().child(r.title.clone()))
                    .when_some(r.author.clone(), |d, a| d.child(div().flex_none().text_color(p.text_faint).child(a)))
                    .when_some(r.blocker.clone(), |d, b| {
                        d.child(div().id(("merge-batch-blocker", r.issue_id as u64)).test_support().flex_none().child(b))
                    })
            }));
        let label = if count == 1 { "Merge 1 pull request".to_string() } else { format!("Merge {count} pull requests") };
        v_flex()
            .id("merge-batch")
            .key_context("MergeBatch")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::on_confirm))
            .w(px(620.))
            .p_5()
            .gap_3()
            .floating(&p)
            .text_body()
            .child(dialog_title("Merge all green", &p))
            .child(div().text_color(p.text_muted).child(
                "Bot pull requests on your repos with every check passed, no conflicts and no requested changes. \
                 They merge one at a time; one that GitHub rejects does not stop the rest.",
            ))
            .child(list)
            .when_some(status, |d, s| d.child(div().id("merge-batch-status").test_support().text_color(p.text_muted).child(s)))
            .child(
                // At a large text size the buttons go below the methods.
                h_flex().flex_wrap().gap_2().child(methods.flex_none()).child(
                    h_flex()
                        .ml_auto()
                        .gap_2()
                        .child(
                            Button::new("merge-batch-cancel")
                                .small()
                                .ghost()
                                .label("Cancel")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(MergeBatchEvent::Close))),
                        )
                        .child(
                            Button::new("merge-batch-confirm")
                                .small()
                                .primary()
                                .label(label)
                                .disabled(self.refreshing || count == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                        ),
                ),
            )
    }
}
