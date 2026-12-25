//! Shared setup for UI tests: a workspace window over a temp database.

use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, TestAppContext, WindowBounds, WindowOptions, px, size};

use gpui_kit::test::TestWindowExt as _;

use fl_types::Scope;

use crate::accounts::Accounts;
use crate::workspace::Workspace;
use crate::{signin, views, workspace};

pub fn open(cx: &mut TestAppContext, dir: &std::path::Path) -> (AnyWindowHandle, Entity<Workspace>) {
    open_seeded(cx, dir, "")
}

/// A GitHub API base nothing listens on: tests never reach GitHub.
pub const NO_GITHUB: &str = "http://127.0.0.1:9";

/// Run `sql` on the database before the window opens. Signed in (a test token).
pub fn open_seeded(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    sql: &str,
) -> (AnyWindowHandle, Entity<Workspace>) {
    open_with(cx, dir, sql, NO_GITHUB, Some("test-token"))
}

/// Like [`open_seeded`] with the engine on `api` (a mock GitHub) and
/// `token` in memory; `None` starts signed out.
pub fn open_with(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    sql: &str,
    api: &str,
    token: Option<&str>,
) -> (AnyWindowHandle, Entity<Workspace>) {
    open_app(cx, dir, sql, api, token, true)
}

/// Like [`open_seeded`], but online: sync runs, and views ask `api` (a mock
/// GitHub) for what they show.
pub fn open_online(cx: &mut TestAppContext, dir: &std::path::Path, sql: &str, api: &str) -> (AnyWindowHandle, Entity<Workspace>) {
    open_app(cx, dir, sql, api, Some("test-token"), false)
}

fn open_app(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    sql: &str,
    api: &str,
    token: Option<&str>,
    offline: bool,
) -> (AnyWindowHandle, Entity<Workspace>) {
    let dir = dir.to_owned();
    // `SyncWatch` awaits engine calls on the real tokio runtime; their
    // wake-ups come from other threads, which the test scheduler rejects.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        // End states at once; tests in `motion.rs` turn motion back on.
        cx.set_reduce_motion(true);
        crate::theme::apply(Some(gpui_kit::component::ThemeMode::Dark), None, cx);
        workspace::init(cx);
        crate::recents::init(cx);
        crate::tray::init(cx);
        views::init(cx);
        signin::init(cx);
        crate::appearance::init(cx);
        crate::merge_batch::init(cx);
        Accounts::init(&dir, fl_sync::Config::test(api), offline, false, cx).unwrap();
        let store = Accounts::active(cx);
        store.read(cx).sync().set_test_token(token);
        store.read(cx).db().write(|c| c.execute_batch(&format!("INSERT INTO settings(key, value_json) VALUES ('open_home', 'false'); {sql}"))).unwrap();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(Default::default(), size(px(1200.), px(800.))))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(true, window, cx))).unwrap()
    })
}

/// Run the app until `done` holds; engine calls finish on other threads.
pub fn wait_for(cx: &mut TestAppContext, what: &str, done: impl Fn(&mut TestAppContext) -> bool) {
    let start = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "timed out waiting for: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        // The app's timers run on the test clock (the store joins changes).
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
    }
}

/// Open the workspace over `sql` on its default tab and draw a frame.
pub fn start(cx: &mut TestAppContext, dir: &std::path::Path, sql: &str) -> (AnyWindowHandle, Entity<Workspace>) {
    let (handle, ws) = open_seeded(cx, dir, sql);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    (handle, ws)
}

/// Open the workspace over `sql`, open `view` and draw a frame.
pub fn start_on(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    sql: &str,
    view: crate::view_ref::ViewRef,
) -> (AnyWindowHandle, Entity<Workspace>) {
    let (handle, ws) = open_seeded(cx, dir, sql);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(view, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    (handle, ws)
}

/// What a screen reader says about an element, if it is there.
pub fn label(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) -> Option<String> {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).map(|e| e.label().unwrap_or_default().to_owned())
    })
    .unwrap()
}

