//! Repository colours in views: the dot before a repo name and the "Colour"
//! menu that picks one. Hues and per-theme tuning live in `theme.rs`
//! ([`REPO_HUES`], [`RepoColors`]); the pick is stored in `repos.color`.

use fl_db::queries::repo;
use gpui_kit::component::h_flex;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, AppContext as _, Div, Entity, ParentElement as _, Styled as _, px};

use crate::parts::{self, DOT, DOT_LARGE};
use crate::store::Store;
use crate::theme::{ActivePalette as _, REPO_HUES, RepoColors, repo_color};

/// The dot of the repository `owner/name`.
pub fn dot(full_name: &str, cx: &App) -> Div {
    parts::dot(DOT, repo_color(full_name, cx))
}

/// Pick colour `index` (`None`: back to the one from the name) for a repo:
/// saved in the background, shown at once in every window. If it cannot be
/// saved, the old one comes back.
pub fn set(store: &Entity<Store>, repo_id: i64, full_name: &str, index: Option<u8>, cx: &mut App) {
    let colors = cx.default_global::<RepoColors>();
    let before = colors.picked(full_name);
    colors.set(full_name, index);
    cx.refresh_windows();
    let db = store.read(cx).db().clone();
    let write = cx.background_spawn(async move { db.write(|c| repo::set_color(c, repo_id, index)) });
    let (store, full_name) = (store.clone(), full_name.to_owned());
    cx.spawn(async move |cx| {
        if let Err(e) = write.await {
            cx.update(|cx| {
                cx.global_mut::<RepoColors>().set(&full_name, before);
                cx.refresh_windows();
                Store::notice(&store, format!("Cannot save the colour: {e}"), cx);
            });
        }
    })
    .detach();
}

/// "Automatic" plus the ten colours, the repo's current pick checked.
pub fn menu_items(mut menu: PopupMenu, store: &Entity<Store>, repo_id: i64, full_name: &str, cx: &App) -> PopupMenu {
    let picked = cx.try_global::<RepoColors>().and_then(|c| c.picked(full_name));
    let auto_name = full_name.to_owned();
    let auto_store = store.clone();
    menu = menu.item(
        PopupMenuItem::new("Automatic")
            .checked(picked.is_none())
            .on_click(move |_, _, cx| set(&auto_store, repo_id, &auto_name, None, cx)),
    );
    for (i, (_, name)) in REPO_HUES.iter().enumerate() {
        let i = i as u8;
        let full_name = full_name.to_owned();
        let store = store.clone();
        let label = *name;
        menu = menu.item(
            PopupMenuItem::element(move |_, cx| {
                let c = cx.palette().repo(i);
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(parts::dot(DOT_LARGE, c))
                    .child(label)
            })
            .checked(picked == Some(i))
            .on_click(move |_, _, cx| set(&store, repo_id, &full_name, Some(i), cx)),
        );
    }
    menu
}
