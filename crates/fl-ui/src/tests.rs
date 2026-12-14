//! The widgets in a plain gpui-kit window: no Forkline theme or data.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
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
