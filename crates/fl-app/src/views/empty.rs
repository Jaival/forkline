//! What a pane without content shows: the line of the logo, and beside its dot
//! what there is to say.

use gpui_kit::{
    App, Bounds, Div, FontWeight, Hsla, ParentElement as _, PathBuilder, Pixels, Point, Styled as _, Window, canvas, div, fill,
    point, px, relative, size,
};

use crate::parts::kbd;
use crate::theme::{ActivePalette as _, TEXT_BODY, TextScale as _, scaled};

/// How far down the pane the dot and the first line of text are.
const DOWN: f32 = 0.39;
/// From there down to the second dot of `Line::Branches`.
const NEXT: f32 = 49.;
/// From the left edge: the line, the end of a branch, the text beside it, and
/// the text beside `Line::Joined`.
const STEM: f32 = 42.;
const DOT_CENTER: f32 = 84.;
const TEXT_LEFT: f32 = 105.;
const JOINED_TEXT_LEFT: f32 = 69.;

/// How the line runs. It always comes up from the bottom.
#[derive(Clone, Copy, PartialEq)]
enum Line {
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
    pane(Line::Turns, cx).child(beside(TEXT_LEFT).children(lines.iter().enumerate().map(|(i, line)| {
        let text = div().child(line.to_string());
        if i == 0 { sentence(text, cx) } else { text.pt(px(4.)).text_small().text_color(cx.palette().text_muted) }
    })))
}

/// A pane that still loads. No line: it would only flash.
pub(crate) fn loading(text: &'static str, cx: &App) -> Div {
    div().relative().flex_1().size_full().child(beside(TEXT_LEFT).text_body().text_color(cx.palette().text_muted).child(text))
}

/// Nothing is left to do.
pub(crate) fn all_done(text: &'static str, cx: &App) -> Div {
    pane(Line::Joined, cx).child(beside(JOINED_TEXT_LEFT).child(sentence(div(), cx).child(text)))
}

/// Beside a list that says itself why it is empty.
pub(crate) fn silent(cx: &App) -> Div {
    pane(Line::Through, cx)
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
    pane(Line::Branches, cx)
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
fn pane(line: Line, cx: &App) -> Div {
    let (stem, accent) = (cx.palette().stem, cx.palette().accent);
    let drawing = canvas(|_, _, _| (), move |bounds, _, window, _| draw(line, bounds, stem, accent, window));
    div().relative().flex_1().size_full().child(drawing.absolute().size_full())
}

fn draw(line: Line, bounds: Bounds<Pixels>, stem: Hsla, accent: Hsla, window: &mut Window) {
    const WIDTH: f32 = 2.7;
    const DOT: f32 = 11.;
    let unit = window.rem_size() / TEXT_BODY;
    // From the left edge, and down from the first dot.
    let level = bounds.top() + bounds.size.height * DOWN;
    let at = |x: f32, y: f32| point(bounds.left() + px(x * unit), level + px(y * unit));
    let end = |y: Pixels| point(bounds.left() + px(STEM * unit), y);
    let stroke = |run: &dyn Fn(&mut PathBuilder), color: Hsla, window: &mut Window| {
        let mut path = PathBuilder::stroke(px(WIDTH * unit));
        run(&mut path);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    let dot = |center: Point<Pixels>, color: Hsla, window: &mut Window| {
        let width = px(DOT * unit);
        window.paint_quad(fill(Bounds::centered_at(center, size(width, width)), color).corner_radii(width / 2.));
    };
    let turns = matches!(line, Line::Turns | Line::Branches);
    stroke(
        &|path| {
            path.move_to(end(bounds.bottom()));
            if turns {
                path.line_to(at(STEM, 0.));
                path.line_to(at(DOT_CENTER, 0.));
            } else {
                path.line_to(end(bounds.top()));
            }
        },
        stem,
        window,
    );
    if turns {
        dot(at(DOT_CENTER, 0.), stem, window);
    }
    match line {
        Line::Branches => {
            stroke(
                &|path| {
                    path.move_to(at(STEM, NEXT + 42.));
                    path.cubic_bezier_to(at(73., NEXT), at(STEM, NEXT + 15.), at(53., NEXT));
                    path.line_to(at(DOT_CENTER, NEXT));
                },
                accent,
                window,
            );
            dot(at(DOT_CENTER, NEXT), accent, window);
        }
        Line::Joined => {
            stroke(
                &|path| {
                    path.move_to(at(STEM, 134.5));
                    path.cubic_bezier_to(at(69., 82.), at(STEM, 107.), at(69., 109.));
                    path.line_to(at(69., 53.));
                    path.cubic_bezier_to(at(STEM, 0.), at(69., 25.), at(STEM, 27.));
                },
                accent,
                window,
            );
            dot(at(STEM, 0.), accent, window);
        }
        Line::Turns | Line::Through => {}
    }
}
