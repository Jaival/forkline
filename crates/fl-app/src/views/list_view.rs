//! A queue beside a reading pane, in one dock panel.

use std::rc::Rc;
use std::time::Duration;

use fl_types::{Action, QueueKind, QueueQuery, QueueRow, Scope};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, resize_handle_appearance};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Task, TestSupportExt as _, Window, div, px,
};

use super::Built;
use super::home;
use super::queue::{FocusFilter, Queue, QueueEvent, SaveView, ToggleGrouped};
use super::reading::{
    Approve, CopyLink, Done, EditAssignees, EditLabels, LeaveDiff, NextFile, OpenOnGitHub, PrevFile, ReadingPane, Reply, ShowChecks,
    ShowCommits, ShowConversation, ShowFiles, Snooze, StartMerge, ToggleDiff, ToggleState, ToggleViewed,
};
use crate::store::{self, Store};
use crate::parts::sheet;
use crate::theme::{ActivePalette as _, RADIUS_LG, ROW_INSET, ROW_PADDING, SHEET_MARGIN, TextScale as _};
use crate::view_ref::ViewRef;
use crate::workspace::{NavWidth, OpenView, is_narrow};

/// An Inbox row counts as read once it stays selected this long, so j / k
/// skimming does not mark rows read on GitHub.
pub(crate) const READ_AFTER: Duration = Duration::from_millis(1500);

/// The list is never narrower, nor can a drag make it wider.
const LIST_MIN: f32 = 280.;
const LIST_MAX: f32 = 640.;
/// The reading pane's width that the starting list width and a drag leave.
const READING_START: f32 = 420.;
const READING_MIN: f32 = 320.;

/// Width of the list in a view with `pane` px for it and the reading pane: `wanted`, less while the reading
/// pane has under `READING_START`. A width the user dragged wins as long as
/// `READING_MIN` is left.
fn list_width(pane: f32, wanted: f32, dragged: Option<f32>) -> f32 {
    match dragged {
        Some(width) => width.min(pane - READING_MIN).max(LIST_MIN),
        None => (pane - READING_START).clamp(LIST_MIN, wanted),
    }
}

pub struct ListView {
    store: Entity<Store>,
    pub(super) queue: Entity<Queue>,
    pub(super) reading: Entity<ReadingPane>,
    /// Home: how many repos the first sync pinned, until the note is closed.
    pub(super) pin_note: Option<u32>,
    /// Inbox: marks the selected row read after `READ_AFTER`; a new
    /// selection drops it.
    _read_timer: Option<Task<()>>,
    _subscription: Subscription,
    /// Home: auto-pin runs during the first sync, after Home opened.
    _store: Option<Subscription>,
    /// Starting width of the list beside the reading pane, given the room.
    wanted: f32,
    /// The width the user dragged the list to.
    dragged: Option<f32>,
    /// Width of the whole view (list and reading pane) as last laid out.
    pane: f32,
    /// The list's width, and the kit's state that holds it. The kit takes a
    /// width only for a new state, so another width gets another state.
    width: f32,
    panes: Entity<ResizableState>,
}

