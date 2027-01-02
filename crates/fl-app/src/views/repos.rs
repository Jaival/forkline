//! Repositories (every known repo but Explore-only ones) and Starred: a name
//! filter and a list of repos. `Enter` opens the repo, `p` pins it.

use std::sync::Arc;

use fl_db::queries::repo;
use fl_types::{PAGE_MAX, RepoFilter, RepoRow, Scope};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window, div, px,
};

use super::queue::FocusFilter;
use super::rows::{self, Fetch, RowActions, HasRows, Rows};
use super::{Built, TogglePin};
use crate::theme::ActivePalette as _;
use crate::bench;
use crate::parts::search_field;
use crate::store::{self, Store};
use crate::view_ref::ViewRef;
use crate::theme::{Palette, ROW_HEIGHT, TextScale as _};


pub struct ReposView {
    store: Entity<Store>,
    starred: bool,
    rows: Rows<RepoRow>,
    filter: String,
    input: Entity<InputState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

fn fetch(starred: bool, query: String) -> Fetch<RepoRow> {
    let filter = RepoFilter { query, starred_only: starred };
    Arc::new(move |c, req| repo::list(c, &filter, req))
}

/// Pin or unpin a repo, then tell the views. Pinning starts its deep sync.
pub(super) fn set_pinned(store: &Entity<Store>, repo_id: i64, pinned: bool, cx: &mut App) {
    let store = store.clone();
    let (db, sync) = (store.read(cx).db().clone(), store.read(cx).sync().clone());
    let task = cx.background_spawn(async move { db.write(|c| repo::set_pinned(c, repo_id, pinned)) });
    cx.spawn(async move |cx| {
        match task.await {
            Ok(true) => {
                cx.update(|cx| Store::emit_changed(&store, Scope::REPOS, cx));
                if pinned {
                    sync.wake();
                }
            }
            Ok(false) => {}
            Err(e) => {
                let what = if pinned { "pin" } else { "unpin" };
                cx.update(|cx| Store::notice(&store, format!("Cannot {what} the repository: {e}"), cx));
            }
        }
    })
    .detach();
}

/// Pick a pinned repo's sync scope (`true` = only items that involve the
/// viewer), then sync it again.
pub(super) fn set_sync_mine(store: &Entity<Store>, repo_id: i64, mine: bool, cx: &mut App) {
    let store = store.clone();
    let (db, sync) = (store.read(cx).db().clone(), store.read(cx).sync().clone());
    let task = cx.background_spawn(async move { db.write(|c| repo::set_sync_mine(c, repo_id, mine)) });
    cx.spawn(async move |cx| {
        match task.await {
            Ok(()) => {
                cx.update(|cx| Store::emit_changed(&store, Scope::REPOS, cx));
                sync.wake();
            }
            Err(e) => cx.update(|cx| Store::notice(&store, format!("Cannot save what is synced: {e}"), cx)),
        }
    })
    .detach();
}

/// `owner / name` with the starred and pinned marks.
pub(super) fn repo_title(owner: &str, name: &str, starred: bool, pinned: bool, p: &Palette) -> Div {
    h_flex()
        .gap(px(6.))
        .items_center()
        .text_body()
        .child(div().text_color(p.text_muted).child(format!("{owner} /")))
        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(name.to_owned()))
        .when(starred, |d| d.child(Icon::new(IconName::Star).with_size(px(12.)).text_color(p.pending.fg)))
        .when(pinned, |d| d.child(Icon::new(IconName::Pin).with_size(px(12.)).text_color(p.text_muted)))
}

/// The description line, or "No description.".
pub(super) fn repo_description(description: Option<&str>, p: &Palette) -> Div {
    div()
        .truncate()
        .text_small()
        .text_color(p.text_muted)
        .child(description.unwrap_or("No description.").to_owned())
}

/// The language column.
pub(super) fn repo_language(language: Option<&str>) -> Div {
    div().w(px(72.)).truncate().child(language.unwrap_or_default().to_owned())
}

/// The star count column.
pub(super) fn repo_stars(stars: u32) -> Div {
    h_flex()
        .w(px(64.))
        .justify_end()
        .gap(px(4.))
        .child(Icon::new(IconName::Star).with_size(px(12.)))
        .child(stars.to_string())
}

/// The Pin / Unpin button of row `ix`.
pub(super) fn pin_button(id: &'static str, ix: usize, store: Entity<Store>, repo_id: i64, pinned: bool) -> Button {
    Button::new((id, ix))
        .ghost()
        .xsmall()
        .w(px(52.))
        .label(if pinned { "Unpin" } else { "Pin" })
        .on_click(move |_, _, cx| set_pinned(&store, repo_id, !pinned, cx))
}

