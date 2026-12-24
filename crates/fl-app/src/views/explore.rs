//! Explore: repos the people you follow starred lately, newest star first.
//! `Enter` opens the repo; `p` or the row button pins it (and so syncs it).

use std::sync::Arc;

use fl_db::queries::explore;
use fl_types::{ExploreRow, PAGE_MAX, Scope};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window, div, px,
};

use super::repos::{pin_button, repo_description, repo_language, repo_stars, repo_title, set_pinned};
use super::{Built, TogglePin};
use super::rows::{self, RowActions, HasRows, Rows};
use crate::theme::ActivePalette as _;
use crate::bench;
use crate::store::{self, Store};
use crate::view_ref::ViewRef;
use crate::theme::{EXPLORE_ROW, TextScale as _};


pub struct ExploreView {
    store: Entity<Store>,
    rows: Rows<ExploreRow>,
    focus: FocusHandle,
    _store: Subscription,
}

/// "starred by ann, bob and 3 others".
fn starred_by(row: &ExploreRow) -> String {
    let names = row.starred_by.join(", ");
    match row.starred_by_count.saturating_sub(row.starred_by.len() as u32) {
        0 => format!("starred by {names}"),
        1 => format!("starred by {names} and 1 other"),
        n => format!("starred by {names} and {n} others"),
    }
}

impl ExploreView {
    pub fn build(store: Entity<Store>, _: &mut Window, cx: &mut App) -> Built {
        let view = cx.new(|cx| {
            let mut rows = Rows::new(store.clone(), Arc::new(explore::feed), PAGE_MAX, |a: &ExploreRow, b| a.repo_id == b.repo_id);
            rows.load_now(cx);
            let _store = store::on_change(cx, &store, Scope::REPOS, |this: &mut Self, cx| this.rows.reload(cx));
            Self { store, rows, focus: cx.focus_handle(), _store }
        });
        let focus = view.read(cx).focus.clone();
        Built { view: view.into(), focus }
    }

    fn toggle_pin(&mut self, _: &TogglePin, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.selected_row() {
            set_pinned(&self.store, row.repo_id, !row.pinned, cx);
        }
    }

    fn row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let theme = *cx.palette();
        let r = &self.rows.items[ix];
        let (id, pinned) = (r.repo_id, r.pinned);
        let muted = theme.text_muted;
        rows::row_shell("explore-row", ix, EXPLORE_ROW, self, cx)
            .child(Icon::new(IconName::BookMarked).with_size(px(14.)).text_color(muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(repo_title(&r.owner, &r.name, r.starred, pinned, &theme))
                    .child(repo_description(r.description.as_deref(), &theme))
                    .child(
                        div()
                            .truncate()
                            .text_small()
                            .text_color(muted)
                            .child(format!("{} \u{b7} {}", starred_by(r), crate::text::ago(fl_sync::now() - r.last_starred_at))),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(16.))
                    .items_center()
                    .text_small()
                    .text_color(muted)
                    .child(repo_language(r.language.as_deref()))
                    .child(repo_stars(r.stars)),
            )
            .child(pin_button("explore-pin", ix, store, id, pinned))
            .into_any_element()
    }

    #[cfg(test)]
    pub(super) fn names(&self) -> Vec<String> {
        self.rows.items.iter().map(|r| format!("{}/{}", r.owner, r.name)).collect()
    }
}

impl HasRows for ExploreView {
    type Row = ExploreRow;

    super::rows::rows_field!();
}

impl RowActions for ExploreView {
    fn open_ref(&self, row: &ExploreRow) -> Option<ViewRef> {
        Some(ViewRef::Repo { repo_id: row.repo_id })
    }

    fn menu(&self, row: &ExploreRow, menu: PopupMenu, _: &WeakEntity<Self>) -> PopupMenu {
        rows::repo_menu(menu, &row.owner, &row.name, row.pinned)
    }
}

impl Render for ExploreView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rows.loaded {
            bench::ready("explore", window, cx);
        }
        let theme = *cx.palette();
        let header = rows::header(cx)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Explore"))
            .child(div().text_small().text_color(theme.text_muted).child("Recent stars from people you follow"));
        let body = if self.rows.items.is_empty() {
            super::empty_state(
                &[if self.rows.failed {
                    "Could not read the local Explore cache."
                } else {
                    "Follow people on GitHub to see what they star here."
                }],
                cx,
            )
            .into_any_element()
        } else {
            rows::list("explore-list", cx, self, Self::row)
        };
        let root = v_flex()
            .key_context("List")
            .track_focus(&self.focus)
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