impl ListView {
    pub fn build(store: Entity<Store>, query: QueueQuery, title: SharedString, window: &mut Window, cx: &mut App) -> Built {
        let inbox = query.kind == QueueKind::Inbox;
        let kind = query.kind;
        let queue = cx.new(|cx| Queue::new(store.clone(), query, title, window, cx));
        let focus = queue.read(cx).focus.clone();
        let reading = cx.new(|cx| ReadingPane::new(store.clone(), inbox, Some(queue.clone()), cx));
        let pin_note = if kind == QueueKind::Home {
            store.read(cx).db().read(home::read_auto_pin_note).ok().flatten()
        } else {
            None
        };
        let view = cx.new(|cx| {
            let _subscription = cx.subscribe(&queue, move |this: &mut Self, _, ev: &QueueEvent, cx| {
                let QueueEvent::Selected(row) = ev;
                this._read_timer = None;
                if let Some(row) = row
                    && inbox
                    && row.unread
                {
                    let row = row.clone();
                    this._read_timer = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(READ_AFTER).await;
                        let _ = this.update(cx, |this, cx| mark_read(&this.store.clone(), &row, cx));
                    }));
                }
                this.reading.update(cx, |reading, cx| reading.set_item(row.clone(), cx));
            });
            let _store = (kind == QueueKind::Home).then(|| {
                store::on_change(cx, &store, Scope::REPOS, |this: &mut Self, cx| {
                    this.pin_note = this.store.read(cx).db().read(home::read_auto_pin_note).ok().flatten();
                    cx.notify();
                })
            });
            // Home is the main view: its rows carry reasons, so give the
            // list more room.
            let wanted = if kind == QueueKind::Home { 520. } else { 380. };
            Self {
                store,
                queue,
                reading,
                pin_note,
                _read_timer: None,
                _subscription,
                _store,
                wanted,
                dragged: None,
                pane: 0.,
                width: wanted,
                panes: cx.new(|_| ResizableState::default()),
            }
        });
        crate::bench::list_built(kind, view.clone().into(), cx);
        Built { view: view.into(), focus }
    }
}

/// Reading a notification marks it read, on GitHub too (through the action
/// queue). A bench run leaves its database alone.
fn mark_read(store: &Entity<Store>, row: &QueueRow, cx: &mut App) {
    let store = store.read(cx);
    if store.read_only() {
        return;
    }
    let engine = store.sync().clone();
    let id = row.key.clone();
    store.run(cx, async move { engine.enqueue(Action::NotificationRead { id }).await }).detach();
}

impl ListView {
    /// Close the auto-pin note for good.
    fn close_pin_note(&mut self, cx: &mut Context<Self>) {
        self.pin_note = None;
        self.store.read(cx).save_settings(vec![(home::AUTO_PIN_NOTE, None)], cx);
        cx.notify();
    }

    /// Fit the list to the width of the view. Before the first layout that is
    /// the window without the nav.
    fn fit_list(&mut self, window: &Window, cx: &mut Context<Self>) {
        let measured = f32::from(self.panes.read(cx).container_size());
        if measured > 0. {
            self.pane = measured;
        } else if self.pane == 0. {
            let nav = cx.try_global::<NavWidth>().copied().unwrap_or_default();
            self.pane = f32::from(window.viewport_size().width) - nav.0;
        }
        let width = list_width(self.pane - SHEET_MARGIN, self.wanted, self.dragged);
        if width != self.width {
            self.width = width;
            self.panes = cx.new(|_| ResizableState::default());
        }
    }

