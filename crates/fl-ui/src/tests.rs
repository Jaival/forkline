//! The widgets in a plain gpui-kit window: no Forkline theme or data.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, Styled as _, TestAppContext,
    TestSupportExt as _, Window, WindowOptions, div, px,
};

use crate::color::hsl;
use crate::{Toast, avatar, motion};

struct Plain {
    closed: Rc<Cell<u32>>,
}

impl Render for Plain {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let closed = self.closed.clone();
        let (rest, hover) = (hsl(0., 0., 10.), hsl(0., 0., 20.));
        div()
            .size_full()
            .child(avatar("lena-dev", 26., (rest, hover)).id("avatar").test_support())
            .child(motion::hover_bg(div().id("row").test_support().h(px(30.)), rest, Some(hover)))
            .child(Toast::error("toast", "Error", vec!["It failed".into()]).on_close(move |_, _| closed.set(closed.get() + 1)))
    }
}

#[gpui_kit::test]
fn widgets_work_without_an_app_theme(cx: &mut TestAppContext) {
    let closed = Rc::new(Cell::new(0));
    let (handle, _) = cx.update(|cx| {
        gpui_kit::init(cx);
        let closed = closed.clone();
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Plain { closed })).unwrap()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("avatar").bounds().size.width, px(26.));
        assert!(window.try_find("row").is_some());
        assert!(window.try_find("toast").is_some());
        window.click("toast-close", cx);
    })
    .unwrap();
    assert_eq!(closed.get(), 1);
}

/// A row that opens and closes above another, and a box that plays once.
struct Moves {
    open: bool,
    /// Plays in the element `once`, while that is `shown`.
    once: motion::Once,
    shown: bool,
}

const ROW: f32 = 40.;

impl Render for Moves {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = motion::presence("row", self.open, motion::ROW, window, cx);
        let row = shown.map(|t| motion::Collapse::new("collapse", t, div().id("row").test_support().h(px(ROW))));
        let bar = div().id("bar").test_support().h(px(1.));
        div()
            .size_full()
            .children(row)
            .child(div().id("below").test_support().h(px(10.)))
            .children(self.shown.then(|| div().id("once").test_support().h(px(1.)).w(px(100. * self.once.at(window, cx)))))
            .child(motion::play("play", motion::THREAD, bar, |bar, t| bar.w(px(100. * motion::stage(t, 0.5, 0.5)))))
    }
}

fn moves(cx: &mut TestAppContext, reduced: bool) -> (AnyWindowHandle, Entity<Moves>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(reduced);
        let mut view = None;
        let (handle, _) = gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            let moves = cx.new(|_| Moves { open: false, once: motion::Once::new(motion::THREAD), shown: true });
            view = Some(moves.clone());
            moves
        })
        .unwrap();
        (handle, view.unwrap())
    })
}

/// The top of what is under the row, and the width of the bar.
fn frame(cx: &mut TestAppContext, handle: AnyWindowHandle) -> (Pixels, Pixels) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        (window.find("below").bounds().origin.y, window.find("bar").bounds().size.width)
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_collapse_moves_what_is_below(cx: &mut TestAppContext) {
    let (handle, view) = moves(cx, false);
    let set = |open, cx: &mut TestAppContext| {
        view.update(cx, |v, cx| {
            v.open = open;
            cx.notify();
        });
        frame(cx, handle).0
    };
    let top = set(false, cx);
    assert_eq!(set(true, cx), top, "it opens from 0");
    cx.executor().advance_clock(motion::ROW / 4);
    let opening = frame(cx, handle).0 - top;
    assert!(opening > px(0.) && opening < px(ROW), "{opening:?}");
    cx.executor().advance_clock(motion::ROW);
    assert_eq!(frame(cx, handle).0 - top, px(ROW));
    // It closes from its full height, without a frame at 0.
    assert_eq!(set(false, cx) - top, px(ROW));
    cx.executor().advance_clock(motion::ROW / 4);
    let closing = frame(cx, handle).0 - top;
    assert!(closing > px(0.) && closing < px(ROW), "{closing:?}");
    cx.executor().advance_clock(motion::ROW);
    assert_eq!(frame(cx, handle).0, top);
}

#[gpui_kit::test]
fn a_played_part_waits_for_its_time(cx: &mut TestAppContext) {
    let (handle, _) = moves(cx, false);
    assert_eq!(frame(cx, handle).1, px(0.));
    cx.executor().advance_clock(motion::THREAD / 4);
    assert_eq!(frame(cx, handle).1, px(0.));
    cx.executor().advance_clock(motion::THREAD / 2);
    let part = frame(cx, handle).1;
    assert!(part > px(0.) && part < px(100.), "{part:?}");
    cx.executor().advance_clock(motion::THREAD);
    assert_eq!(frame(cx, handle).1, px(100.));
}

#[gpui_kit::test]
fn reduced_motion_shows_the_end_at_once(cx: &mut TestAppContext) {
    let (handle, view) = moves(cx, true);
    let (top, bar) = frame(cx, handle);
    assert_eq!(bar, px(100.));
    for (open, height) in [(true, ROW), (false, 0.)] {
        view.update(cx, |v, cx| {
            v.open = open;
            cx.notify();
        });
        assert_eq!(frame(cx, handle).0 - top, px(height));
    }
}

/// An element that leaves the screen and comes back goes on where the clock is.
#[gpui_kit::test]
fn a_clock_runs_once(cx: &mut TestAppContext) {
    let (handle, view) = moves(cx, false);
    let width = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("once").map(|el| el.bounds().size.width)
        })
        .unwrap()
    };
    assert_eq!(width(cx), Some(px(0.)));
    cx.executor().advance_clock(motion::THREAD / 2);
    assert_eq!(width(cx), Some(px(50.)));
    let show = |shown, cx: &mut TestAppContext| {
        view.update(cx, |v, cx| {
            v.shown = shown;
            cx.notify();
        })
    };
    show(false, cx);
    assert_eq!(width(cx), None);
    cx.executor().advance_clock(motion::THREAD);
    show(true, cx);
    assert_eq!(width(cx), Some(px(100.)));
}
