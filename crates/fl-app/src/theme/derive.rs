//! The computed themes: every built-in one except High contrast, and the
//! custom accent.
//!
//! They are one design. A [`Look`] is all that differs between them; the rest
//! comes from the ladder of its mode ([`DARK`], [`LIGHT`]), in OKLCH. Then a
//! contrast pass moves any token that misses its rule away from the
//! backgrounds: 7:1 for text; 4.5:1 for muted and faint text, accent text and
//! GitHub states; 3:1 for the accent and the repository dots. The reasons are
//! in `docs/design/refresh-plan.md`.

use fl_ui::color::{Lch, contrast, fit, hsl};
use gpui_kit::Hsla;

use super::{Palette, REPO_HUES, StateColor, Syntax};

/// The saved `accent` setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accent {
    /// 0-359 degrees (OKLCH hue).
    pub hue: u16,
    /// `"chroma": "muted"`: a calmer accent.
    pub muted: bool,
    /// Tint backgrounds and text with the accent's hue (off = neutral grey).
    pub tint: bool,
}

impl Default for Accent {
    /// Indigo.
    fn default() -> Self {
        Self { hue: 268, muted: false, tint: true }
    }
}

impl Accent {
    /// From the saved value, for example `{"hue":268,"chroma":"normal","tint":true}`.
    /// Missing or malformed values (also a hue outside 0-359) load as the default.
    pub fn from_setting(value: Option<&str>) -> Self {
        let parse = || -> Option<Self> {
            let v: serde_json::Value = serde_json::from_str(value?).ok()?;
            let hue = u16::try_from(v["hue"].as_u64()?).ok().filter(|h| *h < 360)?;
            let muted = match v["chroma"].as_str()? {
                "normal" => false,
                "muted" => true,
                _ => return None,
            };
            Some(Self { hue, muted, tint: v["tint"].as_bool()? })
        };
        parse().unwrap_or_default()
    }

    /// The saved value: `{"hue":268,"chroma":"normal","tint":true}`.
    pub fn to_setting(self) -> String {
        let chroma = if self.muted { "muted" } else { "normal" };
        serde_json::json!({ "hue": self.hue, "chroma": chroma, "tint": self.tint }).to_string()
    }
}

/// A preset swatch in the picker: the hue at the board's swatch lightness
/// and chroma (OKLCH 0.66, 0.16).
pub fn swatch(hue: u16) -> Hsla {
    Lch(0.66, 0.16, hue as f32).hsla()
}

/// The full palette for `accent` in dark or light mode.
pub fn derive(accent: Accent, dark: bool) -> Palette {
    let hue = f32::from(accent.hue);
    let (l, chroma) = match (dark, accent.muted) {
        (true, false) => (0.70, 0.16),
        (true, true) => (0.70, 0.09),
        (false, false) => (0.55, 0.17),
        (false, true) => (0.55, 0.10),
    };
    let tint = if accent.tint { 0.015 } else { 0. };
    Look { name: "accent", dark, tint: (tint, hue), accent: Lch(l, chroma, hue) }.palette()
}

/// All that tells one computed theme from another.
#[derive(Clone, Copy)]
pub(super) struct Look {
    name: &'static str,
    dark: bool,
    /// Chroma and hue (OKLCH) of the backgrounds and the text.
    tint: (f32, f32),
    accent: Lch,
}

/// Dark default: cool, indigo accent.
pub(super) const MIDNIGHT: Look = Look { name: "midnight", dark: true, tint: (0.009, 275.), accent: Lch(0.68, 0.165, 277.) };
/// Dark: neutral grey, white accent.
pub(super) const GRAPHITE: Look = Look { name: "graphite", dark: true, tint: (0., 0.), accent: Lch(0.93, 0., 0.) };
/// Light default: the same indigo.
pub(super) const DAYLIGHT: Look = Look { name: "daylight", dark: false, tint: (0.010, 275.), accent: Lch(0.53, 0.20, 277.) };
/// Light: warm, black ink accent.
pub(super) const PAPER: Look = Look { name: "paper", dark: false, tint: (0.006, 85.), accent: Lch(0.25, 0.004, 85.) };

/// Below this chroma (OKLCH) an accent is a grey, not a hue.
const GREY: f32 = 0.02;

/// Lightness (OKLCH) and the share of the look's tint it takes.
type Tone = (f32, f32);

/// What the computed themes of one mode share. Tokens: see [`Palette`].
struct Mode {
    surface: Tone,
    code: Tone,
    hover: Tone,
    bg: Tone,
    selected: Tone,
    raised: Tone,
    highlight: Tone,
    border: Tone,
    border_strong: Tone,
    stem: Tone,
    /// Tone and alpha.
    backdrop: (Tone, f32),
    /// Alpha of `edge` (white on dark, ink on light) and `shadow` (black, ink).
    edge: f32,
    shadow: f32,
    scrollbar_thumb: f32,

