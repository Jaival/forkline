//! Parts that more than one view draws: overlays, floating boxes, the sheet,
//! search fields and the frame's icon buttons.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, PathBuilder, Pixels, Rems, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Subscription, TestSupportExt as _,
    Window, canvas, deferred, div, point, px,
};

use crate::motion;
use crate::theme::{ActivePalette as _, FIELD_HEIGHT, Palette, RADIUS, RADIUS_LG, RADIUS_MD, RADIUS_SHEET, RADIUS_SM, SHEET_MARGIN, STEM_LINE, TITLE_BAR_HEIGHT, TextScale as _, scaled};

/// A view over the window (palette, dialog): the view while open, the focus
/// it came from, and its copy while it animates out.
pub struct Overlay<T> {
    open: Option<Open<T>>,
    exit: motion::Exiting<T>,
}

struct Open<T> {
    view: Entity<T>,
    focus: Option<FocusHandle>,
    _events: Subscription,
}

impl<T> Default for Overlay<T> {
    fn default() -> Self {
        Self { open: None, exit: Default::default() }
    }
}

impl<T: Render> Overlay<T> {
    /// The open view, if any.
    pub fn view(&self) -> Option<&Entity<T>> {
        self.open.as_ref().map(|o| &o.view)
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Show `view`. `focus`: where the focus goes back to; `events`: the
    /// subscription to the view, dropped when it closes.
    pub fn show(&mut self, view: Entity<T>, focus: Option<FocusHandle>, events: Subscription) {
        self.open = Some(Open { view, focus, _events: events });
    }

    /// Close it and hand out the focus it came from.
    pub fn close(&mut self) -> Option<FocusHandle> {
        self.open.take()?.focus
    }

    /// The view as drawn this frame, also while it animates out.
    pub fn sample(&mut self, id: &'static str, duration: Duration, window: &mut Window, cx: &mut App) -> Option<Shown> {
        let live = self.open.as_ref().map(|o| &o.view);
        let (view, t, live) = self.exit.sample(id, live, duration, window, cx)?;
        Some(Shown { view: view.into_any_element(), t, live })
    }
}

/// One frame of an [`Overlay`]: its progress, and whether it is the live view
/// (false: the closing copy, which takes no input).
pub struct Shown {
    view: AnyElement,
    t: f32,
    live: bool,
}

impl Shown {
    /// Over the main pane, near the top; a click outside the box closes it.
    pub fn popup(self, id: &'static str, close: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
        let live = self.live;
        let content = div()
            .id("popup-box")
            .relative()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.view)
            .when(!live, |d| d.child(motion::shield()));
        let layer = backdrop(id, live)
            .when(live, |d| d.on_mouse_down(MouseButton::Left, move |_, window, cx| close(window, cx)))
            .child(div().w_full().flex().justify_center().pt(px(80.)).child(motion::surface(content, self.t, 6.)));
        deferred(layer).with_priority(1).into_any_element()
    }

    /// Over the bottom left corner, `left` and `bottom` px from the window's
    /// edges; a click outside the box closes it.
    pub fn corner(self, id: &'static str, left: f32, bottom: Pixels, close: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
        let live = self.live;
        let content = div()
            .id("corner-box")
            .relative()
            .flex()
            .flex_col()
            .max_h_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.view)
            .when(!live, |d| d.child(motion::shield()));
        let layer = backdrop(id, live)
            .when(live, |d| d.on_mouse_down(MouseButton::Left, move |_, window, cx| close(window, cx)))
            .flex()
            .items_end()
            .pt(px(TITLE_BAR_HEIGHT))
            .pl(px(left))
            .pb(bottom)
            .child(motion::surface(content, self.t, -6.));
        deferred(layer).with_priority(1).into_any_element()
    }

    /// Modal, `top` px down: the backdrop takes clicks but does not close it.
    /// `dim`: the backdrop's colour, if it has one.
    pub fn dialog(self, id: &'static str, top: f32, dim: Option<Hsla>) -> AnyElement {
        // A column with a height limit: a dialog that can shrink does so, and
        // its body scrolls in a low window.
        let content = div()
            .relative()
            .flex()
            .flex_col()
            .max_h_full()
            .child(self.view)
            .when(!self.live, |d| d.child(motion::shield()));
        let layer = backdrop(id, self.live)
            .when_some(dim, |d, dim| d.bg(dim.opacity(dim.a * self.t)))
            .flex()
            .justify_center()
            .items_start()
            .pt(px(top))
            .pb(px(24.))
            .child(motion::surface(content, self.t, 12.));
        deferred(layer).with_priority(2).into_any_element()
    }
}