/// The focused tab's content view as `T`.
pub fn active<T: 'static>(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> Entity<T> {
    cx.update_window(handle, |_, window, cx| ws.read(cx).active_view(window, cx).unwrap().downcast::<T>().ok().unwrap())
        .unwrap()
}

/// Press `key`, draw a frame, and let background reads finish.
pub fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press(key, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
}

/// Press `key` and draw a frame; background reads stay pending.
pub fn press_now(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.press(key, cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// Make the reads of `table` fail, without telling the views.
pub fn drop_table(cx: &mut TestAppContext, table: &str) {
    let db = cx.read(|cx| crate::accounts::Accounts::active(cx).read(cx).db().clone());
    db.write(|c| c.execute_batch(&format!("PRAGMA foreign_keys = OFF; DROP TABLE {table};"))).unwrap();
}

/// Click `id`, draw a frame, and let background reads finish.
pub fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update_window(handle, |_, window, cx| {
        window.click(id, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
}

/// Draw a frame, click `id` and draw again; background reads stay pending.
pub fn click_now(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// Type `text` into the focused input.
pub fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    cx.update_window(handle, |_, window, cx| {
        window.input(text, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
}

/// Cancel the most urgent change that waits, in the opened tray.
pub fn cancel_change(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let waiting = |cx: &mut TestAppContext| query_i64(cx, "SELECT count(*) FROM action_queue WHERE state = 'pending'");
    let before = waiting(cx);
    press(cx, handle, "ctrl-j");
    wait_for(cx, "Cancel in the tray", |cx| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(("task-cancel", 0usize)).is_some()
        })
        .unwrap()
    });
    click(cx, handle, ("task-cancel", 0usize));
    wait_for(cx, "the change is gone", |cx| waiting(cx) == before - 1);
    press(cx, handle, "ctrl-j");
}

/// Tab titles of the first tab group; the active one starts with `*`.
pub fn tabs(cx: &mut TestAppContext, ws: &Entity<Workspace>) -> Vec<String> {
    cx.read(|cx| ws.read(cx).tab_groups(cx).into_iter().next().unwrap())
}

/// Run `sql` on the test database and tell the views `scopes` changed.
pub fn write(cx: &mut TestAppContext, sql: &str, scopes: Scope) {
    cx.update(|cx| {
        Accounts::active(cx).read(cx).db().write(|c| c.execute_batch(sql)).unwrap();
        crate::store::Store::emit_changed(&Accounts::active(cx), scopes, cx);
    });
    cx.run_until_parked();
}

/// One integer from the test database.
pub fn query_i64(cx: &mut TestAppContext, sql: &str) -> i64 {
    cx.read(|cx| Accounts::active(cx).read(cx).db().read(|c| c.query_row(sql, [], |r| r.get(0))).unwrap())
}

/// Run `f` in a test app whose text system is the real one, so layout uses
/// the fonts' real metrics.
pub fn with_real_text(name: &'static str, f: impl FnOnce(&mut TestAppContext) + 'static) {
    let f = std::panic::AssertUnwindSafe(f);
    gpui_kit::run_test_once(
        0,
        Box::new(move |dispatcher| {
            // Move the whole wrapper in, not just its field.
            let f = f;
            let ts = gpui_kit::platform::current_platform(false).text_system();
            let mut cx = TestAppContext::build_with_text_system(dispatcher, Some(name), ts);
            (f.0)(&mut cx);
            cx.run_until_parked();
            cx.update(|cx| {
                cx.background_executor().forbid_parking();
                cx.quit();
            });
            cx.run_until_parked();
        }),
    );
}

/// The workspace the window shows now (a switch replaces it).
pub fn shown_workspace(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Entity<Workspace> {
    cx.update_window(handle, |_, window, cx| {
        gpui_kit::component::Root::read(window, cx).view().clone().downcast::<Workspace>().unwrap()
    })
    .unwrap()
}
