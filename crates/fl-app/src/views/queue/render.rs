//! How the queue draws: header, query bar, rows and their menus.

use std::rc::Rc;

use fl_types::{CheckState, IssueState, QueueGroup, QueueKind, QueueRow, RowReason};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::animation::Lerp as _;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity,
    Window, div, px,
};

use super::moving::Gone;
use super::{Item, OpenSelected, Queue, SaveView, ToggleGrouped, UNREAD, has_term};
use crate::bench;
use crate::icons::{self, ListIcons, Mark};
use crate::motion::{DropdownMenu as _, READ, ROW_TRAVEL, SYNC_STEP, ease_to};
use crate::parts::{Floating as _, dot, pill, search_field};
use crate::theme::{
    ActivePalette as _, GROUP_GAP, GROUP_HEADER, Palette, ROW_HEIGHT, ROW_INSET, ROW_PADDING,
    TextScale as _, scaled,
};
use crate::views::empty::{all_done, empty_state, first_sync, silent, unselected};
use crate::views::reading::{
    Approve, CopyLink, Done, EditAssignees, EditLabels, OpenOnGitHub, Reply, Snooze, ToggleState,
};
use crate::views::rows::{self, LOAD_AHEAD};
use crate::workspace::OpenMergeBatch;

/// The size of a row's state mark.
const MARK: f32 = 16.;
/// An unread row's dot, in the padding left of the mark.
const UNREAD_DOT: f32 = 6.;
const UNREAD_LEFT: f32 = 3.;

impl Render for Queue {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.rem_size() != self.sizes_rem {
            self.sizes_rem = window.rem_size();
            self.measure();
        }
        if let Some(moving) = &mut self.moving {
            moving.t = moving.clock.at(window, cx);
            if moving.clock.is_over() {
                self.settle();
            } else {
                self.measure();
            }
        }
        if self.scroll.offset().y >= px(0.) {
            self.news = 0;
        }
        if std::mem::take(&mut self.filter_applied) {
            bench::ready("filter", window, cx);
        }
        if !self.rows.items.is_empty() {
            bench::ready(
                match self.query.kind {
                    QueueKind::Inbox => "inbox",
                    QueueKind::Pulls => "pulls",
                    QueueKind::Issues => "issues",
                    QueueKind::Reviews => "reviews",
                    QueueKind::Home => "home",
                },
                window,
                cx,
            );
        }
        let total: u32 = self.counts.iter().map(|(_, n)| n).sum();
        let header = rows::header(self.title.clone(), self.counts_ready.then_some(total), cx)
            .child(div().flex_1())
            .when(self.query.kind != QueueKind::Home, |d| d.child(self.filter_button(cx)))
            .child(self.more_menu(cx));
        let body = if self.items.is_empty() {
            // The reading pane says why there is nothing, unless a filter can go.
            v_flex()
                .flex_1()
                .when(self.filtered(), |d| {
                    d.px(px(ROW_INSET + ROW_PADDING)).pt(px(12.)).gap(px(10.)).items_start().child(self.empty_text()).child(
                        Button::new("queue-empty-clear")
                            .outline()
                            .small()
                            .label("Clear filter")
                            .on_click(cx.listener(|this, _, window, cx| this.set_filter_text("", window, cx))),
                    )
                })
                .id("queue-empty")
                .test_support()
                .into_any_element()
        } else {
            let tint = self.rows.gliding(window, cx).zip(self.rows.selected).and_then(|((from, t), selected)| {
                let to = self.items.iter().position(|item| *item == Item::Row(selected))?;
                let (from, to) = (self.top_of(from), self.top_of(to));
                Some(from + (to - from) * t)
            });
            let list = v_virtual_list(cx.entity(), "queue-list", self.sizes.clone(), move |this, range, window, cx| {
                if range.end + LOAD_AHEAD >= this.items.len() {
                    this.rows.load_more(cx);
                }
                let first = range.start;
                range
                    .map(|at| {
                        let el = this.item_element(at, window, cx);
                        // Below every row, so the first one holds it.
                        match tint.filter(|_| at == first) {
                            Some(y) => {
                                let tint = rows::selection(cx)
                                    .left(px(ROW_INSET))
                                    .right(px(ROW_INSET))
                                    .top(y - this.top_of(first))
                                    .h(scaled(ROW_HEIGHT));
                                div().relative().w_full().child(tint).child(el).into_any_element()
                            }
                            None => el,
                        }
                    })
                    .collect()
            })
            .track_scroll(&self.scroll);
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .vertical_scrollbar(&self.scroll)
                .when(self.news > 0, |d| d.child(self.news_button(cx)))
                .into_any_element()
        };

