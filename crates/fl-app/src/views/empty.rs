//! What a pane without content shows: the line of the logo, and beside its dot
//! what there is to say. During the first sync it is the whole logo.

use gpui_kit::{
    App, Bounds, Div, FontWeight, Hsla, InteractiveElement as _, ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    canvas, div, fill, point, px, relative, size,
};

use crate::motion::{Line, stage, stage_join};
use crate::parts::kbd;
use crate::theme::{ActivePalette as _, Palette, TEXT_BODY, TextScale as _, scaled};

/// How far down the pane the dot and the first line of text are.
const DOWN: f32 = 0.39;
/// From there down to the second dot of `Shape::Branches`.
const NEXT: f32 = 49.;
/// From the left edge: the line, the end of a branch, the text beside it, and
/// the text beside `Shape::Joined`.
const STEM: f32 = 42.;
const DOT_CENTER: f32 = 84.;
const TEXT_LEFT: f32 = 105.;
const JOINED_TEXT_LEFT: f32 = 69.;
/// The logo of the first sync.
const LOGO: f32 = 160.;

/// How the line runs. It always comes up from the bottom.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// It turns to the text and ends there in a dot.
    Turns,
    /// The same, and a branch leaves it for a second dot.
    Branches,
    /// It goes on to the top; a branch has come back to it.
    Joined,
    /// It goes on to the top.
    Through,
}

/// An empty list or a load state. Lines after the first are details; an empty
/// first line shows nothing.
pub(crate) fn empty_state(lines: &[&str], cx: &App) -> Div {
    if lines.first().is_none_or(|line| line.is_empty()) {
        return div().flex_1().size_full();
    }
    pane(Shape::Turns, 1., cx).child(beside(TEXT_LEFT).children(lines.iter().enumerate().map(|(i, line)| {
        let text = div().child(line.to_string());
        if i == 0 { sentence(text, cx) } else { text.pt(px(4.)).text_small().text_color(cx.palette().text_muted) }
    })))
}

/// A pane that still loads. No line: it would only flash.
pub(crate) fn loading(text: &'static str, cx: &App) -> Div {
    div().relative().flex_1().size_full().child(beside(TEXT_LEFT).text_body().text_color(cx.palette().text_muted).child(text))
}

/// Nothing is left to do. `t`: the time since the last one went (0 to 1).
pub(crate) fn all_done(text: &'static str, t: f32, cx: &App) -> Div {
    let text = sentence(div(), cx).opacity(stage(t, 0.45, 0.3)).child(text);
    pane(Shape::Joined, t, cx).child(beside(JOINED_TEXT_LEFT).child(text))
}

/// The first sync has `done` of `all` repositories. `part`: how much of the logo
/// is filled.
pub(crate) fn first_sync(done: u32, all: u32, part: f32, cx: &App) -> Div {
    let p = cx.palette();
    let repositories = if all == 1 { "repository" } else { "repositories" };
    let status = format!("{done} of {all} {repositories}");
    let text = div()
        .id("first-sync")
        .test_support()
        .aria_label(status.clone())
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .child(sentence(div(), cx).child(status))
        .child(div().text_small().text_color(p.text_muted).child("You can start to read. The rest follows."));
    div().flex().flex_col().flex_1().size_full().items_center().justify_center().gap(scaled(20.)).child(logo(part, p)).child(text)
}

/// Beside a list that says itself why it is empty.
pub(crate) fn silent(cx: &App) -> Div {
    pane(Shape::Through, 1., cx)
}

