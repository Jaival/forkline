//! The work queue: one grouped (or flat), virtualized list behind Inbox, Pull requests,
//! Issues and Review requests. `queue/render.rs` draws it.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fl_db::queries::{queue, repo, sync, views};
use fl_types::{
    Action, PAGE_MAX, QueueGroup, QueueKind, QueueQuery, QueueRow, SavedView, Scope,
};
use gpui_kit::base::VirtualListScrollHandle;
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Pixels, ScrollStrategy, SharedString, Size,
    Subscription, Task, WeakEntity, Window, actions, point, px, size,
};
use rusqlite::Connection;

use super::rows::{self, Fetch, HasRows, RowActions, Rows};
use crate::motion::{ALL_DONE, Once};
use moving::Moving;
use crate::store::{self, Store};
use crate::text::grouped;
use crate::theme::{GROUP_HEADER, ROW_HEIGHT};
use crate::view_ref::ViewRef;
use crate::workspace::{SaveLayout, SetViewRef};

mod moving;
mod render;
pub use render::repo_filter_menu;

actions!(queue, [SelectNext, SelectPrev, OpenSelected, FocusFilter, SaveView, ToggleGrouped]);

pub enum QueueEvent {
    Selected(Option<QueueRow>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Header(QueueGroup),
    /// Index into the items of `Queue::rows`.
    Row(usize),
    /// Index into the copies of `Queue::moving`, of what is on its way out.
    Gone(usize),
}

/// One header before the first row of each group. Rows arrive ordered by
/// group. `flat`: rows only, no headers. A `collapsed` group keeps its header
/// and hides its rows.
fn flatten(rows: &[QueueRow], flat: bool, collapsed: &HashSet<QueueGroup>) -> Vec<Item> {
    if flat {
        return (0..rows.len()).map(Item::Row).collect();
    }
    let mut items = Vec::with_capacity(rows.len() + QueueGroup::ALL.len());
    let mut group = None;
    for (ix, row) in rows.iter().enumerate() {
        if group != Some(row.group) {
            group = Some(row.group);
            items.push(Item::Header(row.group));
        }
        if !collapsed.contains(&row.group) {
            items.push(Item::Row(ix));
        }
    }
    items
}

/// The notice when only `sent` of `total` "Done all" actions went in.
fn done_failed_text(sent: usize, total: usize, error: &str) -> String {
    let failed = total - sent;
    format!("Marked {sent} of {total} done. {failed} failed: {error}")
}

/// How long "Done all" and Approve wait before they send, so Undo can take
/// them back: GitHub has no way to restore a done notification, and a review
/// notifies the author at once.
pub(super) const UNDO_DONE: Duration = Duration::from_secs(6);

/// What the queue shows beside its rows.
struct Totals {
    counts: Vec<(QueueGroup, u32)>,
    /// The pinned repos whose first deep sync ended, and all of them.
    synced: (u32, u32),
    /// Home: the green bot PRs of "Waiting on me" (Merge all green).
    green: Vec<i64>,
    /// The unread rows of the Inbox; 0 for another queue.
    unread: u32,
}

/// The totals under the `/` filter text.
fn totals(conn: &Connection, query: &QueueQuery, filter: &str) -> rusqlite::Result<Totals> {
    let cond = fl_search::queue_filter(conn, filter, query.kind)?;
    let green = if query.kind == QueueKind::Home {
        let ids = queue::merge_candidates(conn, query, cond.as_ref())?;
        queue::merge_batch(conn, &ids)?.into_iter().filter(|p| p.blocker.is_none()).map(|p| p.issue_id).collect()
    } else {
        Vec::new()
    };
    let unread = if query.kind == QueueKind::Inbox {
        let cond = fl_search::queue_filter(conn, UNREAD, query.kind)?;
        queue::counts(conn, query, cond.as_ref())?.iter().map(|(_, n)| n).sum()
    } else {
        0
    };
    Ok(Totals { counts: queue::counts(conn, query, cond.as_ref())?, synced: sync::deep_progress(conn)?, green, unread })
}

/// `(owner/name, id)` of the pinned repositories.
fn pinned_repos(db: &fl_db::Db) -> Rc<Vec<(String, i64)>> {
    let pinned = db.read(repo::pinned).unwrap_or_default();
    Rc::new(pinned.into_iter().map(|r| (format!("{}/{}", r.owner, r.name), r.id)).collect())
}

/// The rows of `query` under the `/` filter text.
fn fetch(query: QueueQuery, filter: String) -> Fetch<QueueRow> {
    Arc::new(move |c, req| {
        let cond = fl_search::queue_filter(c, &filter, query.kind)?;
        queue::page(c, &query, cond.as_ref(), req)
    })
}

pub struct Queue {
    store: Entity<Store>,
    query: QueueQuery,
    pub(super) title: SharedString,
    /// Its `scroll` is for flat lists: this one scrolls with `Queue::scroll`.
    rows: Rows<QueueRow>,
    /// The selected row as last told to the reading pane.
    told: Option<QueueRow>,
    counts: Vec<(QueueGroup, u32)>,
    /// False between a filter change and its counts: show no numbers then.
    counts_ready: bool,
    items: Vec<Item>,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// The rem size `sizes` were measured at; the font size changes it.
    sizes_rem: Pixels,
    scroll: VirtualListScrollHandle,
    pub focus: FocusHandle,
    /// `(owner/name, id)` of the pinned repositories, for the filter.
    repos: Rc<Vec<(String, i64)>>,
    /// The `/` filter text, as typed.
    filter: String,
    input: Entity<InputState>,
    /// A first page for the current filter was applied; the next frame tells the bench.
    filter_applied: bool,
    /// Saved views of every queue kind.
    views: Vec<SavedView>,
    /// Groups whose rows are hidden (Home folds its last two).
    collapsed: HashSet<QueueGroup>,
    /// The pinned repos whose first deep sync ended, and all of them. Until
    /// that is the same number, the reading pane shows it.
    synced: (u32, u32),
    /// Runs from when the last row went, for the page that says so.
    emptied: Option<Once>,
    /// The rows that leave or arrive now.
    moving: Option<Moving>,
    /// The keys Undo brings back with the next read.
    returning: Vec<String>,
    /// Inbox: how many rows arrived above what is on screen, since the list
    /// was last at the top.
    news: usize,
    /// Home: the green bot PRs of "Waiting on me" (Merge all green).
    green: Vec<i64>,
    /// The unread rows of the Inbox, whatever the filter; 0 for another queue.
    unread: u32,
    /// Inbox "Done all": thread ids hidden now and sent when the timer ends,
    /// unless Undo drops the task first.
    pending_done: Vec<String>,
    /// The same in [`crate::undo::Undos`].
    undo: Option<u64>,
    _done_timer: Option<Task<()>>,
    /// A closed list and quit send a waiting "Done all" at once.
    _close: [Subscription; 2],
    _store: [Subscription; 4],
    _input: Subscription,
    /// Rows mark PRs with unsent inline drafts.
    _drafts: Subscription,
}

impl EventEmitter<QueueEvent> for Queue {}

impl HasRows for Queue {
    type Row = QueueRow;