        v_flex()
            .key_context("Queue")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::focus_filter))
            .on_action(cx.listener(Self::save_view))
            .on_action(cx.listener(Self::toggle_grouped))
            .relative()
            .size_full()
            .bg(cx.palette().surface)
            .child(header)
            .child(self.query_bar(cx))
            .child(body)
            .when(!self.pending_done.is_empty(), |d| d.child(self.undo_bar(cx)))
    }
}

impl Queue {
    /// The reading pane while no row is selected.
    pub(in crate::views) fn nothing_selected(&self, window: &mut Window, cx: &mut App) -> Div {
        if self.syncing() && !self.rows.failed && !self.filtered() {
            let (done, all) = self.synced;
            // It moves to what is done and never ahead of it.
            let part = ease_to("first-sync", done as f32 / all as f32, SYNC_STEP, window, cx);
            first_sync(done, all, part, cx)
        } else if !self.rows.items.is_empty() {
            unselected(self.summary(), cx)
        } else if self.filtered() || !self.rows.loaded {
            // The list says it, or its rows are on their way.
            silent(cx)
        } else if self.query.kind == QueueKind::Inbox && !self.rows.failed {
            let t = self.emptied.as_ref().map_or(1., |clock| clock.at(window, cx));
            all_done(self.empty_text(), t, cx)
        } else {
            empty_state(&[self.empty_text()], cx)
        }
    }

    /// Over the top of the list while new rows are above what is on screen.
    fn news_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = cx.palette();
        h_flex().absolute().top(px(8.)).left_0().right_0().justify_center().child(
            h_flex()
                .id("queue-news")
                .test_support()
                .occlude()
                .cursor_pointer()
                .h(scaled(26.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .floating(p)
                .text_small()
                .text_color(p.accent_text)
                .child(Icon::new(IconName::ArrowUp).with_size(px(12.)).flex_none())
                .child(format!("{} new", self.news))
                .on_click(cx.listener(|this, _, _, cx| this.show_news(cx))),
        )
    }

    /// Over the end of the list while "Done all" can be taken back.
    fn undo_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .id("queue-undo")
            .test_support()
            .occlude()
            .absolute()
            .bottom(px(12.))
            .left(px(12.))
            .right(px(12.))
            .h(scaled(38.))
            .pl(px(14.))
            .pr(px(6.))
            .items_center()
            .floating(cx.palette())
            .text_secondary()
            .child(div().flex_1().min_w_0().truncate().child(format!("{} marked done", self.pending_done.len())))
            .child(
                Button::new("queue-undo-button")
                    .ghost()
                    .small()
                    .label("Undo")
                    .on_click(cx.listener(|this, _, _, cx| this.undo_done(cx))),
            )
    }