/// A full-window layer. While `live` (not closing) it takes the mouse.
fn backdrop(id: &'static str, live: bool) -> Stateful<Div> {
    div().id(id).absolute().top_0().left_0().size_full().when(live, |d| d.occlude())
}

pub trait Floating: Styled + Sized {
    /// The corners, edge, fill, text colour and shadow of a box over the page.
    fn floating(self, p: &Palette) -> Self {
        self.rounded(RADIUS_LG).border_1().border_color(p.edge).bg(p.raised).text_color(p.text).shadow(p.shadows())
    }
}

impl<E: Styled> Floating for E {}

/// The title at the top of a dialog.
pub fn dialog_title(text: impl Into<SharedString>, p: &Palette) -> Div {
    div().text_dialog_title().font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong).child(text.into())
}

/// The last line of the palette and the recent items: what `Enter` does, and
/// the other keys.
pub fn popup_footer(hint: &'static str, keys: &[&'static str], cx: &App) -> Div {
    h_flex()
        .px_3()
        .pt(px(2.))
        .pb(px(8.))
        .gap(px(8.))
        .items_center()
        .text_small()
        .text_color(cx.palette().text_muted)
        .child(div().flex_1().child(hint))
        .children(keys.iter().map(|&key| kbd(key, cx)))
}

/// The page on the frame: `content` on a rounded sheet. The clip is square, so
/// `content` must not fill its own corners.
pub fn sheet(content: impl IntoElement, p: &Palette) -> Div {
    div().size_full().pr(px(SHEET_MARGIN)).pb(px(SHEET_MARGIN)).child(
        div().size_full().overflow_hidden().rounded(RADIUS_SHEET).border_1().border_color(p.edge).bg(p.bg).child(content),
    )
}

/// The sizes of a [`dot`]: a repository, an unread item, a status; and a
/// colour to pick from.
pub const DOT: f32 = 7.;
pub const DOT_LARGE: f32 = 10.;

pub fn dot(size: f32, color: Hsla) -> Div {
    div().size(px(size)).flex_none().rounded_full().bg(color)
}

/// The line behind a row, from the row above to the row below; `center` is its
/// middle, from the left edge of the row.
pub fn stem(center: f32, up: bool, down: bool, p: &Palette) -> Div {
    div()
        .absolute()
        .left(px(center - STEM_LINE / 2.))
        .w(px(STEM_LINE))
        .bg(p.stem)
        // One pixel into the row above: a row can end on part of a pixel.
        .map(|d| if up { d.top(px(-1.)) } else { d.top_1_2() })
        .map(|d| if down { d.bottom_0() } else { d.bottom_1_2() })
}

/// A round gap in a [`stem`], `size` wide, for the mark in it. `fill`: what
/// lies behind the line.
pub fn stem_gap(center: f32, size: f32, fill: Hsla) -> Div {
    h_flex()
        .absolute()
        .left(px(center - size / 2.))
        .top_1_2()
        .mt(px(-size / 2.))
        .size(px(size))
        .justify_center()
        .rounded_full()
        .bg(fill)
}

/// How far a branch bends down to its line.
pub const BRANCH_ARM: f32 = 10.;

/// A branch off a vertical line: a bend from the line's centre at `stem` up to
/// `middle`, and a dot at `end`. Both are absolute in their row.
pub fn branch_end(stem: f32, end: f32, middle: Rems, color: Hsla) -> [Div; 2] {
    let bend = div()
        .absolute()
        .left(px(stem - STEM_LINE / 2.))
        .top(middle)
        .mt(px(-STEM_LINE / 2.))
        .w(px(end - stem))
        .h(scaled(BRANCH_ARM + STEM_LINE))
        .border_l_2()
        .border_t_2()
        .rounded_tl(px(BRANCH_ARM))
        .border_color(color);
    [bend, dot(DOT, color).absolute().left(px(end - DOT / 2.)).top(middle).mt(px(-DOT / 2.))]
}