    super::rows::rows_field!();

    fn rows_changed(&mut self, old: Option<Vec<QueueRow>>, cx: &mut Context<Self>) {
        self.rebuild(old.as_deref(), cx);
        self.tell_selected(cx);
    }
}

impl RowActions for Queue {
    fn open_ref(&self, row: &QueueRow) -> Option<ViewRef> {
        let id = row.issue_id?;
        Some(if row.is_pr { ViewRef::Pr { id } } else { ViewRef::Issue { id } })
    }

    fn menu(&self, row: &QueueRow, menu: PopupMenu, view: &WeakEntity<Self>, cx: &App) -> PopupMenu {
        let viewer = self.store.read(cx).db().read(fl_sync::sync::viewer).ok().flatten();
        let own = viewer.is_some_and(|v| row.author.as_ref() == Some(&v.login));
        render::row_menu(self.query.kind, row, own, menu, view)
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let place = |row: usize| self.items.iter().position(|item| *item == Item::Row(row));
        let from = self.rows.selected.and_then(place);
        if let Some(to) = place(ix) {
            self.rows.glide(from, to, cx);
        }
        self.rows.selected = Some(ix);
        self.tell_selected(cx);
    }
}

impl Queue {
    pub fn new(store: Entity<Store>, query: QueueQuery, title: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Read synchronously: the first frame must have rows.
        let mut rows = Rows::new(store.clone(), fetch(query, String::new()), PAGE_MAX, |a: &QueueRow, b| a.key == b.key);
        let first_totals = rows.load_now_with(cx, |c| totals(c, &query, ""));
        let db = store.read(cx).db().clone();
        let repos = pinned_repos(&db);
        let saved = db.read(views::list).unwrap_or_default();
        let subscriptions = [
            store::on_change(cx, &store, Scope::INBOX | Scope::ISSUES | Scope::PR, Self::reload),
            store::on_change(cx, &store, Scope::VIEWS, |this, cx| {
                this.views = this.store.read(cx).db().read(views::list).unwrap_or_default();
                cx.notify();
            }),
            store::on_change(cx, &store, Scope::REPOS, |this, cx| {
                this.repos = pinned_repos(this.store.read(cx).db());
                cx.notify();
            }),
            // "Still syncing" ends with the first sync, also of an empty repo.
            store::on_change(cx, &store, Scope::SYNC, |this, cx| {
                if this.syncing() {
                    this.reload(cx);
                }
            }),
        ];
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter: is:open author:@me label:bug text"));
        let input_subscription = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let text = input.read(cx).value().to_string();
                this.change_filter(text, cx);
            }
            InputEvent::PressEnter { .. } => window.focus(&this.focus, cx),
            _ => {}
        });
        let mut this = Self {
            query,
            title,
            rows,
            told: None,
            counts: Vec::new(),
            counts_ready: false,
            items: Vec::new(),
            sizes: Rc::default(),
            sizes_rem: crate::theme::TEXT_BODY,
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle(),
            repos,
            filter: String::new(),
            input,
            filter_applied: false,
            views: saved,
            collapsed: if query.kind == QueueKind::Home {
                QueueGroup::ALL.into_iter().filter(|g| g.starts_collapsed()).collect()
            } else {
                HashSet::new()
            },
            synced: (0, 0),
            emptied: None,
            moving: None,
            returning: Vec::new(),
            news: 0,
            green: Vec::new(),
            unread: 0,
            pending_done: Vec::new(),
            undo: None,
            _done_timer: None,
            _close: [
                cx.on_release(|this, cx| this.flush_done_now(cx)),
                cx.on_app_quit(|this, cx| {
                    this.flush_done_now(cx);
                    std::future::ready(())
                }),
            ],
            _store: subscriptions,
            _input: input_subscription,
            _drafts: cx.observe(&store.read(cx).drafts().clone(), |_, _, cx| cx.notify()),
            store,
        };
        this.set_totals(first_totals);
        this.rebuild(None, cx);
        this
    }

    /// `None`: the read failed, so there are no counts to show.
    fn set_totals(&mut self, totals: Option<Totals>) {
        self.counts_ready = totals.is_some();
        if let Some(totals) = totals {
            self.counts = totals.counts;
            self.synced = totals.synced;
            self.green = totals.green;
            self.unread = totals.unread;
        }
    }

    /// Tell the reading pane when the selected row is another one or changed.
    fn tell_selected(&mut self, cx: &mut Context<Self>) {
        let row = self.rows.selected_row();
        if row != self.told.as_ref() {
            self.told = row.cloned();
            cx.emit(QueueEvent::Selected(self.told.clone()));
            cx.notify();
        }
    }

    /// `old`: the rows that the present ones replace in the same list. What
    /// left and arrived since shows (see [`Self::change`]).
    fn rebuild(&mut self, old: Option<&[QueueRow]>, cx: &App) {
        if !self.pending_done.is_empty() {
            let selected = self.rows.selected_row().map(|r| r.key.clone());
            self.rows.items.retain(|r| !self.pending_done.contains(&r.key));
            self.rows.selected = selected.and_then(|key| self.rows.items.iter().position(|r| r.key == key));
        }
        if !self.rows.items.is_empty() {
            self.emptied = None;
        } else if self.items.iter().any(|item| !matches!(item, Item::Gone(_))) {
            self.emptied = Some(Once::new(ALL_DONE));
        }
        let items = flatten(&self.rows.items, self.query.flat, &self.collapsed);
        match old {
            Some(old) => self.change(old, items, cx),
            None => self.items = self.with_copies(items),
        }
        self.measure();
    }

    /// `items` and the copies of what is on its way out.
    fn with_copies(&self, items: Vec<Item>) -> Vec<Item> {
        match &self.moving {
            Some(moving) => moving.place(items, &self.rows.items),
            None => items,
        }
    }

    /// Show `items` of the present rows instead of those of `old`. A few rows
    /// that leave or arrive move; what is on screen in a scrolled list stays
    /// where it is, and nothing above it moves.
    fn change(&mut self, old: &[QueueRow], items: Vec<Item>, cx: &App) {
        let back = std::mem::take(&mut self.returning);
        let moving::Diff { stays, mut came } = moving::diff(&self.items, old, &items, &self.rows.items);
        let mut gone: Vec<usize> = (0..stays.len()).filter(|at| stays[*at].is_none() && !matches!(self.items[*at], Item::Gone(_))).collect();
        if gone.is_empty() && came.is_empty() {
            self.items = self.with_copies(items);
            return;
        }
        let offset = self.scroll.offset();
        let top = -offset.y;
        if top > px(0.) {
            // `closing`: the height of what leaves between the top of the
            // view and the first item that stays.
            let (mut y, mut closing, mut first) = (px(0.), px(0.), None);
            for (at, size) in self.sizes.iter().enumerate() {
                if y + size.height > top {
                    let first = *first.get_or_insert(at);
                    if let Some(to) = stays[at] {
                        let above: Pixels = items[..to].iter().map(|item| self.full_height(*item)).sum();
                        self.scroll.set_offset(point(offset.x, y - top - above - closing));
                        if self.query.kind == QueueKind::Inbox {
                            let new = |at: &&usize| matches!(items[**at], Item::Row(ix) if !back.contains(&self.rows.items[ix].key));
                            self.news += came.iter().take_while(|at| **at < to).filter(new).count();
                        }
                        came.retain(|at| *at >= to);
                        gone.retain(|at| *at >= first);
                        break;
                    }
                    closing += size.height;
                }
                y += size.height;
            }
        }
        self.moving = Moving::new((&self.items, old), (&items, &self.rows.items), &stays, (&gone, &came), &back, self.moving.as_ref());
        self.items = self.with_copies(items);
        self.rows.stop_glide();
        // The selection goes on from the row that left.
        if let (Some(moving), Some(told), Some(to)) = (&self.moving, &self.told, self.rows.selected) {
            let copy = moving.gone.iter().position(|gone| gone.row.as_ref().is_some_and(|row| row.key == told.key));
            let place = |item: Item| self.items.iter().position(|i| *i == item);
            if let (Some(from), Some(to)) = (copy.and_then(|ix| place(Item::Gone(ix))), place(Item::Row(to))) {
                self.rows.glide(Some(from), to, cx);
            }
        }
    }

    /// End what moves now: the list shows its rows as they are.
    fn settle(&mut self) {
        self.moving = None;
        self.items.retain(|item| !matches!(item, Item::Gone(_)));
        self.rows.stop_glide();
        self.measure();
    }

    /// Click on a group header: fold or unfold its rows.
    fn toggle_group(&mut self, group: QueueGroup, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&group) {
            self.collapsed.insert(group);
            if self.rows.selected_row().is_some_and(|r| r.group == group) {
                self.rows.selected = None;
                self.tell_selected(cx);
            }
        }
        self.settle();
        self.rebuild(None, cx);
        cx.notify();
    }

    /// Inbox: mark done every notification of `group` (all groups when
    /// `None`) under the current repo and filter; `closed_only` keeps those
    /// whose item is merged or closed. The rows hide at once; the actions go
    /// out after `UNDO_DONE` unless Undo comes first.
    pub(super) fn done_all(&mut self, group: Option<QueueGroup>, closed_only: bool, cx: &mut Context<Self>) {
        self.flush_done(cx);
        let query = self.query;
        let filter = self.filter.clone();
        let keys = self.store.read(cx).db().read(|c| {
            let cond = fl_search::queue_filter(c, &filter, query.kind)?;
            queue::inbox_keys(c, &query, cond.as_ref(), group, closed_only)
        });
        let keys = match keys {
            Ok(keys) if keys.is_empty() => return,
            Ok(keys) => keys,
            Err(e) => return Store::notice(&self.store, format!("Cannot mark as done: {e}"), cx),
        };
        let (action, total) = (Action::NotificationDone { id: keys[0].clone() }, keys.len() as u32);
        let this = cx.weak_entity();
        let take_back = move |cx: &mut App| _ = this.update(cx, |this, cx| this.undo_done(cx));
        let undos = self.store.read(cx).undos().clone();
        self.undo = Some(undos.update(cx, |u, cx| u.hold(action, total, "Inbox".into(), UNDO_DONE, take_back, cx)));
        self.pending_done = keys;
        let old = self.rows.items.clone();
        self.rebuild(Some(&old), cx);
        self.tell_selected(cx);
        self._done_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_DONE).await;
            let _ = this.update(cx, |this, cx| this.flush_done(cx));
        }));
        cx.notify();
    }

    /// A pinned repo has not finished its first deep sync.
    fn syncing(&self) -> bool {
        self.synced.0 < self.synced.1
    }

    fn filtered(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// What an empty list says.
    pub(super) fn empty_text(&self) -> &'static str {
        if self.rows.failed {
            "Could not read the local cache."
        } else if self.syncing() {
            "Still syncing\u{2026}"
        } else if self.filtered() {
            "No items match this filter."
        } else {
            match self.query.kind {
                QueueKind::Inbox => "Inbox is empty",
                QueueKind::Pulls => "No open pull requests",
                QueueKind::Issues => "No issues",
                QueueKind::Reviews => "No review requests. PRs on your repos are on Home.",
                QueueKind::Home => "No open pull requests or issues",
            }
        }
    }

    /// How many rows there are, and of what. `None` while they are counted.
    fn summary(&self) -> Option<(String, String)> {
        if !self.counts_ready {
            return None;
        }
        let total: u32 = self.counts.iter().map(|(_, n)| n).sum();
        let items = if total == 1 { "1 item".to_owned() } else { format!("{} items", grouped(total)) };
        Some(if self.filtered() || self.query.repo_id.is_some() {
            (items, "with this filter".to_owned())
        } else if self.query.kind == QueueKind::Inbox {
            (format!("{} unread", grouped(self.unread)), format!("of {} in the inbox", grouped(total)))
        } else {
            (items, format!("in {}", self.title))
        })
    }

    /// Send the pending "Done all" now. If some do not go in (e.g. sync
    /// dropped the notification meanwhile), a notice says so and the rows
    /// come back.
    pub(super) fn flush_done(&mut self, cx: &mut Context<Self>) {
        let Some((actions, undo)) = self.take_done(cx) else { return };
        let owner = self.store.clone();
        let store = self.store.read(cx);
        let undos = store.undos().clone();
        let engine = store.sync().clone();
        let total = actions.len();
        let task = store.try_run(cx, async move { engine.enqueue_all(actions).await });
        cx.spawn(async move |this, cx| {
            let text = match task.await {
                Ok(done) if done.failed == 0 => return,
                Ok(done) => done_failed_text(done.ids.len(), total, done.first_error.as_deref().unwrap_or("")),
                Err(e) => done_failed_text(0, total, &e),
            };
            cx.update(|cx| {
                undos.update(cx, |u, cx| undo.into_iter().for_each(|id| u.remove(id, cx)));
                Store::notice(&owner, text, cx);
            });
            let _ = this.update(cx, |this, cx| this.reload(cx));
        })
        .detach();
        cx.notify();
    }

    /// The same, in the action queue before this returns: the app may exit.
    /// What does not go in stays in the inbox; no list is left to say so.
    fn flush_done_now(&mut self, cx: &mut App) {
        let Some((actions, _)) = self.take_done(cx) else { return };
        let store = self.store.read(cx);
        if let Err(e) = store.run_now(store.sync().enqueue_all(actions)) {
            eprintln!("forkline: cannot mark as done: {e:#}");
        }
    }

    /// Take the pending "Done all" to send it: from now on it cannot be
    /// undone. `None` if there is none, or nothing may be sent.
    fn take_done(&mut self, cx: &mut App) -> Option<(Vec<Action>, Option<u64>)> {
        self._done_timer = None;
        let ids = std::mem::take(&mut self.pending_done);
        if ids.is_empty() {
            return None;
        }
        let undo = self.undo.take();
        let store = self.store.read(cx);
        let read_only = store.read_only();
        store.undos().clone().update(cx, |u, cx| {
            undo.into_iter().for_each(|id| if read_only { u.remove(id, cx) } else { u.sending(id, cx) });
        });
        let actions = ids.into_iter().map(|id| Action::NotificationDone { id }).collect();
        (!read_only).then_some((actions, undo))
    }

    /// Undo a pending "Done all": nothing was sent; read the rows again.
    fn undo_done(&mut self, cx: &mut Context<Self>) {
        self._done_timer = None;
        self.returning = std::mem::take(&mut self.pending_done);
        if let Some(id) = self.undo.take() {
            self.store.read(cx).undos().clone().update(cx, |u, cx| u.remove(id, cx));
        }
        self.reload(cx);
        cx.notify();
    }

    /// The height of `item` at `sizes_rem` (it holds text: see `theme::scaled`).
    fn full_height(&self, item: Item) -> Pixels {
        let header = match item {
            Item::Header(_) => true,
            Item::Row(_) => false,
            Item::Gone(ix) => self.moving.as_ref().is_some_and(|m| m.gone[ix].row.is_none()),
        };
        px(if header { GROUP_HEADER } else { ROW_HEIGHT } * (self.sizes_rem / crate::theme::TEXT_BODY))
    }

    /// How open `item` is while it leaves or arrives, and whether that is at
    /// the side. `None`: it does neither.
    fn openness(&self, item: Item) -> Option<(f32, bool)> {
        let moving = self.moving.as_ref()?;
        match item {
            Item::Gone(ix) => Some((moving.gone(ix), true)),
            _ => moving.came(moving::id(item, &self.rows.items)?),
        }
    }

    /// The items' heights at this time.
    fn measure(&mut self) {
        let sizes = self.items.iter().map(|item| {
            let open = self.openness(*item).map_or(1., |(open, _)| open);
            size(px(0.), self.full_height(*item) * open)
        });
        self.sizes = Rc::new(sizes.collect());
    }

    /// Where the item at place `at` starts.
    fn top_of(&self, at: usize) -> Pixels {
        self.sizes.iter().take(at).map(|size| size.height).sum()
    }

    /// The count of new rows: back to the top, where they are.
    fn show_news(&mut self, cx: &mut Context<Self>) {
        self.news = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// For the bench: repeat the loaded rows until there are `count`. False
    /// when no row is loaded.
    pub fn fill(&mut self, count: usize, cx: &mut Context<Self>) -> bool {
        let loaded = self.rows.items.clone();
        self.rows.items = loaded.iter().cycle().take(count).cloned().collect();
        self.rebuild(None, cx);
        cx.notify();
        !loaded.is_empty()
    }

    /// j / k: the next shown row (rows of folded groups are skipped).
    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        let shown: Vec<(usize, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(item_ix, item)| match item {
                Item::Row(ix) => Some((item_ix, *ix)),
                Item::Header(_) | Item::Gone(_) => None,
            })
            .collect();
        let at = self.rows.selected.and_then(|sel| shown.iter().position(|(_, ix)| *ix == sel));
        let Some(pos) = super::step(at, shown.len(), step) else { return };
        let (item_ix, ix) = shown[pos];
        self.select(ix, cx);
        self.scroll.scroll_to_item(item_ix, ScrollStrategy::Nearest);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(1, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-1, cx);
    }

    fn open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        rows::open(self, window, cx);
    }

    /// The repo filter menu: filter, and have the tab record it, so its title
    /// names the repo and the saved layout reopens it.
    pub(super) fn pick_repo(&mut self, repo_id: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_repo(repo_id, cx);
        let view_ref = match self.query.kind {
            QueueKind::Pulls => ViewRef::Pulls { repo_id },
            QueueKind::Issues => ViewRef::Issues { repo_id },
            QueueKind::Inbox | QueueKind::Reviews | QueueKind::Home => return,
        };
        window.dispatch_action(Box::new(SetViewRef(view_ref)), cx);
    }

    fn set_repo(&mut self, repo_id: Option<i64>, cx: &mut Context<Self>) {
        self.query.repo_id = repo_id;
        self.settle();
        self.news = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let totals = self.rows.show_now(fetch(self.query, self.filter.clone()), cx, |c| totals(c, &self.query, &self.filter));
        self.counts = Vec::new();
        self.set_totals(totals);
        self.rebuild(None, cx);
        // Other rows were asked for; none of them went.
        self.emptied = None;
        self.tell_selected(cx);
        cx.notify();
    }

    pub(super) fn flat(&self) -> bool {
        self.query.flat
    }

    /// `g`, the Grouped button, the palette: show the groups or one list,
    /// newest first. Reads again like a repo change; the tab saves it.
    pub(super) fn toggle_grouped(&mut self, _: &ToggleGrouped, window: &mut Window, cx: &mut Context<Self>) {
        self.query.flat = !self.query.flat;
        let repo_id = self.query.repo_id;
        self.set_repo(repo_id, cx);
        window.dispatch_action(Box::new(SaveLayout), cx);
    }

    /// Show `text` in the query bar and filter by it.
    pub(super) fn set_filter_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
        self.change_filter(text.to_owned(), cx);
    }

    /// The Unread button: add or remove `is:unread` in the filter text.
    fn toggle_unread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = toggle_term(&self.filter, UNREAD);
        self.set_filter_text(&text, window, cx);
    }

    /// Filter by `filter`: read its first page in the background, then the
    /// group counts. Nothing is selected until the page is on screen.
    fn change_filter(&mut self, filter: String, cx: &mut Context<Self>) {
        self.filter = filter;
        self.counts_ready = false;
        self.settle();
        self.news = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.rows.reset_then(fetch(self.query, self.filter.clone()), cx, |this, cx| {
            this.filter_applied = true;
            this.read_counts(cx);
        });
        self.tell_selected(cx);
        cx.notify();
    }

    /// The group counts of the current filter, in a second background read.
    fn read_counts(&mut self, cx: &mut Context<Self>) {
        let generation = self.rows.generation();
        let query = self.query;
        let text = self.filter.clone();
        let task = self.store.read(cx).read(cx, move |c| {
            let cond = fl_search::queue_filter(c, &text, query.kind)?;
            queue::counts(c, &query, cond.as_ref())
        });
        cx.spawn(async move |this, cx| {
            let counts = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.rows.generation() != generation {
                    return;
                }
                if let Ok(counts) = counts {
                    this.counts = counts;
                    this.counts_ready = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Escape in the query bar: drop the filter, then give the keys back to the list.
    fn escape_filter(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if !self.filter.is_empty() {
            self.set_filter_text("", window, cx);
        }
        window.focus(&self.focus, cx);
    }

    /// Save the filter as a view named after its text.
    pub(super) fn save_view(&mut self, _: &SaveView, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.filter.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let kind = self.query.kind;
        let store = self.store.clone();
        let db = store.read(cx).db().clone();
        let task = cx.background_spawn(async move { db.write(|c| views::save(c, kind, &text, &text, fl_sync::now())) });
        cx.spawn(async move |_, cx| {
            let saved = task.await;
            cx.update(|cx| match saved {
                Ok(_) => Store::emit_changed(&store, Scope::VIEWS, cx),
                Err(e) => Store::notice(&store, format!("Cannot save the view: {e:#}"), cx),
            });
        })
        .detach();
    }

    /// The saved views of this queue's kind.
    fn kind_views(&self) -> impl Iterator<Item = &SavedView> {
        self.views.iter().filter(|v| v.kind == self.query.kind)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let (query, filter) = (self.query, self.filter.clone());
        self.rows.reload_with(cx, move |c| totals(c, &query, &filter), |this, totals, _| this.set_totals(Some(totals)));
    }

    #[cfg(test)]
    pub(super) fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    #[cfg(test)]
    pub(super) fn repo_id(&self) -> Option<i64> {
        self.query.repo_id
    }

    #[cfg(test)]
    pub(super) fn filter(&self) -> &str {
        &self.filter
    }

    #[cfg(test)]
    pub(super) fn view_queries(&self) -> Vec<&str> {
        self.views.iter().map(|v| v.query.as_str()).collect()
    }

    #[cfg(test)]
    pub(super) fn headers(&self) -> usize {
        self.items.iter().filter(|item| matches!(item, Item::Header(_))).count()
    }

    #[cfg(test)]
    pub(super) fn keys(&self) -> Vec<&str> {
        self.rows.items.iter().map(|r| r.key.as_str()).collect()
    }

    /// Keys of the rows on screen: folded groups hide theirs.
    #[cfg(test)]
    pub(super) fn shown_keys(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|item| match item {
                Item::Row(ix) => Some(self.rows.items[*ix].key.as_str()),
                Item::Header(_) | Item::Gone(_) => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn rows_for_test(&self) -> &[QueueRow] {
        &self.rows.items
    }

    #[cfg(test)]
    pub(super) fn green(&self) -> &[i64] {
        &self.green
    }

    #[cfg(test)]
    pub(super) fn selected_key(&self) -> Option<&str> {
        self.rows.selected_row().map(|r| r.key.as_str())
    }
}

/// The filter term the Unread button sets.
const UNREAD: &str = "is:unread";

/// `term` is one of the words of `filter` (any case).
fn has_term(filter: &str, term: &str) -> bool {
    filter.split_whitespace().any(|w| w.eq_ignore_ascii_case(term))
}

/// `filter` with `term` removed when present, else appended.
fn toggle_term(filter: &str, term: &str) -> String {
    if has_term(filter, term) {
        let words: Vec<&str> = filter.split_whitespace().filter(|w| !w.eq_ignore_ascii_case(term)).collect();
        words.join(" ")
    } else if filter.trim().is_empty() {
        term.to_owned()
    } else {
        format!("{} {term}", filter.trim_end())
    }
}

#[cfg(test)]
mod tests;