    fn header_element(&self, group: QueueGroup, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let count = self.counts.iter().find(|(g, _)| *g == group).map_or(0, |(_, n)| *n);
        let collapsed = self.collapsed.contains(&group);
        // Home folds its groups; the Inbox clears one at a time.
        let foldable = self.query.kind == QueueKind::Home;
        let inbox = self.query.kind == QueueKind::Inbox;
        let ix = QueueGroup::ALL.iter().position(|g| *g == group).unwrap_or_default();
        h_flex()
            .id(("queue-group", ix))
            .test_support()
            .w_full()
            .h(scaled(GROUP_HEADER))
            .pl(px(ROW_INSET + ROW_PADDING))
            .pr(px(ROW_PADDING))
            .pt(px(GROUP_GAP))
            .gap(px(6.))
            .items_center()
            .text_small()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text)
            .when(foldable, |d| {
                d.cursor_pointer()
                    .hover(|s| s.text_color(p.text_strong))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_group(group, cx)))
                    .child(
                        Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                            .with_size(px(12.))
                            .flex_none(),
                    )
            })
            .child(group.label())
            .when(self.counts_ready, |d| d.child(div().font_weight(FontWeight::MEDIUM).text_color(p.text_muted).child(count.to_string())))
            .when(group == QueueGroup::WaitingOnMe && !self.green.is_empty(), |d| {
                let ids = self.green.clone();
                d.child(div().flex_1()).child(
                    Button::new("queue-merge-green")
                        .ghost()
                        .xsmall()
                        .label(format!("Merge all green ({})", ids.len()))
                        // Not a fold of the group.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            window.dispatch_action(Box::new(OpenMergeBatch(ids.clone())), cx);
                        }),
                )
            })
            .when(inbox, |d| {
                d.child(div().flex_1()).child(
                    Button::new(("queue-group-done", ix))
                        .ghost()
                        .xsmall()
                        .label("Done all")
                        .text_color(p.text_muted)
                        .on_click(cx.listener(move |this, _, _, cx| this.done_all(Some(group), false, cx))),
                )
            })
            .into_any_element()
    }

    /// The item at place `at`, as open as it is now.
    fn item_element(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let item = self.items[at];
        let unread = |row: &QueueRow| if row.unread { 1. } else { 0. };
        // A header closes and opens but does not slide.
        let (el, slides) = match item {
            Item::Header(group) => (self.header_element(group, cx), false),
            Item::Row(ix) => {
                let row = &self.rows.items[ix];
                let unread = ease_to(SharedString::from(format!("queue-read:{}", row.key)), unread(row), READ, window, cx);
                let shell = rows::row_shell("queue-row", ix, ROW_HEIGHT, self, cx).children(self.row_parts(row, ix, unread, cx));
                (self.row_frame(at, shell, cx), true)
            }
            Item::Gone(ix) => match self.moving.as_ref().map(|moving| &moving.gone[ix]) {
                Some(Gone { row: Some(row), .. }) => {
                    // An id that no row has.
                    let parts = self.row_parts(row, usize::MAX - ix, unread(row), cx);
                    (self.row_frame(at, rows::row_look(div(), ROW_HEIGHT).children(parts), cx), true)
                }
                Some(gone) => (self.header_element(gone.group, cx), false),
                None => return div().into_any_element(),
            },
        };
        let Some((open, side)) = self.openness(item) else { return el };
        let travel = if side && slides { ROW_TRAVEL } else { 0. };
        div()
            .w_full()
            .h(self.sizes[at].height)
            .overflow_hidden()
            .opacity(open)
            .child(div().relative().left(px(travel * (1. - open))).child(el))
            .into_any_element()
    }

    /// A row's place around its `shell`, with the line of [`ListIcons::Graph`],
    /// which goes on while the item above or below is a row of the group.
    fn row_frame(&self, at: usize, shell: impl IntoElement, cx: &App) -> AnyElement {
        let is_row = |at: Option<usize>| {
            at.and_then(|at| self.items.get(at)).is_some_and(|item| match item {
                Item::Header(_) => false,
                Item::Row(_) => true,
                Item::Gone(ix) => self.moving.as_ref().is_some_and(|moving| moving.gone[*ix].row.is_some()),
            })
        };
        let (up, down) = (is_row(at.checked_sub(1)), is_row(Some(at + 1)));
        div()
            .relative()
            .w_full()
            .h(scaled(ROW_HEIGHT))
            .px(px(ROW_INSET))
            .child(shell)
            .when(ListIcons::get(cx) == ListIcons::Graph, |d| {
                d.child(icons::graph_line(ROW_INSET + ROW_PADDING + MARK / 2., up, down, cx.palette()))
            })
            .into_any_element()
    }

    /// What a row shows. `unread`: 1, down to 0 as it turns to read.
    fn row_parts(&self, row: &QueueRow, row_ix: usize, unread: f32, cx: &App) -> Vec<AnyElement> {
        let p = cx.palette();
        let style = ListIcons::get(cx);
        let mark = Mark::new(row.is_pr, row.state, row.draft);
        let mut parts = vec![
            mark.icon(style).with_size(px(MARK)).flex_none().text_color(mark.color(p).fg).into_any_element(),
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(self.title_line(row, row_ix, unread, cx))
                .child(h_flex().gap(px(10.)).child(facts_line(row, row_ix, cx)).child(status(row, row_ix, p)))
                .into_any_element(),
        ];
        if unread > 0. {
            // It shrinks around its middle.
            let left = UNREAD_LEFT + UNREAD_DOT * (1. - unread) / 2.;
            let dot = dot(UNREAD_DOT * unread, p.accent);
            parts.push(div().absolute().left(px(left)).top_0().h_full().flex().items_center().child(dot).into_any_element());
        }
        parts
    }

    /// The title, and at the right the age. An unread title stands out from a
    /// read one.
    fn title_line(&self, row: &QueueRow, row_ix: usize, unread: f32, cx: &App) -> Div {
        let p = cx.palette();
        let drafts = row.issue_id.filter(|_| row.is_pr).is_some_and(|id| self.store.read(cx).drafts().read(cx).count(id) > 0);
        let title = div().flex_1().min_w_0().truncate().text_body().child(row.title.clone());
        h_flex()
            .gap(px(10.))
            .items_center()
            .child(title.text_color(p.text_read.lerp(&p.text_strong, unread)).when(row.unread, |d| d.font_weight(FontWeight::SEMIBOLD)))
            .when(drafts, |d| {
                d.child(
                    pill("drafts")
                        .id(("queue-drafts", row_ix))
                        .test_support()
                        .border_1()
                        .border_dashed()
                        .border_color(p.pending.fg)
                        .text_color(p.pending.fg),
                )
            })
            .child(div().flex_none().text_small().text_color(p.text_muted).child(crate::text::ago(fl_sync::now() - row.updated_at)))
    }

    fn filter_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let label = match self.query.repo_id {
            None => "All repos".to_owned(),
            Some(id) => self
                .repos
                .iter()
                .find(|(_, repo_id)| *repo_id == id)
                .map_or_else(|| format!("Repo {id}"), |(name, _)| name.clone()),
        };
        let repos = self.repos.clone();
        let queue = cx.weak_entity();
        let button = Button::new("queue-repo-filter").ghost().small().dropdown_caret(true);
        let button = match self.query.repo_id {
            None => button.label(label),
            // The name without its owner, as in the sidebar, and not wider
            // than the narrowest list has room for; the tooltip has it all.
            Some(_) => {
                let name = label.rsplit('/').next().unwrap_or(&label).to_owned();
                button.tooltip(label.clone()).child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(crate::repo_color::dot(&label, cx))
                        .child(div().max_w(px(120.)).truncate().child(name)),
                )
            }
        };
        button.dropdown_menu(repo_filter_menu(repos, queue))
    }

    /// The header's "..." menu: what the whole list can do, and its saved views.
    fn more_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let queue = cx.weak_entity();
        let inbox = self.query.kind == QueueKind::Inbox;
        let grouped = !self.query.flat;
        let views: Vec<String> = self.kind_views().map(|v| v.query.clone()).collect();
        Button::new("queue-more").ghost().small().icon(IconName::Ellipsis).tooltip("More").dropdown_menu(move |menu, _, _| {
            let mut menu = menu
                .when(inbox, |m| {
                    m.item(queue_item(&queue, "Mark done: merged and closed", |q, _, cx| q.done_all(None, true, cx))).separator()
                })
                .item(queue_item(&queue, "Grouped", |q, window, cx| q.toggle_grouped(&ToggleGrouped, window, cx)).checked(grouped))
                .separator();
            if !views.is_empty() {
                menu = menu.label("Views");
            }
            for query in &views {
                let text = query.clone();
                menu = menu.item(queue_item(&queue, query.clone(), move |q, window, cx| q.set_filter_text(&text, window, cx)));
            }
            menu.item(queue_item(&queue, "Clear filter", |q, window, cx| q.set_filter_text("", window, cx)))
        })
    }

    /// The filter field under the header, and the result line when a filter is
    /// set.
    fn query_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let unread = has_term(&self.filter, UNREAD);
        let field = search_field(&self.input, p.bg, &p)
            .key_context("QueryBar")
            .on_action(cx.listener(Self::escape_filter))
            .id("queue-filter")
            .test_support()
            .child(div().flex_none().text_color(p.text_faint).child("/"))
            .child(
                Button::new("queue-unread")
                    .ghost()
                    .xsmall()
                    .label("Unread")
                    .selected(unread)
                    .text_color(if unread { p.text_strong } else { p.text_muted })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_unread(window, cx))),
            );
        v_flex()
            .flex_none()
            .px(px(ROW_INSET))
            .pt(px(6.))
            .pb(px(4.))
            .child(field)
            .when(!self.filter.is_empty(), |d| d.child(self.result_line(cx)))
    }

    /// How many rows match and how fast, and Save view for a new filter.
    fn result_line(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let text = self.filter.trim();
        let saved = self.kind_views().any(|v| v.query == text);
        let total: u32 = self.counts.iter().map(|(_, n)| n).sum();
        let result = match (self.counts_ready, self.rows.first_page_ms) {
            (true, Some(ms)) => format!("{total} results \u{b7} {ms:.0} ms"),
            (false, Some(ms)) => format!("{ms:.0} ms"),
            _ => "Searching".to_owned(),
        };
        h_flex()
            .h(scaled(26.))
            .pl(px(ROW_PADDING))
            .pr(px(4.))
            .items_center()
            .text_small()
            .text_color(cx.palette().text_muted)
            .child(div().id("queue-result-count").flex_1().child(result))
            .when(!text.is_empty() && !saved, |d| {
                d.child(
                    Button::new("queue-save-view")
                        .ghost()
                        .xsmall()
                        .label("Save view")
                        .on_click(cx.listener(|this, _, window, cx| this.save_view(&SaveView, window, cx))),
                )
            })
    }
}

