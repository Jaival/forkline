//! What the bench draws over the app to time the tools of `fl_ui::motion`: the
//! frames cost what the screen below costs, plus the animation.

use std::time::Duration;

use gpui_kit::{
    AnyElement, Context, Div, IntoElement, ParentElement as _, Render, Styled as _, Window, canvas, div, point, px,
};

use crate::motion::{self, Collapse, Line, ROW_TRAVEL, SWAP_TRAVEL, ease_to, play, presence, stage, stage_join};
use crate::theme::{ActivePalette as _, Palette, STEM_LINE, scaled};

/// The size of a list pane.
const PANE: f32 = 372.;
const ROW_HEIGHT: f32 = 57.;
const ROWS: usize = 12;
const BRANCHES: usize = 6;
const BRANCH_GAP: f32 = 60.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// The line of a thread grows, its branches come out, and one joins it.
    Line,
    /// A row leaves a list or comes back.
    Row,
    /// One pane leaves to the left, another enters from the right.
    Swap,
}

impl Kind {
    pub fn duration(self) -> Duration {
        match self {
            Kind::Line => motion::THREAD,
            Kind::Row => motion::ROW,
            Kind::Swap => motion::SWAP,
        }
    }
}

pub struct Scene {
    kind: Kind,
    runs: usize,
}

impl Scene {
    pub fn new(kind: Kind) -> Self {
        Self { kind, runs: 0 }
    }

    /// Start it again, or turn it around.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        self.runs += 1;
        cx.notify();
    }
}

impl Render for Scene {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let there = self.runs % 2 == 1;
        let content: AnyElement = match self.kind {
            Kind::Line => play(("line", self.runs), motion::THREAD, div().size_full(), move |d, t| d.child(line(t, p))).into_any_element(),
            Kind::Row => {
                let gone = presence("row", there, motion::ROW, window, cx).map(|t| {
                    let content = row(0, &p).relative().left(px(ROW_TRAVEL * (1. - t))).opacity(t);
                    Collapse::new("collapse", t, content)
                });
                pane(&p).children(gone).children((1..ROWS).map(|ix| row(ix, &p))).into_any_element()
            }
            Kind::Swap => {
                let t = ease_to("swap", if there { 1. } else { 0. }, motion::SWAP, window, cx);
                let side = |x: f32, shown: f32| {
                    pane(&p).absolute().top_0().left(px(x)).opacity(shown).children((0..ROWS).map(|ix| row(ix, &p)))
                };
                div()
                    .relative()
                    .w(px(PANE))
                    .h_full()
                    .overflow_hidden()
                    .child(side(-SWAP_TRAVEL * t, 1. - t))
                    .child(side(SWAP_TRAVEL * (1. - t), t))
                    .into_any_element()
            }
        };
        div().absolute().top(px(60.)).left(px(220.)).w(px(800.)).h(px(700.)).child(content)
    }
}

fn pane(p: &Palette) -> Div {
    div().w(px(PANE)).overflow_hidden().bg(p.bg)
}

fn row(ix: usize, p: &Palette) -> Div {
    div()
        .h(scaled(ROW_HEIGHT))
        .px(px(16.))
        .flex()
        .flex_col()
        .justify_center()
        .text_color(p.text)
        .child(format!("Use a steady clock for the wait {ix}"))
        .child(div().text_color(p.text_muted).child(format!("forkline-demo/project-{ix:03} #13{ix:02}")))
}

/// The timing of A1 in the prototype, and the join of A3.
fn line(t: f32, p: Palette) -> Div {
    let drawing = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let unit = px(1.);
            let origin = bounds.origin + point(px(20.), px(0.));
            let mut draw = |line: Line, part: f32, color| line.paint(part, origin, unit, px(STEM_LINE), color, window);
            let bottom = BRANCH_GAP * (BRANCHES + 2) as f32;
            draw(Line::start(29., 17.).to(14., 17.).to(14., bottom), stage(t, 0., 1.), p.stem);
            for ix in 0..BRANCHES {
                let y = BRANCH_GAP * (ix + 1) as f32;
                draw(Line::branch((14., y + 14.), (29., y)), stage(t, 0.08 * ix as f32, 0.5), p.accent);
            }
            draw(Line::join(14., 30., bottom - 62., bottom), stage_join(t, 0.4, 0.55), p.merged.fg);
        },
    );
    div().size_full().child(drawing.size_full())
}
