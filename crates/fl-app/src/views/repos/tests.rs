use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Focusable as _, TestAppContext};

use super::*;
use crate::test_support::{active, press, query_i64, start_on, tabs, type_text, write};

const SEED: &str = "
    INSERT INTO repos(id, node_id, owner, name, description, language, stars, starred, pinned, explore_only, updated_at) VALUES
      (1,'R1','o','beta','second',  'Rust', 10, 1, 0, 0, 0),
      (2,'R2','o','alpha',NULL,     'Go',    5, 0, 1, 0, 0),
      (3,'R3','x','gamma','third',  NULL,    1, 1, 0, 0, 0),
      (4,'R4','z','explored','only from explore', NULL, 1, 0, 0, 1, 0);";

type Opened = (tempfile::TempDir, gpui_kit::AnyWindowHandle, Entity<crate::workspace::Workspace>, Entity<ReposView>);

fn open(cx: &mut TestAppContext, view: ViewRef) -> Opened {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start_on(cx, dir.path(), SEED, view);
    let view = active::<ReposView>(cx, handle, &ws);
    (dir, handle, ws, view)
}

fn names(cx: &mut TestAppContext, view: &Entity<ReposView>) -> Vec<String> {
    cx.read(|cx| view.read(cx).names())
}

fn selected(cx: &mut TestAppContext, view: &Entity<ReposView>) -> Option<i64> {
    cx.read(|cx| view.read(cx).rows.selected_row().map(|r| r.id))
}

#[gpui_kit::test]
fn repositories_list_every_repo_but_explore_only_ones(cx: &mut TestAppContext) {
    let (_d, _, _, view) = open(cx, ViewRef::Repos);
    assert_eq!(names(cx, &view), ["o/alpha", "o/beta", "x/gamma"]);
}

#[gpui_kit::test]
fn starred_lists_starred_repos_only(cx: &mut TestAppContext) {
    let (_d, _, _, view) = open(cx, ViewRef::Starred);
    assert_eq!(names(cx, &view), ["o/beta", "x/gamma"]);
}

#[gpui_kit::test]
fn j_k_move_from_no_selection(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Repos);
    assert_eq!(selected(cx, &view), None);
    press(cx, handle, "j");
    assert_eq!(selected(cx, &view), Some(2));
    press(cx, handle, "j");
    press(cx, handle, "j");
    press(cx, handle, "j");
    assert_eq!(selected(cx, &view), Some(3));
    press(cx, handle, "k");
    assert_eq!(selected(cx, &view), Some(1));
}

#[gpui_kit::test]
fn a_selected_row_that_leaves_passes_the_selection_to_its_neighbour(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Starred);
    press(cx, handle, "j");
    assert_eq!(selected(cx, &view), Some(1));
    // The row below takes its place.
    write(cx, "UPDATE repos SET starred = 0 WHERE id = 1; UPDATE repos SET starred = 1 WHERE id = 2;", Scope::REPOS);
    assert_eq!(names(cx, &view), ["o/alpha", "x/gamma"]);
    assert_eq!(selected(cx, &view), Some(2));
    // The last row left: the new last row.
    press(cx, handle, "j");
    write(cx, "UPDATE repos SET starred = 0 WHERE id = 3", Scope::REPOS);
    assert_eq!(selected(cx, &view), Some(2));
    // No rows, no selection.
    write(cx, "UPDATE repos SET starred = 0", Scope::REPOS);
    assert_eq!(selected(cx, &view), None);
}