/// A menu item that runs on the queue.
fn queue_item(
    queue: &WeakEntity<Queue>,
    label: impl Into<SharedString>,
    run: impl Fn(&mut Queue, &mut Window, &mut Context<Queue>) + 'static,
) -> PopupMenuItem {
    let queue = queue.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let _ = queue.update(cx, |q, cx| run(q, window, cx));
    })
}

/// Repository, number and author. The repository shows without its owner, as
/// in the sidebar; its tooltip has both.
fn facts_line(row: &QueueRow, row_ix: usize, cx: &App) -> Div {
    let p = cx.palette();
    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .items_center()
        .text_small()
        .text_color(p.text_muted)
        .overflow_hidden()
        .when(!row.repo.is_empty(), |d| {
            let full: SharedString = row.repo.clone().into();
            let name = row.repo.rsplit('/').next().unwrap_or(&row.repo).to_owned();
            d.child(crate::repo_color::dot(&row.repo, cx)).child(
                div()
                    .id(("queue-repo", row_ix))
                    .min_w_0()
                    .truncate()
                    .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                    .child(name),
            )
        })
        .when_some(row.number, |d, number| {
            d.child(div().id(("queue-number", row_ix)).test_support().flex_none().child(format!("#{number}")))
        })
        .children(row.author.as_ref().map(|login| author(login, row.bot, row_ix, p)))
}

