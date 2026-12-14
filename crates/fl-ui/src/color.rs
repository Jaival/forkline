//! Colour maths: HSL in CSS units, OKLCH, and WCAG contrast.

use gpui_kit::{Hsla, Rgba, hsla};

/// A colour from hue (degrees), saturation and lightness (percent).
pub const fn hsl(h: f32, s: f32, l: f32) -> Hsla {
    hsla(h / 360., s / 100., l / 100., 1.)
}

/// [`hsl`] with an alpha (0-1).
pub const fn hsl_a(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    hsla(h / 360., s / 100., l / 100., a)
}

/// Relative luminance (WCAG 2).
pub fn luminance(c: Hsla) -> f32 {
    let Rgba { r, g, b, .. } = c.to_rgb();
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG contrast ratio of two opaque colours.
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// A colour in OKLCH: lightness 0-1, chroma, hue in degrees.
#[derive(Clone, Copy, Debug)]
pub struct Lch(pub f32, pub f32, pub f32);

impl Lch {
    /// The sRGB colour; chroma is reduced until it fits in sRGB.
    pub fn hsla(self) -> Hsla {
        let Lch(l, c, h) = self;
        let rgb = |c: f32| oklab_to_srgb(l, c * h.to_radians().cos(), c * h.to_radians().sin());
        let in_gamut = |v: [f32; 3]| v.iter().all(|x| (-0.0005..=1.0005).contains(x));
        let mut v = rgb(c);
        if !in_gamut(v) {
            let (mut lo, mut hi) = (0., c);
            for _ in 0..24 {
                let mid = (lo + hi) / 2.;
                if in_gamut(rgb(mid)) { lo = mid } else { hi = mid }
            }
            v = rgb(lo);
        }
        let [r, g, b] = v.map(|x| x.clamp(0., 1.));
        Rgba { r, g, b, a: 1. }.into()
    }
}

/// OKLab -> gamma-encoded sRGB (Björn Ottosson's matrices); not clamped.
fn oklab_to_srgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_35 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_.powi(3), m_.powi(3), s_.powi(3));
    let lin = [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3,
        -0.004_196_086 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ];
    lin.map(|v| if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.max(0.).powf(1. / 2.4) - 0.055 })
}

/// Move `c`'s OKLCH lightness away from the backgrounds (up in dark mode,
/// down in light mode) until it reaches `min`:1 on every one of them.
pub fn fit(c: Lch, against: &[Hsla], min: f32, dark: bool) -> Hsla {
    let step = if dark { 0.005 } else { -0.005 };
    let mut c = c;
    loop {
        let out = c.hsla();
        if against.iter().all(|bg| contrast(out, *bg) >= min) || !(0. ..=1.).contains(&(c.0 + step)) {
            return out;
        }
        c.0 += step;
    }
}

/// The same for a fixed colour, in HSL lightness so its hue and saturation stay.
pub fn fit_hsla(c: Hsla, against: &[Hsla], min: f32, dark: bool) -> Hsla {
    let step = if dark { 0.005 } else { -0.005 };
    let mut c = c;
    while !against.iter().all(|bg| contrast(c, *bg) >= min) && (0. ..=1.).contains(&(c.l + step)) {
        c.l += step;
    }
    c
}