    fn pin_note_element(&self, count: u32, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette();
        h_flex()
            .id("home-pin-note")
            .test_support()
            .flex_none()
            .ml(px(ROW_INSET))
            .mr(px(SHEET_MARGIN))
            .mb(px(8.))
            .pl(px(ROW_PADDING))
            .pr(px(6.))
            .py(px(6.))
            .gap(px(8.))
            .items_center()
            .rounded(RADIUS_LG)
            .border_1()
            .border_color(p.edge)
            .bg(p.raised)
            .text_secondary()
            .child(div().flex_1().min_w_0().child(home::auto_pin_text(count)))
            .child(
                Button::new("home-pin-change")
                    .ghost()
                    .small()
                    .label("Change\u{2026}")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenView(ViewRef::Repos)), cx)),
            )
            .child(
                Button::new("home-pin-close")
                    .ghost()
                    .small()
                    .label("\u{d7}")
                    .tooltip("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.close_pin_note(cx))),
            )
    }

    // The queue holds the focus; the action keys act on the item on show.
    fn approve(&mut self, a: &Approve, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.approve(a, window, cx));
    }

    fn reply(&mut self, a: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.reply(a, window, cx));
    }

    fn toggle_state(&mut self, a: &ToggleState, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.toggle_state(a, window, cx));
    }

    fn edit_labels(&mut self, a: &EditLabels, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.edit_labels(a, window, cx));
    }

    fn edit_assignees(&mut self, a: &EditAssignees, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.edit_assignees(a, window, cx));
    }

    fn done(&mut self, a: &Done, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.done(a, window, cx));
    }

    fn snooze(&mut self, a: &Snooze, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.snooze(a, window, cx));
    }

    fn next_file(&mut self, a: &NextFile, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.next_file(a, window, cx));
    }

    fn prev_file(&mut self, a: &PrevFile, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.prev_file(a, window, cx));
    }

    fn toggle_viewed(&mut self, a: &ToggleViewed, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.toggle_viewed(a, window, cx));
    }

    fn start_merge(&mut self, a: &StartMerge, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.start_merge(a, window, cx));
    }

    fn show_conversation(&mut self, a: &ShowConversation, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.show_conversation(a, window, cx));
    }

    fn show_files(&mut self, a: &ShowFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.show_files(a, window, cx));
    }

    fn show_commits(&mut self, a: &ShowCommits, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.show_commits(a, window, cx));
    }

    fn show_checks(&mut self, a: &ShowChecks, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.show_checks(a, window, cx));
    }

    fn toggle_diff(&mut self, a: &ToggleDiff, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.toggle_diff(a, window, cx));
    }

    fn leave_diff(&mut self, a: &LeaveDiff, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.leave_diff(a, window, cx));
    }

    fn open_on_github(&mut self, a: &OpenOnGitHub, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.open_on_github(a, window, cx));
    }

    fn copy_link(&mut self, a: &CopyLink, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.update(cx, |pane, cx| pane.copy_link(a, window, cx));
    }

    // `/` and Save view work from the reading pane too; the queue owns the bar.
    fn focus_filter(&mut self, a: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        // The queue comes back first.
        self.reading.update(cx, |pane, cx| pane.show_conversation(&ShowConversation, window, cx));
        self.queue.update(cx, |queue, cx| queue.focus_filter(a, window, cx));
    }

    fn save_view(&mut self, a: &SaveView, window: &mut Window, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.save_view(a, window, cx));
    }

    fn toggle_grouped(&mut self, a: &ToggleGrouped, window: &mut Window, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.toggle_grouped(a, window, cx));
    }
}

/// The kit's handle between the list and the sheet, but with no line until the
/// mouse is on it.
fn quiet_handle() -> ResizeHandleRenderer {
    let kit = resize_handle_appearance();
    Rc::new(move |handle, window, cx| match handle.state() {
        ResizeHandleState::Idle => Some(div().into_any_element()),
        _ => kit(handle, window, cx),
    })
}