/// The right end of the facts: the state of the checks, and what happened.
fn status(row: &QueueRow, row_ix: usize, p: &Palette) -> Div {
    let reason = row.reason.map(|reason| {
        let color = match reason {
            RowReason::ChecksFailed | RowReason::ChangesRequested => p.closed.fg,
            RowReason::Approved => p.open.fg,
            RowReason::NewComments(_) | RowReason::NewCommits => p.accent_text,
        };
        div().id(("queue-reason", row_ix)).test_support().text_color(color).child(reason.label())
    });
    // "Checks failed" says it already.
    let check = row.checks.filter(|_| row.reason != Some(RowReason::ChecksFailed)).map(|state| match state {
        CheckState::Success => (IconName::Check, p.open.fg),
        CheckState::Failure => (IconName::X, p.closed.fg),
        CheckState::Pending => (IconName::Clock, p.pending.fg),
    });
    h_flex()
        .flex_none()
        .gap(px(6.))
        .items_center()
        .text_small()
        .font_weight(FontWeight::MEDIUM)
        .children(check.map(|(icon, color)| Icon::new(icon).with_size(px(14.)).flex_none().text_color(color)))
        .children(reason)
}

/// The author gives way before the repo name does: when it does not fit
/// whole, it wraps below the one visible line.
fn author(login: &str, bot: bool, row_ix: usize, p: &Palette) -> Div {
    let who = h_flex()
        .id(("queue-author", row_ix))
        .test_support()
        .flex_none()
        .max_w(scaled(160.))
        .gap(px(6.))
        .items_center()
        .child("\u{b7}")
        .child(div().truncate().child(login.to_owned()))
        .when(bot, |d| {
            d.child(pill("bot").border_1().border_color(p.border_strong))
        });
    h_flex()
        .flex_wrap()
        .flex_shrink(1000.)
        .min_w_0()
        .h(scaled(16.))
        .overflow_hidden()
        .child(div().h_full())
        .child(who)
}