/// A ring, `size` wide. `part` of it (0 to 1) is in `color`, clockwise from
/// `start` (0 to 1, from the top); the rest is `track`.
pub fn ring(size: f32, track: Hsla, color: Hsla, start: f32, part: f32) -> Div {
    let arc = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let r = px((size - STEM_LINE) / 2.);
            let at = |turn: f32| {
                let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
                bounds.center() + point(r * sin, r * -cos)
            };
            let mut path = PathBuilder::stroke(px(STEM_LINE));
            path.move_to(at(start));
            // In halves: a whole circle would end where it starts.
            path.arc_to(point(r, r), px(0.), false, true, at(start + part / 2.));
            path.arc_to(point(r, r), px(0.), false, true, at(start + part));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    );
    // Beside the arc, not around it: a border covers the children of its box.
    let track = div().absolute().inset_0().rounded_full().border_2().border_color(track);
    div().relative().size(px(size)).flex_none().child(track).when(part > 0., |d| d.child(arc.absolute().inset_0()))
}

/// A small label: a count, "drafts", "bot". The caller sets its colours.
pub fn pill(text: impl Into<SharedString>) -> Div {
    div().flex_none().px(px(5.)).rounded(RADIUS_SM).text_label().child(text.into())
}

/// The box of a segmented control: one [`segment`] per choice.
pub fn segments(p: &Palette) -> Div {
    h_flex().p(px(3.)).gap(px(2.)).rounded(RADIUS).bg(p.surface)
}

/// One button of a segmented control.
pub fn segment(
    id: &'static str,
    label: &'static str,
    on: bool,
    p: &Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let segment = div()
        .id(id)
        .test_support()
        .flex_1()
        .h(scaled(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_SM)
        .text_secondary()
        .cursor_pointer()
        .when(on, |d| d.text_color(p.text_strong).font_weight(FontWeight::SEMIBOLD))
        .when(!on, |d| d.text_color(p.text_muted))
        .on_click(on_click);
    motion::hover_bg(segment, if on { p.selected } else { p.hover.opacity(0.) }, (!on).then_some(p.hover))
        .child(label)
}

/// A key, as a small box.
pub fn kbd(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = *cx.palette();
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(RADIUS_SM)
        .border_1()
        .border_color(theme.border)
        .text_small()
        .text_color(theme.text_muted)
        .child(text.into())
        .into_any_element()
}

/// The text being written, and under it a hint and what to do with it. Add the
/// handler of `CancelReply`.
pub fn composer(state: &Entity<TextareaState>, hint: impl Into<SharedString>, buttons: impl IntoElement, p: &Palette) -> Div {
    v_flex().key_context("Reply").gap(px(6.)).child(Textarea::new(state).appearance(false).bordered(false)).child(
        h_flex()
            // In line with the text above.
            .pl(px(10.))
            .gap(px(8.))
            .items_center()
            .text_small()
            .text_color(p.text_muted)
            .child(div().flex_1().min_w_0().truncate().child(hint.into()))
            .child(buttons),
    )
}

/// The field that filters or searches a list. `fill` sets it apart from what
/// it lies on; only High contrast's `edge` draws a clear line around it. Add
/// what stands at its end as children.
pub fn search_field(input: &Entity<InputState>, fill: Hsla, p: &Palette) -> Div {
    h_flex()
        .h(scaled(FIELD_HEIGHT))
        .pl(px(10.))
        .pr(px(5.))
        .gap(px(8.))
        .items_center()
        .rounded(RADIUS_MD)
        .bg(fill)
        .border_1()
        .border_color(p.edge)
        .text_secondary()
        .child(Icon::new(IconName::Search).with_size(px(14.)).flex_none().text_color(p.text_muted))
        .child(div().flex_1().min_w_0().child(Input::new(input).appearance(false).bordered(false).px_0()))
}

/// A button on the frame: no fill until the mouse is over it.
pub fn frame_button(id: &'static str, cx: &App) -> Button {
    let p = cx.palette();
    let style = ButtonCustomVariant::new(cx).foreground(p.text_muted).hover(p.hover).active(p.hover);
    // The kit's padding grows with the text and would cut the icon.
    Button::new(id).custom(style).p_0().justify_center().rounded(RADIUS_MD)
}

/// A [`frame_button`] with one icon.
pub fn icon_button(id: &'static str, icon: IconName, tip: impl Into<SharedString>, cx: &App) -> Button {
    frame_button(id, cx).size(px(30.)).icon(Icon::new(icon).with_size(px(16.))).tooltip(tip)
}