/// Beside a list with nothing selected: what is in it (its first words stand
/// out), and the keys that go on from here.
pub(crate) fn unselected(summary: Option<(String, String)>, cx: &App) -> Div {
    let p = *cx.palette();
    let hint = |keys: &[&'static str], text: &'static str| {
        div()
            .flex()
            .items_center()
            .h(scaled(20.))
            .child(div().flex().flex_none().w(scaled(58.)).gap(px(4.)).children(keys.iter().map(|key| kbd(*key, cx))))
            .child(div().min_w_0().truncate().child(text))
    };
    let summary = summary.map(|(first, rest)| {
        sentence(div(), cx)
            .flex()
            .gap(px(5.))
            .child(div().flex_none().child(first))
            .child(div().min_w_0().truncate().font_weight(FontWeight::NORMAL).text_color(p.text_muted).child(rest))
    });
    let hints = div()
        .flex()
        .flex_col()
        .gap(scaled(6.))
        .text_secondary()
        .text_color(p.text_muted)
        .child(hint(&["j", "k"], "move in the list"))
        .child(hint(&["Enter"], "open an item"))
        .child(hint(&["Ctrl K"], "search or run a command"));
    pane(Shape::Branches, 1., cx)
        .child(beside(TEXT_LEFT).children(summary))
        // The middle of the first hint is at the second dot.
        .child(beside(TEXT_LEFT).mt(scaled(NEXT - 10.)).child(hints))
}

/// The strong first line.
fn sentence(line: Div, cx: &App) -> Div {
    line.text_dialog_title().font_weight(FontWeight::SEMIBOLD).text_color(cx.palette().text_strong)
}

/// Text from `left` on, its first line level with the first dot.
fn beside(left: f32) -> Div {
    // Half of a line of `text_dialog_title`.
    div().absolute().top(relative(DOWN)).left(scaled(left)).right(px(20.)).mt(scaled(-12.))
}

/// Fills the free space; the line is behind what goes in it.
fn pane(shape: Shape, t: f32, cx: &App) -> Div {
    let (stem, accent) = (cx.palette().stem, cx.palette().accent);
    let drawing = canvas(|_, _, _| (), move |bounds, _, window, _| draw(shape, t, bounds, stem, accent, window));
    div().relative().flex_1().size_full().child(drawing.absolute().size_full())
}

/// `t`: the time of the branch in [`Shape::Joined`].
fn draw(shape: Shape, t: f32, bounds: Bounds<Pixels>, stem: Hsla, accent: Hsla, window: &mut Window) {
    const WIDTH: f32 = 2.7;
    const DOT: f32 = 11.;
    let unit = window.rem_size() / TEXT_BODY;
    // From the left edge, and down from the first dot.
    let origin = point(bounds.left(), bounds.top() + bounds.size.height * DOWN);
    let (top, bottom) = (bounds.top() - origin.y, bounds.bottom() - origin.y);
    let line = |line: Line, part: f32, color: Hsla, window: &mut Window| line.paint(part, origin, px(unit), px(WIDTH * unit), color, window);
    let dot = |x: f32, y: f32, part: f32, color: Hsla, window: &mut Window| {
        let width = px(DOT * unit * part);
        let bounds = Bounds::centered_at(origin + point(px(x * unit), px(y * unit)), size(width, width));
        window.paint_quad(fill(bounds, color).corner_radii(width / 2.));
    };
    let up = Line::start(STEM, bottom / px(unit));
    match shape {
        Shape::Turns | Shape::Branches => {
            line(up.to(STEM, 0.).to(DOT_CENTER, 0.), 1., stem, window);
            dot(DOT_CENTER, 0., 1., stem, window);
        }
        Shape::Joined | Shape::Through => line(up.to(STEM, top / px(unit)), 1., stem, window),
    }
    match shape {
        Shape::Branches => {
            line(Line::branch((STEM, NEXT + 42.), (DOT_CENTER, NEXT)), 1., accent, window);
            dot(DOT_CENTER, NEXT, 1., accent, window);
        }
        Shape::Joined => {
            line(Line::join(STEM, 69., 134.5, 0.), stage_join(t, 0., 0.6), accent, window);
            dot(STEM, 0., stage(t, 0.52, 0.2), accent, window);
        }
        Shape::Turns | Shape::Through => {}
    }
}

/// The logo, as far as `part` (0 to 1) of it: the stem first, then the branch.
/// The rest of it is in the colour of the line.
fn logo(part: f32, p: &Palette) -> Div {
    /// Where its parts are in a square of this size.
    const BOX: f32 = 48.;
    const WIDTH: f32 = 5.;
    const DOT: f32 = 9.;
    /// So much of it is the stem.
    const STEM: f32 = 0.6;
    let (track, stem, branch) = (p.stem, p.text_strong, p.accent);
    let drawing = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let unit = bounds.size.width / BOX;
            let mut draw = |line: Line, (x, y): (f32, f32), part: f32, color: Hsla| {
                let mut dot = |x: f32, y: f32, width: f32| {
                    let width = unit * width;
                    let bounds = Bounds::centered_at(bounds.origin + point(unit * x, unit * y), size(width, width));
                    window.paint_quad(fill(bounds, color).corner_radii(width / 2.));
                };
                // The dot lands when the line is there; the other end is round.
                dot(x, y, DOT * stage(part, 0.7, 0.3));
                let (from_x, from_y) = line.part(0.).end();
                dot(from_x, from_y, if part > 0. { WIDTH } else { 0. });
                line.paint(part, bounds.origin, unit, unit * WIDTH, color, window);
            };
            let parts = [(part / STEM).min(1.), ((part - STEM) / (1. - STEM)).clamp(0., 1.)];
            for (parts, colors) in [([1., 1.], [track, track]), (parts, [stem, branch])] {
                draw(Line::start(14., 42.).to(14., 12.).to(34., 12.), (34., 12.), parts[0], colors[0]);
                draw(Line::branch((14., 30.), (31., 22.)), (31., 22.), parts[1], colors[1]);
            }
        },
    );
    div().flex_none().size(scaled(LOGO)).child(drawing.size_full())
}