/// The right-click menu of a row: the actions of the reading pane that apply
/// to it. `own`: the viewer wrote it, so GitHub refuses their approval.
pub(super) fn row_menu(kind: QueueKind, row: &QueueRow, own: bool, menu: PopupMenu, queue: &WeakEntity<Queue>) -> PopupMenu {
    let item = |label: &'static str, action: &dyn gpui_kit::Action| {
        let (queue, key, action) = (queue.clone(), row.key.clone(), action.boxed_clone());
        PopupMenuItem::new(label).action(action.boxed_clone()).on_click(move |_, window, cx| {
            // Only while the row is still selected: a sync under the open
            // menu can drop it and select its neighbour.
            let on_show = queue.read_with(cx, |q, _| q.rows.selected_row().is_some_and(|r| r.key == key));
            if on_show.unwrap_or(false) {
                window.dispatch_action(action.boxed_clone(), cx);
            }
        })
    };
    let cached = row.issue_id.is_some();
    let toggle = match row.state {
        Some(IssueState::Open) => Some("Close"),
        Some(IssueState::Closed) => Some("Reopen"),
        _ => None,
    };
    menu.when(cached, |m| m.item(item("Open in new tab", &OpenSelected)))
        .item(item("Open on GitHub", &OpenOnGitHub))
        .item(item("Copy link", &CopyLink))
        .when(cached, |m| {
            m.separator()
                .when(row.is_pr && !own && row.state == Some(IssueState::Open), |m| m.item(item("Approve", &Approve)))
                .item(item("Reply", &Reply))
                .item(item("Labels\u{2026}", &EditLabels))
                .item(item("Assignees\u{2026}", &EditAssignees))
                .when_some(toggle, |m, label| m.item(item(label, &ToggleState)))
        })
        .when(kind == QueueKind::Inbox, |m| {
            m.separator().item(item("Done", &Done)).item(item("Snooze", &Snooze))
        })
}

/// The queue's repo filter: "All repos", then each pinned repo with its dot.
/// Also built by `--open-menu` (see `menu_preview.rs`).
pub fn repo_filter_menu(
    repos: Rc<Vec<(String, i64)>>,
    queue: WeakEntity<Queue>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |mut menu, _, _| {
        let all = queue.clone();
        menu = menu.item(PopupMenuItem::new("All repos").on_click(move |_, window, cx| {
            let _ = all.update(cx, |q, cx| q.pick_repo(None, window, cx));
        }));
        for (name, id) in repos.iter() {
            let queue = queue.clone();
            let (name, repo_id) = (name.clone(), Some(*id));
            menu = menu.item(
                PopupMenuItem::element(move |_, cx| {
                    h_flex().gap(px(8.)).items_center().child(crate::repo_color::dot(&name, cx)).child(name.clone())
                })
                .on_click(move |_, window, cx| {
                    let _ = queue.update(cx, |q, cx| q.pick_repo(repo_id, window, cx));
                }),
            );
        }
        menu
    }
}
