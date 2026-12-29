//! Keeps the item on show fresh. GitHub does not move an item's `updatedAt`
//! when a check run ends or the item can be merged again, so the sync of its
//! repository does not see that.
//!
//! The pane asks for its item when the user opens it, and again and again
//! while checks run. It asks from `render`: only the pane on show is drawn, so
//! a cached view behind another one asks for nothing.

#[cfg(test)]
mod tests;

use std::time::Duration;

use fl_types::{CheckState, IssueState};
use gpui_kit::{Context, Task, Window};

use super::{Detail, ReadingPane};

/// An item fetched less than this many seconds ago is fresh when it opens.
const FRESH: i64 = 60;
/// How often the pane asks while the checks of an open pull request run. One
/// ask costs 1 of the 5,000 GraphQL points of an hour.
pub(super) const CHECKS_EVERY: Duration = Duration::from_secs(30);
/// An item is on show this long before the pane asks for it, so moving
/// through a queue asks only for the item it ends on.
pub(super) const SETTLE: Duration = Duration::from_millis(300);

/// When the pane asks GitHub for its item again.
#[derive(Default)]
pub(super) enum Ask {
    #[default]
    No,
    /// After this long. Without the task nothing asks.
    After(Duration, #[expect(dead_code, reason = "held, never read")] Task<()>),
    /// With the next frame that shows the pane.
    Now,
}

impl ReadingPane {
    /// The user came (back) to this item, or wants it fresh `now` (F5).
    pub(crate) fn look(&mut self, now: bool, cx: &mut Context<Self>) {
        self.shown.opened = true;
        if now {
            self.shown.ask = Ask::Now;
        } else {
            self.plan_ask(cx);
        }
        cx.notify();
    }

    /// Decide when to ask next. Runs after each read of the item.
    pub(super) fn plan_ask(&mut self, cx: &mut Context<Self>) {
        if self.shown.detail.is_none() || matches!(self.shown.ask, Ask::Now) {
            return;
        }
        let old = self.shown.fetched_at.is_none_or(|at| fl_sync::now() - at >= FRESH);
        self.shown.opened &= old;
        let after = if self.shown.opened {
            SETTLE
        } else if self.checks_run() {
            CHECKS_EVERY
        } else {
            self.shown.ask = Ask::No;
            return;
        };
        if matches!(self.shown.ask, Ask::After(wait, _) if wait <= after) {
            return;
        }
        let timer = cx.background_executor().timer(after);
        let wait = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.shown.ask = Ask::Now;
                cx.notify();
            });
        });
        self.shown.ask = Ask::After(after, wait);
    }

    /// Checks of the open pull request on show still run. One that failed
    /// already sets the combined state, whatever the others do.
    fn checks_run(&self) -> bool {
        self.shown.detail.as_ref().and_then(Detail::pr).is_some_and(|pr| {
            pr.row.state == IssueState::Open
                && (self.check_state() == Some(CheckState::Pending) || pr.checks.iter().any(|c| c.status != "COMPLETED"))
        })
    }

    /// Ask GitHub if it is time and the window can be seen. The answer comes
    /// as a change of the item; why there is none is in the state of sync.
    pub(super) fn ask_if_due(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((id, _)) = self.target else { return };
        if !matches!(self.shown.ask, Ask::Now) || !window.is_visible() {
            return;
        }
        self.shown.ask = Ask::No;
        self.shown.opened = false;
        let store = self.store.read(cx);
        if store.offline() {
            return;
        }
        let engine = store.sync().clone();
        let answer = store.run(cx, async move { engine.refresh(vec![id]).await });
        self.shown.asking = Some(cx.spawn(async move |this, cx| {
            let answered = matches!(answer.await, Ok(Ok(())));
            // No change comes without an answer, nor with one that has no
            // news, and the checks may still run.
            let _ = this.update(cx, |this, cx| {
                this.shown.asking = None;
                if answered {
                    this.shown.fetched_at = Some(fl_sync::now());
                }
                this.plan_ask(cx);
                cx.notify();
            });
        }));
    }
}
