//! The line of the logo: a stem, branches that leave it and join it again,
//! and how much of each to draw.

use gpui_kit::{Hsla, PathBuilder, Pixels, Point, Window, point};

/// Chords that stand in for a curve when its length is measured.
const CHORDS: usize = 16;

type At = (f32, f32);

/// A cubic curve: start, two control points, end. A straight run is one too,
/// with its control points at the thirds.
type Curve = [At; 4];

/// A path that can be drawn in part, from its start. The caller picks the unit
/// of its points; see [`Line::paint`].
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    start: At,
    curves: Vec<Curve>,
}

impl Line {
    pub fn start(x: f32, y: f32) -> Self {
        Self { start: (x, y), curves: Vec::new() }
    }

    /// Straight on to a point.
    pub fn to(self, x: f32, y: f32) -> Self {
        let from = self.end();
        self.curve(mix(from, (x, y), 1. / 3.), mix(from, (x, y), 2. / 3.), (x, y))
    }

    fn curve(mut self, a: At, b: At, to: At) -> Self {
        self.curves.push([self.end(), a, b, to]);
        self
    }

    /// Off an upright stem at `from`, round the bend, and level to `to`.
    pub fn branch(from: At, to: At) -> Self {
        let bend = (to.0 - from.0) * 0.73;
        Self::start(from.0, from.1)
            .curve((from.0, to.1 + (from.1 - to.1) * 0.29), (from.0 + bend * 0.36, to.1), (from.0 + bend, to.1))
            .to(to.0, to.1)
    }

    /// Off an upright stem at `x`, beside it at `out`, and back to it. Runs
    /// from height `from` to `to`, up or down.
    pub fn join(x: f32, out: f32, from: f32, to: f32) -> Self {
        let bend = (to - from) * 0.4;
        Self::start(x, from)
            .curve((x, from + bend * 0.52), (out, from + bend * 0.48), (out, from + bend))
            .to(out, to - bend)
            .curve((out, to - bend * 0.48), (x, to - bend * 0.52), (x, to))
    }

    /// Where it ends: the place of a dot.
    pub fn end(&self) -> At {
        self.curves.last().map_or(self.start, |c| c[3])
    }

    fn length(&self) -> f32 {
        self.curves.iter().map(length).sum()
    }

    /// The first `part` (0 to 1) of its length.
    pub fn part(&self, part: f32) -> Self {
        if part >= 1. {
            return self.clone();
        }
        let mut left = self.length() * part.max(0.);
        let mut out = Self::start(self.start.0, self.start.1);
        for curve in &self.curves {
            if left <= 0. {
                break;
            }
            let length = length(curve);
            out.curves.push(if left < length { cut(curve, left) } else { *curve });
            left -= length;
        }
        out
    }

    /// Draw the first `part` of it. `origin` is the place of (0, 0), and `unit`
    /// the size of 1.
    pub fn paint(&self, part: f32, origin: Point<Pixels>, unit: Pixels, width: Pixels, color: Hsla, window: &mut Window) {
        let line = self.part(part);
        if line.curves.is_empty() {
            return;
        }
        let at = |(x, y): At| origin + point(unit * x, unit * y);
        let mut path = PathBuilder::stroke(width);
        path.move_to(at(line.start));
        for [_, a, b, to] in line.curves {
            path.cubic_bezier_to(at(to), at(a), at(b));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn mix(a: At, b: At, t: f32) -> At {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// The part of `curve` before `t` (de Casteljau).
fn split([p, a, b, q]: &Curve, t: f32) -> Curve {
    let (pa, ab, bq) = (mix(*p, *a, t), mix(*a, *b, t), mix(*b, *q, t));
    let (pab, abq) = (mix(pa, ab, t), mix(ab, bq, t));
    [*p, pa, pab, mix(pab, abq, t)]
}

/// The lengths of its chords, in order.
fn chords(curve: &Curve) -> impl Iterator<Item = f32> {
    let at = |i: usize| split(curve, i as f32 / CHORDS as f32)[3];
    (0..CHORDS).map(move |i| {
        let (from, to) = (at(i), at(i + 1));
        (to.0 - from.0).hypot(to.1 - from.1)
    })
}

fn length(curve: &Curve) -> f32 {
    chords(curve).sum()
}

/// The first `left` of the length of `curve`.
fn cut(curve: &Curve, mut left: f32) -> Curve {
    for (i, chord) in chords(curve).enumerate() {
        if left < chord {
            return split(curve, (i as f32 + left / chord) / CHORDS as f32);
        }
        left -= chord;
    }
    *curve
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: At, b: At) -> bool {
        (a.0 - b.0).hypot(a.1 - b.1) < 0.01
    }

    fn shapes() -> [Line; 3] {
        [
            // The corner under a title, a branch of the thread, a merge.
            Line::start(29., 17.).to(14., 17.).to(14., 200.),
            Line::branch((14., 31.), (29., 17.)),
            Line::join(14., 30., 100., 162.),
        ]
    }

    #[test]
    fn nothing_half_and_whole() {
        for line in shapes() {
            assert!(line.part(0.).curves.is_empty());
            assert_eq!(line.part(0.).end(), line.start);
            assert_eq!(line.part(1.), line);
            let half = line.part(0.5);
            assert_eq!(half.start, line.start);
            let share = half.length() / line.length();
            assert!((share - 0.5).abs() < 0.01, "{share} of {line:?}");
        }
    }

    #[test]
    fn a_part_ends_on_the_line() {
        let corner = Line::start(20., 0.).to(0., 0.).to(0., 80.);
        assert!(near(corner.part(0.1).end(), (10., 0.)));
        assert!(near(corner.part(0.2).end(), (0., 0.)));
        assert!(near(corner.part(0.5).end(), (0., 30.)));
        // The two halves of a join mirror each other.
        assert!(near(Line::join(14., 30., 100., 162.).part(0.5).end(), (30., 131.)));
    }

    #[test]
    fn a_line_only_grows() {
        for line in shapes() {
            let lengths: Vec<f32> = (0..=50).map(|i| line.part(i as f32 / 50.).length()).collect();
            assert!(lengths.windows(2).all(|w| w[0] < w[1]), "{lengths:?}");
        }
    }

    #[test]
    fn a_join_runs_up_as_well_as_down() {
        let (down, up) = (Line::join(0., 10., 0., 50.), Line::join(0., 10., 50., 0.));
        assert!(near(down.end(), (0., 50.)) && near(up.end(), (0., 0.)));
        assert!((down.length() - up.length()).abs() < 0.01);
    }
}