impl ReposView {
    pub fn build(store: Entity<Store>, starred: bool, window: &mut Window, cx: &mut App) -> Built {
        let view = cx.new(|cx| Self::new(store, starred, window, cx));
        let focus = view.read(cx).focus.clone();
        Built { view: view.into(), focus }
    }

    fn new(store: Entity<Store>, starred: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut rows = Rows::new(store.clone(), fetch(starred, String::new()), PAGE_MAX, |a: &RepoRow, b| a.id == b.id);
        rows.load_now(cx);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name"));
        let subscriptions = vec![
            store::on_change(cx, &store, Scope::REPOS | Scope::ISSUES, |this: &mut Self, cx| this.rows.reload(cx)),
            cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.filter = input.read(cx).value().trim().to_owned();
                    this.rows.reset(fetch(this.starred, this.filter.clone()), cx);
                }
                InputEvent::PressEnter { .. } => window.focus(&this.focus, cx),
                _ => {}
            }),
        ];
        Self { store, starred, rows, filter: String::new(), input, focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    fn focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Esc in the filter: clear it, then give the keys back to the list.
    fn escape_filter(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if !self.filter.is_empty() {
            // `set_value` sends no `Change`.
            self.input.update(cx, |input, cx| input.set_value("", window, cx));
            self.filter.clear();
            self.rows.reset(fetch(self.starred, String::new()), cx);
        }
        window.focus(&self.focus, cx);
    }

    fn toggle_pin(&mut self, _: &TogglePin, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.selected_row() {
            set_pinned(&self.store, row.id, !row.pinned, cx);
        }
    }

    fn row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let theme = *cx.palette();
        let r = &self.rows.items[ix];
        let (id, pinned) = (r.id, r.pinned);
        let muted = theme.text_muted;
        rows::row_shell("repos-row", ix, ROW_HEIGHT, self, cx)
            .child(Icon::new(IconName::BookMarked).with_size(px(14.)).text_color(muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(repo_title(&r.owner, &r.name, r.starred, pinned, &theme))
                    .child(repo_description(r.description.as_deref(), &theme)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(16.))
                    .items_center()
                    .text_small()
                    .text_color(muted)
                    .child(format!("{} PRs \u{b7} {} issues", r.open_prs, r.open_issues))
                    .child(repo_language(r.language.as_deref()))
                    .child(repo_stars(r.stars)),
            )
            .child(pin_button("repo-pin", ix, store, id, pinned))
            .into_any_element()
    }

    #[cfg(test)]
    pub(super) fn names(&self) -> Vec<String> {
        self.rows.items.iter().map(|r| format!("{}/{}", r.owner, r.name)).collect()
    }

    #[cfg(test)]
    pub(super) fn input(&self) -> &Entity<InputState> {
        &self.input
    }
}

impl HasRows for ReposView {
    type Row = RepoRow;

    super::rows::rows_field!();
}

impl RowActions for ReposView {
    fn open_ref(&self, row: &RepoRow) -> Option<ViewRef> {
        Some(ViewRef::Repo { repo_id: row.id })
    }

    fn menu(&self, row: &RepoRow, menu: PopupMenu, _: &WeakEntity<Self>, _: &App) -> PopupMenu {
        rows::repo_menu(menu, &row.owner, &row.name, row.pinned)
    }
}

impl Render for ReposView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rows.loaded {
            bench::ready(if self.starred { "starred" } else { "repos" }, window, cx);
        }
        let theme = *cx.palette();
        let header = rows::header(if self.starred { "Starred" } else { "Repositories" }, None, cx)
            .child(div().flex_1())
            .child(
                search_field(&self.input, theme.bg, &theme)
                    .key_context("RepoFilter")
                    .on_action(cx.listener(Self::escape_filter))
                    .w(px(260.))
                    .pr(px(10.))
                    .child(div().text_color(theme.text_faint).child("/")),
            );
        let body = if self.rows.items.is_empty() {
            let text = if self.rows.failed {
                "Could not read the local repository cache."
            } else if !self.filter.is_empty() {
                "No repositories match."
            } else if self.starred {
                "No starred repositories yet."
            } else {
                "No repositories cached yet."
            };
            super::empty::empty_state(&[text], cx).into_any_element()
        } else {
            rows::list("repos-list", cx, self, Self::row)
        };
        let root = v_flex()
            .key_context("List")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::focus_filter))
            .on_action(cx.listener(Self::toggle_pin))
            .size_full()
            .bg(cx.palette().surface)
            .child(header)
            .child(body);
        rows::list_keys(root, cx)
    }
}

#[cfg(test)]
mod tests;