    text_strong: Tone,
    text: Tone,
    text_body: Tone,
    text_read: Tone,
    text_muted: Tone,
    text_faint: Tone,

    /// Added to the accent's lightness for accent text and for a hovered button.
    accent_text: f32,
    accent_hover: f32,

    open: State,
    merged: State,
    closed: State,
    pending: State,
    /// Alpha of the `pending` tint on lines that hold a review thread.
    thread: f32,
    /// `0xrrggbb`: background and text of an added and a removed line.
    add: (u32, u32),
    del: (u32, u32),
    keyword: u32,
    string: u32,
    function: u32,
    type_: u32,
    number: u32,
    property: u32,
    /// As in [`Palette`].
    avatar: (f32, f32, f32, f32),
    repo: (f32, f32),
}

/// A GitHub state: the icon, and the pill's fill and text.
struct State(Lch, Hsla, Hsla);

const DARK: Mode = Mode {
    surface: (0.165, 1.),
    code: (0.188, 1.),
    hover: (0.205, 1.),
    bg: (0.222, 1.),
    selected: (0.261, 1.4),
    raised: (0.262, 1.1),
    highlight: (0.299, 1.1),
    border: (0.299, 1.1),
    border_strong: (0.350, 1.1),
    stem: (0.452, 1.2),
    backdrop: ((0.08, 1.3), 0.55),
    edge: 0.05,
    shadow: 0.45,
    scrollbar_thumb: 0.35,
    text_strong: (0.960, 0.45),
    text: (0.923, 0.5),
    text_body: (0.870, 0.6),
    text_read: (0.810, 0.65),
    text_muted: (0.710, 0.9),
    text_faint: (0.648, 0.9),
    accent_text: 0.08,
    accent_hover: 0.05,
    open: State(Lch(0.789, 0.173, 152.), hsl(142., 55., 20.), hsl(142., 70., 72.)),
    merged: State(Lch(0.695, 0.179, 306.), hsl(270., 40., 24.), hsl(270., 90., 82.)),
    closed: State(Lch(0.690, 0.162, 22.), hsl(0., 45., 22.), hsl(0., 85., 80.)),
    pending: State(Lch(0.832, 0.160, 83.), hsl(42., 60., 20.), hsl(42., 95., 70.)),
    thread: 0.12,
    add: (0x10291f, 0x9fe5b9),
    del: (0x2c1a1d, 0xf3aeae),
    keyword: 0xc99bf0,
    string: 0xe3b98a,
    function: 0x7fb8f5,
    type_: 0x6fd6c4,
    number: 0xf0a37a,
    property: 0xa3cbe0,
    avatar: (45., 24., 85., 82.),
    repo: (70., 62.),
};

const LIGHT: Mode = Mode {
    surface: (0.952, 0.6),
    code: (0.965, 0.55),
    hover: (0.930, 0.75),
    bg: (0.998, 0.1),
    selected: (0.998, 0.1),
    raised: (0.965, 0.55),
    highlight: (0.930, 0.75),
    border: (0.900, 0.75),
    border_strong: (0.840, 0.75),
    stem: (0.769, 1.),
    backdrop: ((0.20, 1.3), 0.35),
    edge: 0.08,
    shadow: 0.14,
    scrollbar_thumb: 0.3,
    text_strong: (0.187, 1.),
    text: (0.246, 1.),
    text_body: (0.327, 1.),
    text_read: (0.388, 1.),
    text_muted: (0.489, 1.),
    text_faint: (0.502, 1.2),
    accent_text: -0.04,
    accent_hover: -0.05,
    open: State(Lch(0.485, 0.133, 147.), hsl(137., 60., 92.), hsl(137., 70., 24.)),
    merged: State(Lch(0.500, 0.201, 292.), hsl(262., 80., 95.), hsl(262., 55., 40.)),
    closed: State(Lch(0.537, 0.190, 22.), hsl(356., 85., 95.), hsl(356., 70., 36.)),
    pending: State(Lch(0.551, 0.116, 75.), hsl(45., 95., 90.), hsl(36., 100., 26.)),
    thread: 0.14,
    add: (0xe4f6e9, 0x17552d),
    del: (0xfdebed, 0x8c2430),
    keyword: 0x7434b2,
    string: 0x8a4b08,
    function: 0x1859a4,
    type_: 0x0a6b60,
    number: 0x9a3f12,
    property: 0x18658b,
    avatar: (60., 90., 50., 29.),
    repo: (75., 33.),
};