impl Render for ListView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fit_list(window, cx);
        let widest = (self.pane - SHEET_MARGIN - READING_MIN).clamp(LIST_MIN, LIST_MAX);
        let this = cx.weak_entity();
        let p = *cx.palette();
        let files = self.reading.read(cx).files_on_show();
        let content = if files.is_some() && is_narrow(window) {
            // The reading pane opens the file list over the diff.
            sheet(self.reading.clone(), &p).into_any_element()
        } else {
            let list = match &files {
                Some(files) => {
                    let back = self.queue.read(cx).title.clone();
                    files.update(cx, |files, cx| files.file_list(back, p.surface, cx))
                }
                None => self.queue.clone().into_any_element(),
            };
            h_resizable("list-view")
                .with_state(&self.panes)
                // Once per drag, at its end.
                .on_resize(move |panes, _, cx| {
                    let width = f32::from(panes.read(cx).sizes()[0]);
                    let _ = this.update(cx, |this, _| {
                        this.dragged = Some(width);
                        this.width = width;
                    });
                })
                .child(
                    resizable_panel().size(px(self.width)).size_range(px(LIST_MIN)..px(widest)).fixed().child(list),
                )
                .child(resizable_panel().child(sheet(self.reading.clone(), &p)))
                .with_handle_appearance(quiet_handle())
                .into_any_element()
        };
        div()
            .size_full()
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
            .on_action(cx.listener(Self::leave_diff))
            .on_action(cx.listener(Self::open_on_github))
            .on_action(cx.listener(Self::copy_link))
            .on_action(cx.listener(Self::focus_filter))
            .on_action(cx.listener(Self::save_view))
            .on_action(cx.listener(Self::toggle_grouped))
            .child(
                v_flex()
                    .size_full()
                    .when_some(self.pin_note, |d, count| d.child(self.pin_note_element(count, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            // The keys of the diff work from the file list too.
                            .when(files.is_some(), |d| d.key_context("DiffView").track_focus(&self.queue.read(cx).focus))
                            .child(content),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, point, size};

    use super::*;
    use crate::test_support::{active, open};
    use crate::theme::{RAIL_WIDTH, SIDEBAR_WIDTH};

    #[test]
    fn the_list_leaves_room_for_the_reading_pane() {
        let beside_rail = |window: f32| window - RAIL_WIDTH - SHEET_MARGIN;
        let beside_sidebar = |window: f32| window - SIDEBAR_WIDTH - SHEET_MARGIN;
        assert_eq!(list_width(beside_rail(800.), 520., None), 316.);
        assert_eq!(list_width(beside_sidebar(1000.), 520., None), 360.);
        assert_eq!(list_width(beside_sidebar(1100.), 520., None), 460.);
        assert_eq!(list_width(beside_sidebar(1400.), 520., None), 520.);
        assert_eq!(list_width(500., 380., None), 280.);
        // A dragged width.
        assert_eq!(list_width(beside_sidebar(1400.), 380., Some(600.)), 600.);
        assert_eq!(list_width(beside_rail(800.), 380., Some(600.)), 416.);
        assert_eq!(list_width(500., 380., Some(600.)), 280.);
    }

    fn resize(cx: &mut TestAppContext, handle: AnyWindowHandle, width: f32) {
        cx.simulate_window_resize(handle, size(px(width), px(600.)));
        // The second frame uses the width the first one measured.
        for _ in 0..2 {
            cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn the_list_follows_the_window_and_keeps_a_dragged_width(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        let list = active::<ListView>(cx, handle, &ws);
        let widths = |cx: &mut TestAppContext| {
            cx.read(|cx| list.read(cx).panes.read(cx).sizes().iter().map(|w| f32::from(*w).round()).collect::<Vec<_>>())
        };
        resize(cx, handle, 1400.);
        assert_eq!(widths(cx)[0], 380.);
        resize(cx, handle, 800.);
        let pane = cx.read(|cx| list.read(cx).pane);
        assert_eq!(pane, 800. - RAIL_WIDTH, "the window less the rail");
        assert_eq!(widths(cx)[0], pane - SHEET_MARGIN - READING_START);
        resize(cx, handle, 1000.);
        assert_eq!(widths(cx)[0], 1000. - SIDEBAR_WIDTH - SHEET_MARGIN - READING_START);
        resize(cx, handle, 1400.);
        assert_eq!(widths(cx)[0], 380., "back to the starting width");

        // Drag the divider 150 px to the right.
        let at = cx.read(|cx| list.read(cx).panes.read(cx).sizes()[0]) + px(SIDEBAR_WIDTH);
        cx.update_window(handle, |_, window, cx| {
            window.drag(point(at, px(300.)), point(at + px(150.), px(300.)), cx);
            window.render_frame(cx);
        })
        .unwrap();
        let dragged = widths(cx)[0];
        assert!((525. ..=535.).contains(&dragged), "dragged to {dragged}");
        resize(cx, handle, 1300.);
        assert_eq!(widths(cx)[0], dragged);
        resize(cx, handle, 800.);
        assert_eq!(widths(cx)[0], pane - SHEET_MARGIN - READING_MIN);
        resize(cx, handle, 1400.);
        assert_eq!(widths(cx)[0], dragged, "it comes back with the room");
    }
}
