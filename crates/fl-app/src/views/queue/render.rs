//! How the queue draws: header, query bar, rows and their menus.

use std::rc::Rc;

use fl_types::{CheckState, IssueState, QueueGroup, QueueKind, RowReason};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity,
    Window, div, px,
};

use super::{Item, OpenSelected, Queue, SaveView, ToggleGrouped, UNREAD, has_term};
use crate::bench;
use crate::icons::{self, ListIcons, Mark};
use crate::motion::{DropdownMenu as _, hover_bg};
use crate::theme::{ActivePalette as _, TextScale as _, GROUP_HEADER, PANE_HEADER, RADIUS, RADIUS_SM, ROW_HEIGHT, scaled};
use crate::views::empty_state;
use crate::views::reading::{
    Approve, CopyLink, Done, EditAssignees, EditLabels, OpenOnGitHub, Reply, Snooze, ToggleState,
};
use crate::views::rows::LOAD_AHEAD;
use crate::workspace::OpenMergeBatch;

impl Render for Queue {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.rem_size() != self.sizes_rem {
            self.sizes_rem = window.rem_size();
            self.measure();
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
        let p = *cx.palette();
        let total: u32 = self.counts.iter().map(|(_, n)| n).sum();
        let counts_ready = self.counts_ready;
        let header = h_flex()
            .flex_none()
            .h(scaled(PANE_HEADER))
            .pl(px(20.))
            .pr(px(12.))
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
                    .child(self.title.clone()),
            )
            .when(counts_ready, |d| {
                d.child(div().flex_none().text_secondary().text_color(p.text_muted).child(total.to_string()))
            })
            .child(div().flex_1())
            .when(self.query.kind == QueueKind::Inbox, |d| {
                d.child(self.more_menu(cx))
            })
            .when(self.query.kind != QueueKind::Home, |d| d.child(self.filter_button(cx)));

        let undo = (!self.pending_done.is_empty()).then(|| {
            let n = self.pending_done.len();
            h_flex()
                .id("queue-undo")
                .test_support()
                .flex_none()
                .h(scaled(30.))
                .px(px(20.))
                .gap(px(8.))
                .items_center()
                .bg(p.raised)
                .text_secondary()
                .child(format!("{n} marked done"))
                .child(div().flex_1())
                .child(
                    Button::new("queue-undo-button")
                        .ghost()
                        .small()
                        .label("Undo")
                        .on_click(cx.listener(|this, _, _, cx| this.undo_done(cx))),
                )
        });