impl Look {
    pub(super) fn palette(self) -> Palette {
        let Look { name, dark, accent, .. } = self;
        let m = if dark { &DARK } else { &LIGHT };
        let tone = |(l, share): Tone| Lch(l, self.tint.0 * share, self.tint.1);
        let fill = |t: Tone| tone(t).hsla();
        let (surface, hover, bg) = (fill(m.surface), fill(m.hover), fill(m.bg));
        let (selected, raised, highlight) = (fill(m.selected), fill(m.raised), fill(m.highlight));

        // What text and icons stand on; `text_faint` stays off `highlight`.
        let grounds = [surface, hover, bg, selected, raised, highlight];
        let text = |t: Tone, min: f32| fit(tone(t), &grounds, min, dark);
        let text_strong = text(m.text_strong, 7.);
        let text_body = text(m.text_body, 7.);
        let text_muted = text(m.text_muted, 4.5);
        let text_faint = fit(tone(m.text_faint), &grounds[..5], 4.5, dark);

        // Text on the accent: near-black in dark mode, white in light mode.
        let grey = accent.1 < GREY;
        let on_accent = if dark { Lch(0.2, if grey { 0. } else { 0.03 }, accent.2).hsla() } else { WHITE };
        let button = |lift: f32| fit(Lch(accent.0 + lift, accent.1, accent.2), &[on_accent], 4.5, dark);
        // An ink button has no room to get darker.
        let accent_hover = if accent.0 < 0.3 { 0.08 } else { m.accent_hover };
        let accent_text = if grey { accent } else { Lch(accent.0 + m.accent_text, accent.1 * if dark { 0.8 } else { 1. }, accent.2) };

        let state = |s: &State| StateColor { fg: fit(s.0, &grounds, 4.5, dark), fill: s.1, on_fill: s.2 };
        let (open, merged, closed, pending) = (state(&m.open), state(&m.merged), state(&m.closed), state(&m.pending));
        let ink = if dark { WHITE } else { text_strong };

        let mut p = Palette {
            name,
            dark,
            bg,
            surface,
            raised,
            highlight,
            control: bg,
            hover,
            selected,
            code: fill(m.code),
            border: fill(m.border),
            border_strong: fill(m.border_strong),
            stem: fill(m.stem),
            edge: ink.opacity(m.edge),
            shadow: if dark { BLACK } else { ink }.opacity(m.shadow),
            backdrop: fill(m.backdrop.0).opacity(m.backdrop.1),
            text_strong,
            text: text(m.text, 7.),
            text_body,
            text_read: text(m.text_read, 4.5),
            text_muted,
            text_faint,
            accent: fit(accent, &grounds, 3., dark),
            accent_text: fit(accent_text, &grounds, 4.5, dark),
            accent_fill: button(0.),
            accent_fill_hover: button(accent_hover),
            on_accent,
            star: pending.fg,
            open,
            merged,
            closed,
            pending,
            neutral: StateColor { fg: text_muted, fill: raised, on_fill: text_body },
            added: open.fg,
            removed: closed.fg,
            diff_add_bg: hex(m.add.0),
            diff_add_fg: hex(m.add.1),
            diff_del_bg: hex(m.del.0),
            diff_del_fg: hex(m.del.1),
            diff_hunk_bg: raised,
            diff_gutter: text_faint,
            diff_thread: pending.fg.opacity(m.thread),
            syntax: Syntax {
                keyword: hex(m.keyword),
                string: hex(m.string),
                comment: text_muted,
                function: hex(m.function),
                type_: hex(m.type_),
                number: hex(m.number),
                property: hex(m.property),
                punctuation: text(m.text_read, 4.5),
            },
            scrollbar_thumb: text_muted.opacity(m.scrollbar_thumb),
            avatar: m.avatar,
            repo: m.repo,
        };
        p.fit_repo_dots(&grounds);
        p
    }
}

impl Palette {
    /// Move the lightness of the repository dots until every hue reaches 3:1
    /// on `grounds`.
    fn fit_repo_dots(&mut self, grounds: &[Hsla]) {
        let step = if self.dark { 1. } else { -1. };
        let passes = |p: &Palette| (0..REPO_HUES.len() as u8).all(|i| grounds.iter().all(|bg| contrast(p.repo(i), *bg) >= 3.));
        while !passes(self) && (0. ..=100.).contains(&(self.repo.1 + step)) {
            self.repo.1 += step;
        }
    }
}

const WHITE: Hsla = hsl(0., 0., 100.);
const BLACK: Hsla = hsl(0., 0., 0.);

/// `0xrrggbb` as a colour.
fn hex(rgb: u32) -> Hsla {
    gpui_kit::rgb(rgb).into()
}
