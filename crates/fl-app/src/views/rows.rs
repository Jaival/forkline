//! Paged, selectable rows behind every list: the flat ones (Repositories,
//! Starred, Explore, Search) and the grouped `Queue`.
//!
//! A view keeps a [`Rows`] and implements [`HasRows`] and [`RowActions`]:
//! [`row_shell`] gives a row its selection look, clicks and menu. For a flat
//! list, [`list_keys`] wires `j` / `k` / `Enter` and [`list`] renders the
//! virtualized list and loads the next page on scroll. Reads run on a background thread; a `generation` drops stale ones.

use std::sync::Arc;
use std::time::Instant;

use fl_types::{Page, PageReq};

use gpui_kit::component::h_flex;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled, TestSupportExt as _, UniformListScrollHandle,
    WeakEntity, Window, div, px, relative, uniform_list,
};
use rusqlite::Connection;

use super::TogglePin;
use super::queue::{OpenSelected, SelectNext, SelectPrev};
use crate::github::github_url;
use crate::motion::{Once, SELECT, stage};
use crate::store::Store;
use crate::text::grouped;
use crate::theme::{ActivePalette as _, PANE_HEADER, RADIUS_LG, ROW_INSET, ROW_PADDING, TextScale as _, scaled};
use crate::view_ref::ViewRef;
use crate::workspace::OpenView;

/// Start the next page when the rendered range ends this close to the end.
pub(super) const LOAD_AHEAD: usize = 20;

/// Reads one page of rows.
pub type Fetch<T> = Arc<dyn Fn(&Connection, PageReq) -> rusqlite::Result<Page<T>> + Send + Sync>;

pub struct Rows<T> {
    /// The account the rows come from.
    store: Entity<Store>,
    pub items: Vec<T>,
    next: Option<u32>,
    /// Index into `items`. Nothing is selected until the first move.
    pub selected: Option<usize>,
    loading: bool,
    generation: u32,
    fetch: Fetch<T>,
    page_size: u32,
    /// Two reads of the same row, to keep the selection across reloads.
    same: fn(&T, &T) -> bool,
    pub scroll: UniformListScrollHandle,
    /// The first page of the current fetch is in.
    pub loaded: bool,
    /// The last read failed.
    pub failed: bool,
    /// Milliseconds from [`Rows::reset`] to its first page.
    pub first_page_ms: Option<f64>,
    /// The selection glides here from this place in the list (B3).
    glide: Option<(usize, Once)>,
    /// When the selection last moved.
    moved: Option<Instant>,
}

/// A view that shows a [`Rows`].
pub trait HasRows: Sized + 'static {
    type Row: Send + 'static;
    fn rows(&self) -> &Rows<Self::Row>;
    fn rows_mut(&mut self) -> &mut Rows<Self::Row>;
    /// A read replaced the rows or added a page. `old`: the rows a reload of
    /// the same list replaced.
    fn rows_changed(&mut self, _old: Option<Vec<Self::Row>>, _cx: &mut Context<Self>) {}
}

/// What the mouse and `Enter` do on a row (see [`row_shell`]).
pub trait RowActions: HasRows {
    /// The tab `Enter` and double-click open for a row.
    fn open_ref(&self, row: &Self::Row) -> Option<ViewRef>;
    /// The right-click menu of a row. `view`: this view, for the items.
    fn menu(&self, row: &Self::Row, menu: PopupMenu, view: &WeakEntity<Self>, cx: &App) -> PopupMenu;
    /// Select row `ix`.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let rows = self.rows_mut();
        rows.glide(rows.selected, ix, cx);
        rows.selected = Some(ix);
        cx.notify();
    }
}

/// The line above a list: its title and count. Add the controls as children.
pub fn header(title: impl Into<SharedString>, count: Option<u32>, cx: &App) -> Div {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .h(scaled(PANE_HEADER))
        .pl(px(ROW_INSET + ROW_PADDING))
        .pr(px(ROW_PADDING))
        .gap(px(8.))
        .items_center()
        // No control may draw over the reading pane.
        .overflow_hidden()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_pane_title()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_strong)
                .child(title.into()),
        )
        .children(count.map(|n| div().flex_none().pt(px(4.)).text_secondary().text_color(p.text_muted).child(grouped(n))))
}

/// The start of every row's menu: open it here, or its GitHub page `url`.
pub fn link_items(menu: PopupMenu, url: String) -> PopupMenu {
    let copy = url.clone();
    menu.menu("Open", Box::new(OpenSelected))
        .item(PopupMenuItem::new("Open on GitHub").on_click(move |_, _, cx| cx.open_url(&url)))
        .item(
            PopupMenuItem::new("Copy link")
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
        )
}