#[gpui_kit::test]
fn the_row_menu_pins_the_clicked_repo_and_links_to_it(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Repos);
    press(cx, handle, "j");
    let menu = |cx: &mut TestAppContext, ix: usize| {
        cx.update_window(handle, |_, window, cx| window.right_click(("repos-row", 1usize), cx)).unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("popup-menu").click(ix, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    // Open | GitHub | link | --- | Pin.
    menu(cx, 4);
    assert_eq!(selected(cx, &view), Some(1));
    assert_eq!(query_i64(cx, "SELECT pinned FROM repos WHERE id = 1"), 1);
    assert_eq!(query_i64(cx, "SELECT pinned FROM repos WHERE id = 2"), 1, "the row selected before stays pinned");
    let beta = names(cx, &view).iter().position(|n| n == "o/beta");
    assert_eq!(beta, Some(1));
    menu(cx, 1);
    assert_eq!(cx.opened_url().as_deref(), Some("https://github.com/o/beta"));
}

#[gpui_kit::test]
fn enter_opens_the_repo(cx: &mut TestAppContext) {
    let (_d, handle, ws, _) = open(cx, ViewRef::Repos);
    press(cx, handle, "j");
    press(cx, handle, "enter");
    assert_eq!(tabs(cx, &ws), ["Inbox", "Repositories", "*o/alpha"]);
}

#[gpui_kit::test]
fn double_click_opens_the_repo(cx: &mut TestAppContext) {
    let (_d, handle, ws, view) = open(cx, ViewRef::Repos);
    cx.update_window(handle, |_, window, cx| window.click(("repos-row", 1usize), cx)).unwrap();
    assert_eq!(selected(cx, &view), Some(1));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.double_click(("repos-row", 1usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["Inbox", "Repositories", "*o/beta"]);
}

#[gpui_kit::test]
fn p_pins_and_unpins_the_selected_repo(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Repos);
    press(cx, handle, "j");
    press(cx, handle, "j");
    press(cx, handle, "p");
    assert_eq!(query_i64(cx, "SELECT pinned FROM repos WHERE id = 1"), 1);
    // The reload after the write keeps the selection and shows the pin.
    assert_eq!(selected(cx, &view), Some(1));
    cx.read(|cx| assert!(view.read(cx).rows.selected_row().unwrap().pinned));
    press(cx, handle, "p");
    assert_eq!(query_i64(cx, "SELECT pinned FROM repos WHERE id = 1"), 0);
}

#[gpui_kit::test]
fn pin_button_pins_its_row(cx: &mut TestAppContext) {
    let (_d, handle, _, _) = open(cx, ViewRef::Repos);
    cx.update_window(handle, |_, window, cx| window.click(("repo-pin", 2usize), cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(query_i64(cx, "SELECT pinned FROM repos WHERE id = 3"), 1);
}

/// A pin or a sync choice that cannot be saved says so.
#[gpui_kit::test]
fn a_failed_write_shows_a_notice(cx: &mut TestAppContext) {
    let (_d, handle, ws, view) = open(cx, ViewRef::Repos);
    write(cx, "CREATE TRIGGER t BEFORE UPDATE ON repos BEGIN SELECT RAISE(ABORT, 'disk full'); END;", Scope::REPOS);
    let notice = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.read(|cx| ws.read(cx).sync_watch().read(cx).notice().map(|n| n.to_string())).unwrap_or_default()
    };
    press(cx, handle, "j");
    press(cx, handle, "p");
    assert!(notice(cx).starts_with("Cannot unpin the repository: "), "{}", notice(cx));
    press(cx, handle, "j");
    press(cx, handle, "p");
    assert!(notice(cx).starts_with("Cannot pin the repository: "), "{}", notice(cx));
    let store = cx.read(|cx| view.read(cx).store.clone());
    cx.update(|cx| set_sync_mine(&store, 2, true, cx));
    assert!(notice(cx).starts_with("Cannot save what is synced: "), "{}", notice(cx));
}

#[gpui_kit::test]
fn slash_filters_and_escape_clears(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Repos);
    press(cx, handle, "j");
    press(cx, handle, "/");
    let input_focused = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| view.read(cx).input().focus_handle(cx).is_focused(window)).unwrap()
    };
    assert!(input_focused(cx));
    type_text(cx, handle, "ph");
    assert_eq!(names(cx, &view), ["o/alpha"]);
    assert_eq!(selected(cx, &view), None);
    // `j` types while the input has the focus.
    type_text(cx, handle, "j");
    assert_eq!(names(cx, &view), Vec::<String>::new());
    press(cx, handle, "escape");
    assert!(!input_focused(cx));
    assert_eq!(names(cx, &view), ["o/alpha", "o/beta", "x/gamma"]);
    press(cx, handle, "j");
    assert_eq!(selected(cx, &view), Some(2));
}

#[gpui_kit::test]
fn enter_in_the_filter_keeps_it_and_returns_the_keys(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Repos);
    press(cx, handle, "/");
    type_text(cx, handle, "gam");
    press(cx, handle, "enter");
    press(cx, handle, "j");
    assert_eq!(names(cx, &view), ["x/gamma"]);
    assert_eq!(selected(cx, &view), Some(3));
}

#[gpui_kit::test]
fn reload_on_repos_keeps_the_selection(cx: &mut TestAppContext) {
    let (_d, handle, _, view) = open(cx, ViewRef::Repos);
    press(cx, handle, "j");
    press(cx, handle, "j");
    write(cx, "INSERT INTO repos(id,node_id,owner,name,updated_at) VALUES (5,'R5','a','first',0)", Scope::REPOS);
    assert_eq!(names(cx, &view), ["a/first", "o/alpha", "o/beta", "x/gamma"]);
    assert_eq!(selected(cx, &view), Some(1));
}

#[gpui_kit::test]
fn empty_starred_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start_on(cx, dir.path(), "", ViewRef::Starred);
    let view = active::<ReposView>(cx, handle, &ws);
    assert!(names(cx, &view).is_empty());
    press(cx, handle, "j");
    press(cx, handle, "enter");
    assert_eq!(tabs(cx, &ws), ["Inbox", "*Starred"]);
}