        let body = if self.rows.items.is_empty() {
            empty_state(&[self.empty_text()], cx)
                .when(self.filtered(), |d| {
                    d.child(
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
            let list = v_virtual_list(cx.entity(), "queue-list", self.sizes.clone(), |this, range, _, cx| {
                if range.end + LOAD_AHEAD >= this.items.len() {
                    this.rows.load_more(cx);
                }
                range
                    .map(|ix| match this.items[ix] {
                        Item::Header(group) => this.header_element(group, cx),
                        Item::Row(row_ix) => {
                            let row = |ix: Option<usize>| ix.and_then(|ix| this.items.get(ix)).is_some_and(|i| matches!(i, Item::Row(_)));
                            this.row_element(row_ix, row(ix.checked_sub(1)), row(Some(ix + 1)), cx)
                        }
                    })
                    .collect()
            })
            .track_scroll(&self.scroll);
            div().relative().flex_1().min_h_0().child(list).vertical_scrollbar(&self.scroll).into_any_element()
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
            .size_full()
            .bg(cx.palette().surface)
            .child(header)
            .child(self.query_bar(cx))
            .children(undo)
            .child(body)
    }
}

impl Queue {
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
            .px(px(20.))
            .pt(px(10.))
            .pb(px(4.))
            .gap(px(6.))
            .items_center()
            .text_label()
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_muted)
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
            .when(self.counts_ready, |d| d.child(div().text_color(p.text_faint).child(count.to_string())))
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
                        .on_click(cx.listener(move |this, _, _, cx| this.done_all(Some(group), false, cx))),
                )
            })
            .into_any_element()
    }

    /// `up` / `down`: the row above / below is in the same group (the line of
    /// [`ListIcons::Graph`] goes on).
    fn row_element(&self, row_ix: usize, up: bool, down: bool, cx: &Context<Self>) -> AnyElement {
        let row = &self.rows.items[row_ix];
        let p = cx.palette();
        let mono = cx.theme().mono_font_family.clone();
        let selected = self.rows.selected == Some(row_ix);
        let mark = Mark::new(row.is_pr, row.state, row.draft);
        let style = ListIcons::get(cx);
        let queue = cx.weak_entity();

        let drafts = row.issue_id.filter(|_| row.is_pr).is_some_and(|id| self.store.read(cx).drafts().read(cx).count(id) > 0);
        let check = row.checks.map(|state| match state {
            CheckState::Success => (IconName::Check, p.open.fg),
            CheckState::Failure => (IconName::X, p.closed.fg),
            CheckState::Pending => (IconName::Clock, p.pending.fg),
        });
        let author = row.author.as_ref().map(|login| {
            let who = h_flex()
                .id(("queue-author", row_ix))
                .test_support()
                .flex_none()
                .max_w(scaled(160.))
                .gap(px(6.))
                .items_center()
                .child("\u{b7}")
                .child(fl_ui::avatar(login, 14., p.avatar(login)))
                .child(div().truncate().child(login.clone()))
                .when(row.bot, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(4.))
                            .rounded(RADIUS_SM)
                            .border_1()
                            .border_color(p.border_strong)
                            .text_label()
                            .child("bot"),
                    )
                });
            // The author gives way before the repo name does: when it does not
            // fit whole, it wraps below the one visible line.
            h_flex()
                .flex_wrap()
                .flex_shrink(1000.)
                .min_w_0()
                .h(scaled(16.))
                .overflow_hidden()
                .child(div().h_full())
                .child(who)
        });
        let reason = row.reason.map(|reason| {
            let color = match reason {
                RowReason::ChecksFailed | RowReason::ChangesRequested => p.closed.fg,
                RowReason::Approved => p.open.fg,
                RowReason::NewComments(_) | RowReason::NewCommits => p.accent,
            };
            div().id(("queue-reason", row_ix)).test_support().text_color(color).child(reason.label())
        });

        div()
            .relative()
            .w_full()
            .h(scaled(ROW_HEIGHT))
            .px(px(8.))
            .child(
                h_flex()
                    .id(("queue-row", row_ix))
                    .test_support()
                    .size_full()
                    .px(px(12.))
                    .gap(px(12.))
                    .items_center()
                    .rounded(RADIUS)
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.select(Some(row_ix), cx);
                        if ev.click_count() >= 2 {
                            this.open(window, cx);
                        }
                    }))
                    // Before the menu opens, so it is this row's menu.
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| this.select(Some(row_ix), cx)))
                    .map(|d| hover_bg(d, if selected { p.selected } else { p.hover.opacity(0.) }, (!selected).then_some(p.hover)))
                    .child(mark.icon(style).with_size(px(16.)).flex_none().text_color(mark.color(p).fg))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(
                                div()
                                    .truncate()
                                    .text_body()
                                    .map(|d| {
                                        if row.unread {
                                            d.font_weight(FontWeight::MEDIUM).text_color(p.text_strong)
                                        } else {
                                            d.text_color(p.text_read)
                                        }
                                    })
                                    .child(row.title.clone()),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .text_small()
                                    .text_color(p.text_muted)
                                    .overflow_hidden()
                                    .when(!row.repo.is_empty(), |d| d.child(crate::repo_color::dot(&row.repo, cx)))
                                    .when(!row.repo.is_empty(), |d| {
                                        d.child(div().min_w_0().truncate().font_family(mono.clone()).text_label().child(row.repo.clone()))
                                    })
                                    .when_some(row.number, |d, number| {
                                        d.child(
                                            div()
                                                .id(("queue-number", row_ix))
                                                .test_support()
                                                .flex_none()
                                                .font_family(mono)
                                                .text_label()
                                                .child(format!("#{number}")),
                                        )
                                    })
                                    .children(author)
                                    .when_some(check, |d, (icon, color)| {
                                        d.child(Icon::new(icon).with_size(px(12.)).flex_none().text_color(color))
                                    }),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .gap(px(6.))
                            .items_end()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .when(drafts, |d| {
                                        d.child(
                                            div()
                                                .id(("queue-drafts", row_ix))
                                                .test_support()
                                                .px(px(5.))
                                                .rounded(RADIUS_SM)
                                                .border_1()
                                                .border_dashed()
                                                .border_color(p.pending.fg)
                                                .text_color(p.pending.fg)
                                                .child("drafts"),
                                        )
                                    })
                                    .child(crate::text::ago(fl_sync::now() - row.updated_at)),
                            )
                            .map(|d| match reason {
                                Some(reason) => d.child(reason),
                                None => d.child(div().size(px(7.)).rounded_full().when(row.unread, |d| d.bg(p.accent))),
                            }),
                    )
                    .context_menu(move |menu, _, cx| match queue.upgrade() {
                        Some(queue) => row_menu(&queue, menu, cx),
                        None => menu,
                    }),
            )
            // The row's padding (8 + 12) and half of its 16 px mark.
            .when(style == ListIcons::Graph, |d| d.child(icons::graph_line(28., up, down, p)))
            .into_any_element()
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
        let button = Button::new("queue-repo-filter").outline().small().dropdown_caret(true);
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

    /// Inbox: the header's "..." menu.
    fn more_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let queue = cx.weak_entity();
        Button::new("queue-more").ghost().small().icon(IconName::Ellipsis).tooltip("More").dropdown_menu(move |menu, _, _| {
            let queue = queue.clone();
            menu.item(PopupMenuItem::new("Mark done: merged and closed").on_click(move |_, _, cx| {
                let _ = queue.update(cx, |q, cx| q.done_all(None, true, cx));
            }))
        })
    }

    /// The `/` row under the header, and the result line when a filter is set.
    fn query_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let text = self.filter.trim();
        let saved = self.kind_views().any(|v| v.query == text);
        let views: Vec<String> = self.kind_views().map(|v| v.query.clone()).collect();
        let queue = cx.weak_entity();
        let unread = has_term(&self.filter, UNREAD);
        let total: u32 = self.counts.iter().map(|(_, n)| n).sum();
        let result = match (self.counts_ready, self.rows.first_page_ms) {
            (true, Some(ms)) => format!("{total} results \u{b7} {ms:.0} ms"),
            (false, Some(ms)) => format!("{ms:.0} ms"),
            _ => "Searching".to_owned(),
        };
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(p.border)
            .text_secondary()
            .child(
                h_flex()
                    .key_context("QueryBar")
                    .on_action(cx.listener(Self::escape_filter))
                    // The buttons move to a second line when the field would
                    // get less than its minimum width beside them.
                    .flex_wrap()
                    .min_h(scaled(30.))
                    .px(px(12.))
                    .pb(px(3.))
                    .gap_x(px(6.))
                    .gap_y(px(3.))
                    .items_center()
                    // A field, not text: its own fill and border set it apart
                    // from the ghost buttons beside it.
                    .child(
                        h_flex()
                            .id("queue-filter")
                            .test_support()
                            .flex_1()
                            .min_w(scaled(160.))
                            .h(scaled(24.))
                            .px(px(8.))
                            .gap(px(6.))
                            .items_center()
                            .rounded(RADIUS)
                            .bg(p.control)
                            .border_1()
                            .border_color(p.border_strong)
                            .child(div().text_color(p.text_faint).child("/"))
                            .child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).bordered(false))),
                    )
                    .child(h_flex().flex_none().gap(px(6.)).items_center().child(
                        Button::new("queue-grouped")
                            .ghost()
                            .small()
                            .label("Grouped")
                            .selected(!self.query.flat)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_grouped(&ToggleGrouped, window, cx))),
                    )
                    .child(
                        Button::new("queue-unread")
                            .ghost()
                            .small()
                            .label("Unread")
                            .selected(unread)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_unread(window, cx))),
                    )
                    .child(Button::new("queue-views").ghost().small().label("Views").dropdown_caret(true).dropdown_menu(
                        move |mut menu, _, _| {
                            for query in &views {
                                let (queue, text) = (queue.clone(), query.clone());
                                menu = menu.item(PopupMenuItem::new(query.clone()).on_click(move |_, window, cx| {
                                    let _ = queue.update(cx, |q, cx| q.set_filter_text(&text, window, cx));
                                }));
                            }
                            if !views.is_empty() {
                                menu = menu.separator();
                            }
                            let queue = queue.clone();
                            menu.item(PopupMenuItem::new("Clear filter").on_click(move |_, window, cx| {
                                let _ = queue.update(cx, |q, cx| q.set_filter_text("", window, cx));
                            }))
                        },
                    ))),
            )
            .when(!self.filter.is_empty(), |d| {
                d.child(
                    h_flex()
                        .h(scaled(26.))
                        .px(px(12.))
                        .gap(px(8.))
                        .items_center()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(div().id("queue-result-count").child(result))
                        .child(div().flex_1())
                        .when(!text.is_empty() && !saved, |d| {
                            d.child(
                                Button::new("queue-save-view")
                                    .ghost()
                                    .small()
                                    .label("Save view")
                                    .on_click(cx.listener(|this, _, window, cx| this.save_view(&SaveView, window, cx))),
                            )
                        }),
                )
            })
    }
}

/// The right-click menu of the selected row: the actions of the reading pane
/// that apply to it.
fn row_menu(queue: &Entity<Queue>, menu: PopupMenu, cx: &App) -> PopupMenu {
    let this = queue.read(cx);
    let Some(row) = this.rows.selected_row() else { return menu };
    let item = |label: &'static str, action: &dyn gpui_kit::Action| {
        let (queue, key, action) = (queue.downgrade(), row.key.clone(), action.boxed_clone());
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
                .when(row.is_pr && row.state == Some(IssueState::Open), |m| m.item(item("Approve", &Approve)))
                .item(item("Reply", &Reply))
                .item(item("Labels\u{2026}", &EditLabels))
                .item(item("Assignees\u{2026}", &EditAssignees))
                .when_some(toggle, |m, label| m.item(item(label, &ToggleState)))
        })
        .when(this.query.kind == QueueKind::Inbox, |m| {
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