/// The menu of a repository row (`owner/name`).
pub fn repo_menu(menu: PopupMenu, owner: &str, name: &str, pinned: bool) -> PopupMenu {
    link_items(menu, github_url(&format!("{owner}/{name}"), None, false))
        .separator()
        .menu(if pinned { "Unpin" } else { "Pin" }, Box::new(TogglePin))
}

/// `rows` / `rows_mut` of a [`HasRows`] impl whose [`Rows`] is the field `rows`.
macro_rules! rows_field {
    () => {
        fn rows(&self) -> &$crate::views::rows::Rows<Self::Row> {
            &self.rows
        }

        fn rows_mut(&mut self) -> &mut $crate::views::rows::Rows<Self::Row> {
            &mut self.rows
        }
    };
}
pub(crate) use rows_field;

impl<T: Send + 'static> Rows<T> {
    pub fn new(store: Entity<Store>, fetch: Fetch<T>, page_size: u32, same: fn(&T, &T) -> bool) -> Self {
        Self {
            store,
            items: Vec::new(),
            next: None,
            selected: None,
            loading: false,
            generation: 0,
            fetch,
            page_size,
            same,
            scroll: UniformListScrollHandle::new(),
            loaded: false,
            failed: false,
            first_page_ms: None,
            glide: None,
            moved: None,
        }
    }

    /// Read the first page on this thread, so the first frame has rows.
    pub fn load_now(&mut self, cx: &App) {
        self.load_now_with(cx, |_| Ok(()));
    }

    /// [`Rows::load_now`] that also reads `extra`, on the same connection:
    /// another one has a cold cache. `None` when the read failed.
    pub fn load_now_with<X>(
        &mut self,
        cx: &App,
        extra: impl FnOnce(&Connection) -> rusqlite::Result<X>,
    ) -> Option<X> {
        let req = PageReq { offset: 0, limit: self.page_size };
        let read = self.store.read(cx).db().read(|c| Ok(((self.fetch)(c, req)?, extra(c)?)));
        self.loaded = true;
        self.failed = read.is_err();
        let (page, extra) = read.ok()?;
        self.items = page.items;
        self.next = page.next;
        Some(extra)
    }

    /// Show the rows of `fetch` instead, read on this thread with `extra`
    /// (see [`Rows::load_now_with`]); no selection.
    pub fn show_now<X>(
        &mut self,
        fetch: Fetch<T>,
        cx: &App,
        extra: impl FnOnce(&Connection) -> rusqlite::Result<X>,
    ) -> Option<X> {
        self.fetch = fetch;
        // Reads in flight are for the old rows.
        self.generation += 1;
        self.loading = false;
        self.selected = None;
        self.items.clear();
        self.next = None;
        self.load_now_with(cx, extra)
    }

    /// Changes whenever the rows are read from the start again: a read tied
    /// to the rows on show is stale once this moved.
    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn selected_row(&self) -> Option<&T> {
        self.selected.map(|ix| &self.items[ix])
    }

    /// Move the selection `step` rows; returns whether it changed.
    pub fn move_by(&mut self, step: isize, cx: &App) -> bool {
        let next = super::step(self.selected, self.items.len(), step);
        if next == self.selected {
            return false;
        }
        if let Some(ix) = next {
            self.glide(self.selected, ix, cx);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        self.selected = next;
        true
    }

    /// The selection goes from place `from` in the list to `to`: glide there,
    /// or jump while a held key moves it faster than that.
    pub fn glide(&mut self, from: Option<usize>, to: usize, cx: &App) {
        if from == Some(to) {
            return;
        }
        let now = cx.background_executor().now();
        let held = self.moved.replace(now).is_some_and(|last| now - last < SELECT);
        self.glide = from.filter(|_| !held).map(|from| (from, Once::new(SELECT)));
    }

    /// The places in the list have changed: show the selection where it is.
    pub fn stop_glide(&mut self) {
        self.glide = None;
    }

    /// Where the selection came from, while it glides.
    pub fn glides_from(&self) -> Option<usize> {
        self.glide.as_ref().filter(|(_, clock)| !clock.is_over()).map(|(from, _)| *from)
    }

    /// Where the selection came from and how far it is (0 to 1) while it glides.
    /// The view then draws it with [`selection`].
    pub fn gliding(&self, window: &Window, cx: &App) -> Option<(usize, f32)> {
        let (from, clock) = self.glide.as_ref().filter(|_| self.selected.is_some())?;
        let t = stage(clock.at(window, cx), 0., 1.);
        (!clock.is_over()).then_some((*from, t))
    }

    /// Show the rows of `fetch` instead: no selection, first page in the
    /// background. The old rows stay until it arrives.
    pub fn reset<V: HasRows<Row = T>>(&mut self, fetch: Fetch<T>, cx: &mut Context<V>) {
        self.reset_then(fetch, cx, |_, _| {});
    }

    /// [`Rows::reset`], then `done` once the first page is in.
    pub fn reset_then<V: HasRows<Row = T>>(
        &mut self,
        fetch: Fetch<T>,
        cx: &mut Context<V>,
        done: impl FnOnce(&mut V, &mut Context<V>) + 'static,
    ) {
        let started = Instant::now();
        self.fetch = fetch;
        self.selected = None;
        self.loaded = false;
        self.first_page_ms = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.read(1, false, cx, |_| Ok(()), move |v, (), cx| {
            v.rows_mut().first_page_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
            done(v, cx);
        });
    }

    /// Read again as many pages as are loaded; keep the selection by key, or
    /// move it to the neighbour when its row left.
    pub fn reload<V: HasRows<Row = T>>(&mut self, cx: &mut Context<V>) {
        self.reload_with(cx, |_| Ok(()), |_, (), _| {});
    }

    /// [`Rows::reload`] that reads `extra` on the same connection and hands
    /// it to `done` with the new rows in place.
    pub fn reload_with<V: HasRows<Row = T>, X: Send + 'static>(
        &mut self,
        cx: &mut Context<V>,
        extra: impl FnOnce(&Connection) -> rusqlite::Result<X> + Send + 'static,
        done: impl FnOnce(&mut V, X, &mut Context<V>) + 'static,
    ) {
        self.read(0, true, cx, extra, done);
    }

    /// Read `pages` pages from the start (0: as many as are loaded now) and
    /// replace the rows; `keep` keeps the selection (see [`Rows::reload`]),
    /// else none. A failed read keeps the old rows and skips `done`.
    fn read<V: HasRows<Row = T>, X: Send + 'static>(
        &mut self,
        pages: usize,
        keep: bool,
        cx: &mut Context<V>,
        extra: impl FnOnce(&Connection) -> rusqlite::Result<X> + Send + 'static,
        done: impl FnOnce(&mut V, X, &mut Context<V>) + 'static,
    ) {
        self.generation += 1;
        self.loading = true;
        let pages = if pages == 0 { self.items.len().div_ceil(self.page_size as usize).max(1) } else { pages };
        let (fetch, page_size, generation) = (self.fetch.clone(), self.page_size, self.generation);
        let task = self.store.read(cx).read(cx, move |c| {
            let mut items = Vec::new();
            let mut next = Some(0);
            for _ in 0..pages {
                let Some(offset) = next else { break };
                let page = fetch(c, PageReq { offset, limit: page_size })?;
                items.extend(page.items);
                next = page.next;
            }
            Ok((items, next, extra(c)?))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                let rows = v.rows_mut();
                if rows.generation != generation {
                    return;
                }
                rows.loading = false;
                rows.loaded = true;
                match result {
                    Ok((items, next, extra)) => {
                        // A selected row that left passes the selection to the
                        // row that took its place, so `j` / `k` go on from there.
                        rows.selected = rows.selected.filter(|_| keep).and_then(|ix| {
                            let before = &rows.items[ix];
                            let last = items.len().checked_sub(1)?;
                            Some(items.iter().position(|r| (rows.same)(r, before)).unwrap_or(ix.min(last)))
                        });
                        let old = std::mem::replace(&mut rows.items, items);
                        rows.next = next;
                        rows.failed = false;
                        v.rows_changed(keep.then_some(old), cx);
                        done(v, extra, cx);
                    }
                    Err(_) => rows.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Append the next page, if there is one and no read is in flight. After
    /// a failed read the next reload tries again, not the next frame.
    pub fn load_more<V: HasRows<Row = T>>(&mut self, cx: &mut Context<V>) {
        let Some(offset) = self.next else { return };
        if self.loading || self.failed {
            return;
        }
        self.loading = true;
        let (fetch, limit, generation) = (self.fetch.clone(), self.page_size, self.generation);
        let task = self.store.read(cx).read(cx, move |c| fetch(c, PageReq { offset, limit }));
        cx.spawn(async move |this, cx| {
            let page = task.await;
            let _ = this.update(cx, |v, cx| {
                let rows = v.rows_mut();
                if rows.generation != generation {
                    return;
                }
                rows.loading = false;
                match page {
                    Ok(page) => {
                        rows.items.extend(page.items);
                        rows.next = page.next;
                        v.rows_changed(None, cx);
                        cx.notify();
                    }
                    Err(e) => {
                        rows.failed = true;
                        let store = rows.store.clone();
                        Store::notice(&store, format!("Cannot load more rows: {e}"), cx);
                    }
                }
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// More rows exist past the loaded ones.
    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }
}

/// Open the selected row in its own tab.
pub fn open<V: RowActions>(v: &V, window: &mut Window, cx: &mut App) {
    if let Some(view_ref) = v.rows().selected_row().and_then(|row| v.open_ref(row)) {
        window.dispatch_action(Box::new(OpenView(view_ref)), cx);
    }
}

/// Attach the list keys (`j` / `k` / arrows / `Enter`) to the view root.
pub fn list_keys<V: RowActions>(root: Div, cx: &mut Context<V>) -> Div {
    root.on_action(cx.listener(|v: &mut V, _: &SelectNext, _, cx| {
        if v.rows_mut().move_by(1, cx) {
            cx.notify();
        }
    }))
    .on_action(cx.listener(|v: &mut V, _: &SelectPrev, _, cx| {
        if v.rows_mut().move_by(-1, cx) {
            cx.notify();
        }
    }))
    .on_action(cx.listener(|v: &mut V, _: &OpenSelected, window, cx| open(v, window, cx)))
}

/// The look all rows share, at `height`.
pub fn row_look<E: Styled>(row: E, height: f32) -> E {
    row.relative()
        .flex()
        .w_full()
        .h(scaled(height))
        .px(px(ROW_PADDING))
        .gap(px(12.))
        .items_center()
        .rounded(RADIUS_LG)
        .text_body()
}

/// The selection tint on its own, for while it glides over the rows.
pub fn selection(cx: &App) -> Div {
    div().absolute().rounded(RADIUS_LG).bg(cx.palette().selected)
}

/// One row: fixed height, selection tint, hover, click selects,
/// double-click opens and right-click shows [`RowActions::menu`].
pub fn row_shell<V: RowActions>(id: &'static str, ix: usize, height: f32, v: &V, cx: &Context<V>) -> impl gpui_kit::ParentElement + IntoElement + use<V> {
    let p = cx.palette();
    let selected = v.rows().selected == Some(ix);
    // While the selection glides, it is drawn below the rows.
    let gliding = v.rows().glides_from().is_some();
    let row = row_look(div().id(ElementId::NamedInteger(id.into(), ix as u64)).test_support(), height)
        .on_click(cx.listener(move |v: &mut V, ev: &ClickEvent, window, cx| {
            v.select(ix, cx);
            if ev.click_count() >= 2 {
                open(v, window, cx);
            }
        }))
        // Before the menu opens, so it is this row's menu.
        .on_mouse_down(MouseButton::Right, cx.listener(move |v: &mut V, _, _, cx| v.select(ix, cx)));
    let (rest, hover) = match selected {
        true if gliding => (p.selected.opacity(0.), None),
        true => (p.selected, None),
        false => (p.hover.opacity(0.), Some(p.hover)),
    };
    let view = cx.weak_entity();
    crate::motion::hover_bg(row, rest, hover).context_menu(move |menu, _, cx| {
        let Some(entity) = view.upgrade() else { return menu };
        let v = entity.read(cx);
        match v.rows().selected_row() {
            Some(row) => v.menu(row, menu, &view, cx),
            None => menu,
        }
    })
}

/// The virtualized list with a scrollbar. `row` renders one row by index.
pub fn list<V: HasRows>(
    id: &'static str,
    cx: &mut Context<V>,
    v: &V,
    row: impl Fn(&mut V, usize, &mut Context<V>) -> AnyElement + 'static,
) -> AnyElement {
    let rows = v.rows();
    let count = rows.items.len();
    let scroll = rows.scroll.clone();
    let list = uniform_list(
        id,
        count,
        cx.processor(move |v: &mut V, range: std::ops::Range<usize>, window, cx| {
            if range.end + LOAD_AHEAD >= v.rows().items.len() {
                v.rows_mut().load_more(cx);
            }
            // All rows have one height, so places in it count in rows.
            let at = v.rows().gliding(window, cx).zip(v.rows().selected).map(|((from, t), to)| from as f32 + (to as f32 - from as f32) * t);
            let first = range.start;
            range
                .map(|ix| {
                    let el = row(v, ix, cx);
                    match at.filter(|_| ix == first) {
                        Some(at) => {
                            let tint = selection(cx).left_0().w_full().h_full().top(relative(at - first as f32));
                            div().relative().w_full().child(tint).child(el).into_any_element()
                        }
                        None => el,
                    }
                })
                .collect::<Vec<_>>()
        }),
    )
    .size_full()
    // The rows' inset: rows are full width so their right-hand columns line up.
    .px(px(ROW_INSET))
    .track_scroll(&scroll);
    div().relative().flex_1().min_h_0().child(list).vertical_scrollbar(&scroll).into_any_element()
}
