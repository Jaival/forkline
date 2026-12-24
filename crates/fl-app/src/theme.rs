//! Forkline's look: every colour and the layout sizes. Views read tokens from
//! [`Palette`] (through [`ActivePalette::palette`]) and sizes from the
//! constants here (the type scale is `fl_ui::scale`); they do no colour maths
//! of their own.
//!
//! [`apply`] picks the palette for a mode and writes it over the
//! gpui-component theme too, so kit widgets (inputs, menus, buttons, the dock)
//! match. Every theme is worked out in [`derive`](mod@derive) except High
//! contrast, which is written by hand here.

mod derive;

use std::sync::{Arc, LazyLock};

use gpui_kit::component::highlighter::{HighlightTheme, ThemeStyle};
use gpui_kit::component::{Theme, ThemeColor, ThemeMode};
use gpui_kit::{App, BoxShadow, Global, Hsla, Rgba, Window, hsla, px};

use fl_ui::color::{hsl, hsl_a};

pub use derive::{Accent, derive, swatch};
pub use fl_ui::color::contrast;
pub use fl_ui::scale::*;

// Layout.
pub const RAIL_WIDTH: f32 = 56.;
pub const RAIL_BUTTON: f32 = 36.;
/// At the default font size; the sidebar grows with the text ([`scaled`]).
pub const SIDEBAR_WIDTH: f32 = 212.;
/// The title line above a list.
pub const PANE_HEADER: f32 = 42.;
/// The search or filter field of a list.
pub const FIELD_HEIGHT: f32 = 31.;
/// A group's heading, with the gap above it.
pub const GROUP_HEADER: f32 = 36.;
pub const GROUP_GAP: f32 = 7.;
/// A list row with two lines of text.
pub const ROW_HEIGHT: f32 = 52.;
/// A list row with three.
pub const EXPLORE_ROW: f32 = 68.;
/// A row's gap to the edges of its list, and the padding inside it.
pub const ROW_INSET: f32 = 8.;
pub const ROW_PADDING: f32 = 12.;
pub const TITLE_BAR_HEIGHT: f32 = 44.;
/// Width of the line that joins the entries of a conversation or a file list.
pub const STEM_LINE: f32 = 2.;
/// The frame that shows right of and below the sheet.
pub const SHEET_MARGIN: f32 = 8.;

/// One GitHub state: icon / text colour, pill fill, pill text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StateColor {
    pub fg: Hsla,
    pub fill: Hsla,
    pub on_fill: Hsla,
}

/// Syntax colours for diffs and code blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Syntax {
    pub keyword: Hsla,
    pub string: Hsla,
    pub comment: Hsla,
    pub function: Hsla,
    pub type_: Hsla,
    pub number: Hsla,
    pub property: Hsla,
    pub punctuation: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub name: &'static str,
    pub dark: bool,

    // Surfaces.
    /// The sheet: the reading pane, comment bodies, cards.
    pub bg: Hsla,
    /// The frame: title bar, rail, sidebar, lists.
    pub surface: Hsla,
    /// What stands off the page: menus, dialogs, chips, count badges.
    pub raised: Hsla,
    /// The hovered or picked row, chip or button on `raised`.
    pub highlight: Hsla,
    /// Buttons and inputs.
    pub control: Hsla,
    /// The hovered row or button on `surface`.
    pub hover: Hsla,
    /// The selected row on `surface`, a pressed toggle.
    pub selected: Hsla,
    /// Code blocks and inline code.
    pub code: Hsla,
    pub border: Hsla,
    /// Borders of buttons and inputs.
    pub border_strong: Hsla,
    /// The line that joins the entries of a conversation, and the track of a switch that is off.
    pub stem: Hsla,
    /// The 1 px rim of what floats over the page.
    pub edge: Hsla,
    /// The colour of its shadow; see [`Palette::shadows`].
    pub shadow: Hsla,
    /// Behind a modal dialog.
    pub backdrop: Hsla,

    // Text.
    /// Unread titles, the active tab.
    pub text_strong: Hsla,
    pub text: Hsla,
    /// Comment and description bodies.
    pub text_body: Hsla,
    /// Titles of read rows.
    pub text_read: Hsla,
    pub text_muted: Hsla,
    /// Counts, key hints, quiet labels. Where the fill can be `highlight`, use
    /// `text_muted`.
    pub text_faint: Hsla,

    // Accent.
    /// Unread dots, the active tab underline, badges.
    pub accent: Hsla,
    /// The accent as text or an icon.
    pub accent_text: Hsla,
    /// Primary button fill (deep enough for `on_accent` text).
    pub accent_fill: Hsla,
    pub accent_fill_hover: Hsla,
    pub on_accent: Hsla,
    pub star: Hsla,

    // GitHub meaning; hue fixed, lightness per theme.
    pub open: StateColor,
    pub merged: StateColor,
    pub closed: StateColor,
    pub pending: StateColor,
    /// Drafts, notifications without a state.
    pub neutral: StateColor,
    /// `+N` / `-N` line counts.
    pub added: Hsla,
    pub removed: Hsla,

    // Diff.
    pub diff_add_bg: Hsla,
    pub diff_add_fg: Hsla,
    pub diff_del_bg: Hsla,
    pub diff_del_fg: Hsla,
    pub diff_hunk_bg: Hsla,
    pub diff_gutter: Hsla,
    /// Lines that hold a review thread.
    pub diff_thread: Hsla,
    pub syntax: Syntax,

    pub scrollbar_thumb: Hsla,
    /// Avatar fill and initials: (saturation, lightness) for each.
    avatar: (f32, f32, f32, f32),
    /// Repository dots: (saturation, lightness) of every [`REPO_HUES`] hue.
    repo: (f32, f32),
}

const fn state(fg: Hsla, fill: Hsla, on_fill: Hsla) -> StateColor {
    StateColor { fg, fill, on_fill }
}

/// Dark, accessible: pure black, white text, yellow accent, strong borders.
pub const HIGH_CONTRAST: Palette = Palette {
    name: "high-contrast",
    dark: true,
    bg: hsl(0., 0., 0.),
    surface: hsl(0., 0., 0.),
    raised: hsl(0., 0., 16.),
    highlight: hsl(0., 0., 25.),
    control: hsl(0., 0., 8.),
    hover: hsl(0., 0., 14.),
    selected: hsl(55., 100., 10.),
    code: hsl(0., 0., 8.),
    border: hsl(0., 0., 55.),
    border_strong: hsl(0., 0., 70.),
    stem: hsl(0., 0., 70.),
    edge: hsl(0., 0., 70.),
    shadow: hsl_a(0., 0., 0., 0.45),
    backdrop: hsl_a(0., 0., 0., 0.7),
    text_strong: hsl(0., 0., 100.),
    text: hsl(0., 0., 100.),
    text_body: hsl(0., 0., 96.),
    text_read: hsl(0., 0., 92.),
    text_muted: hsl(0., 0., 82.),
    text_faint: hsl(0., 0., 70.),
    accent: hsl(55., 100., 55.),
    accent_text: hsl(55., 100., 60.),
    accent_fill: hsl(55., 100., 55.),
    accent_fill_hover: hsl(55., 100., 65.),
    on_accent: hsl(0., 0., 0.),
    star: hsl(55., 100., 55.),
    open: state(hsl(142., 75., 62.), hsl(142., 70., 16.), hsl(142., 85., 82.)),
    merged: state(hsl(270., 100., 80.), hsl(270., 55., 22.), hsl(270., 100., 88.)),
    closed: state(hsl(0., 100., 77.), hsl(0., 70., 20.), hsl(0., 100., 86.)),
    pending: state(hsl(40., 100., 62.), hsl(40., 80., 17.), hsl(40., 100., 78.)),
    neutral: state(hsl(0., 0., 82.), hsl(0., 0., 18.), hsl(0., 0., 92.)),
    added: hsl(142., 75., 62.),
    removed: hsl(0., 100., 77.),
    diff_add_bg: hsl(142., 60., 12.),
    diff_add_fg: hsl(142., 80., 82.),
    diff_del_bg: hsl(0., 60., 14.),
    diff_del_fg: hsl(0., 100., 87.),
    diff_hunk_bg: hsl(55., 60., 10.),
    diff_gutter: hsl(0., 0., 72.),
    diff_thread: hsl_a(55., 100., 55., 0.16),
    syntax: Syntax {
        keyword: hsl(275., 100., 82.),
        string: hsl(95., 70., 70.),
        comment: hsl(0., 0., 72.),
        function: hsl(205., 100., 75.),
        type_: hsl(175., 70., 62.),
        number: hsl(25., 100., 70.),
        property: hsl(195., 90., 80.),
        punctuation: hsl(0., 0., 88.),
    },
    scrollbar_thumb: hsl_a(0., 0., 82., 0.5),
    repo: (100., 78.),
    avatar: (50., 22., 90., 88.),
};

impl Global for Palette {}

pub trait ActivePalette {
    fn palette(&self) -> &Palette;
}

impl ActivePalette for App {
    fn palette(&self) -> &Palette {
        self.global::<Palette>()
    }
}

/// The dot colour of the repository `owner/name` in the active theme.
pub fn repo_color(full_name: &str, cx: &App) -> Hsla {
    let index = cx.try_global::<RepoColors>().map_or_else(|| RepoColors::default().index(full_name), |c| c.index(full_name));
    cx.palette().repo(index)
}

/// The colours a repository can take: hue and name. A repo's index comes
/// from a hash of `owner/name` unless the user picked one (`repos.color`).
pub const REPO_HUES: [(f32, &str); 10] = [
    (0., "Red"),
    (25., "Orange"),
    (48., "Yellow"),
    (90., "Lime"),
    (140., "Green"),
    (172., "Teal"),
    (198., "Cyan"),
    (220., "Blue"),
    (265., "Purple"),
    (315., "Pink"),
];

/// A repo hue keeps at least this far (degrees) from the theme's accent, so
/// a repo dot is not read as an unread dot.
const REPO_ACCENT_GAP: f32 = 15.;

/// A repo hue this close (degrees) to the accent also takes another tone:
/// lighter (dark themes) or darker (light themes) than the accent, and less
/// saturated next to a vivid accent. A hue shift alone left Midnight's Blue
/// repos looking like unread dots.
const REPO_ACCENT_NEAR: f32 = 25.;

/// Repository colours the user picked: `owner/name` -> index into
/// [`REPO_HUES`]. Loaded at startup; changed by [`RepoColors::set`].
#[derive(Clone, Debug, Default)]
pub struct RepoColors(std::collections::HashMap<String, u8>);

impl Global for RepoColors {}

impl RepoColors {
    pub fn new(picked: Vec<(String, u8)>) -> Self {
        Self(picked.into_iter().collect())
    }

    /// The repo's hue index: the picked one, else from the name's hash.
    pub fn index(&self, full_name: &str) -> u8 {
        self.picked(full_name).unwrap_or((stable_hash(full_name) % REPO_HUES.len() as u32) as u8)
    }

    pub fn picked(&self, full_name: &str) -> Option<u8> {
        self.0.get(full_name).copied()
    }

    pub fn set(&mut self, full_name: &str, index: Option<u8>) {
        match index {
            Some(i) => self.0.insert(full_name.to_owned(), i),
            None => self.0.remove(full_name),
        };
    }
}

/// Hues an avatar can take, picked by a hash of the login.
const AVATAR_HUES: [f32; 8] = [228., 160., 20., 330., 45., 190., 270., 100.];

/// FNV-1a: stable across runs and platforms (std's hasher is not).
pub(crate) fn stable_hash(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// Every built-in theme: the dark ones, then the light ones. The first of each
/// mode is its default. Worked out once, on first use.
pub static THEMES: LazyLock<[Palette; 5]> = LazyLock::new(|| {
    [derive::MIDNIGHT.palette(), derive::GRAPHITE.palette(), HIGH_CONTRAST, derive::DAYLIGHT.palette(), derive::PAPER.palette()]
});

/// The built-in theme `name`, if it is one of the mode.
fn theme(name: &str, dark: bool) -> Option<Palette> {
    THEMES.iter().find(|p| p.dark == dark && p.name == name).copied()
}

/// One mode's choice: a built-in theme (by `name`) or the custom accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Theme(&'static str),
    Accent,
}

/// The appearance settings: the palette used in each mode (settings
/// `colors_dark` / `colors_light`: a built-in theme or the one derived from
/// `accent`), the accent, and the mode (`theme`; `None` = follow the system).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choices {
    pub dark: Palette,
    pub light: Palette,
    pub accent: Accent,
    pub mode: Option<ThemeMode>,
}

impl Default for Choices {
    fn default() -> Self {
        let first = |dark| *THEMES.iter().find(|p| p.dark == dark).expect("each mode has a theme");
        Self { dark: first(true), light: first(false), accent: Accent::default(), mode: None }
    }
}

impl Global for Choices {}

impl Choices {
    /// From the saved `colors_dark` / `colors_light` values, for example
    /// `{"kind":"theme","name":"graphite"}` or `{"kind":"accent"}` (the
    /// palette derived from `accent`, see [`Accent::from_setting`]). Missing,
    /// malformed or unknown values (also a theme that no longer exists), and a
    /// theme of the other mode, load as the default. `mode` stays `None`; see [`mode_from_setting`].
    pub fn from_settings(dark: Option<&str>, light: Option<&str>, accent: Option<&str>) -> Self {
        let accent = Accent::from_setting(accent);
        let pick = |value: Option<&str>, is_dark: bool, default: Palette| {
            let v: serde_json::Value = value.and_then(|v| serde_json::from_str(v).ok()).unwrap_or_default();
            match v["kind"].as_str() {
                Some("accent") => derive(accent, is_dark),
                Some("theme") => v["name"].as_str().and_then(|name| theme(name, is_dark)).unwrap_or(default),
                _ => default,
            }
        };
        let d = Self::default();
        Self { dark: pick(dark, true, d.dark), light: pick(light, false, d.light), accent, mode: None }
    }

    pub fn palette(&self, dark: bool) -> &Palette {
        if dark { &self.dark } else { &self.light }
    }

    /// What the mode's palette is: a built-in theme or the accent.
    pub fn pick(&self, dark: bool) -> Pick {
        let name = self.palette(dark).name;
        THEMES.iter().find(|p| p.name == name).map_or(Pick::Accent, |p| Pick::Theme(p.name))
    }

    /// Use `pick` in the dark or light mode. An unknown or other-mode theme
    /// name changes nothing.
    pub fn set(&mut self, dark: bool, pick: Pick) {
        let palette = match pick {
            Pick::Accent => derive(self.accent, dark),
            Pick::Theme(name) => match theme(name, dark) {
                Some(p) => p,
                None => return,
            },
        };
        if dark { self.dark = palette } else { self.light = palette }
    }

    /// Change the accent; each mode that uses it gets the new palette.
    pub fn set_accent(&mut self, accent: Accent) {
        self.accent = accent;
        for dark in [true, false] {
            if self.pick(dark) == Pick::Accent {
                self.set(dark, Pick::Accent);
            }
        }
    }

    /// The settings rows these choices save as: (key, JSON value); `None`
    /// deletes the row (`theme` absent = follow the system).
    pub fn settings(&self) -> [(&'static str, Option<String>); 4] {
        let color = |dark: bool| match self.pick(dark) {
            Pick::Accent => r#"{"kind":"accent"}"#.to_owned(),
            Pick::Theme(name) => serde_json::json!({ "kind": "theme", "name": name }).to_string(),
        };
        let mode = self.mode.map(|m| if m.is_dark() { "\"dark\"" } else { "\"light\"" }.to_owned());
        [
            ("colors_dark", Some(color(true))),
            ("colors_light", Some(color(false))),
            ("accent", Some(self.accent.to_setting())),
            ("theme", mode),
        ]
    }
}

impl Palette {
    /// The name shown in the picker (`name` is the saved slug).
    pub fn title(&self) -> &'static str {
        match self.name {
            "midnight" => "Midnight",
            "graphite" => "Graphite",
            "high-contrast" => "High contrast",
            "daylight" => "Daylight",
            "paper" => "Paper",
            _ => "Custom accent",
        }
    }

    /// Whether the accent is a colour. White and ink accents have a hue only
    /// on paper; no repository dot can be mistaken for them.
    fn accent_has_hue(&self) -> bool {
        self.accent.s >= 0.1
    }

    /// Colour of repo hue `index` (see [`REPO_HUES`]) in this theme, moved
    /// away from the accent's hue when it is too close.
    pub fn repo(&self, index: u8) -> Hsla {
        let mut hue = REPO_HUES[index as usize % REPO_HUES.len()].0;
        if !self.accent_has_hue() {
            return hsl(hue, self.repo.0, self.repo.1);
        }
        let accent = self.accent.h * 360.;
        let d = (hue - accent + 540.) % 360. - 180.;
        if d.abs() < REPO_ACCENT_GAP {
            hue = (accent + REPO_ACCENT_GAP.copysign(d) + 360.) % 360.;
        }
        let (mut s, mut l) = self.repo;
        if d.abs() < REPO_ACCENT_NEAR {
            // Next to a vivid accent, less colour and a smaller step in
            // lightness keep the dot recognisably its hue.
            let step = if self.accent.s >= 0.6 {
                s *= 0.6;
                12.
            } else {
                20.
            };
            let accent_l = self.accent.l * 100.;
            l = if self.dark { l.max(accent_l + step).min(92.) } else { l.min(accent_l - step).max(15.) };
        }
        hsl(hue, s, l)
    }

    /// The shadow under what floats over the page: a wide soft one and a
    /// tight one that grounds the edge.
    pub fn shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.), px(12.), self.shadow).blur_radius(px(16.)),
            BoxShadow::new(px(0.), px(2.), self.shadow.opacity(0.7)).blur_radius(px(3.)),
        ]
    }

    /// Avatar fill and initials colour for `login`.
    pub fn avatar(&self, login: &str) -> (Hsla, Hsla) {
        let hue = AVATAR_HUES[stable_hash(login) as usize % AVATAR_HUES.len()];
        let (bg_s, bg_l, fg_s, fg_l) = self.avatar;
        (hsl(hue, bg_s, bg_l), hsl(hue, fg_s, fg_l))
    }

    /// A GitHub label colour made readable here: (border, text). Keeps the
    /// label's hue; greys stay grey.
    pub fn label(&self, color: Hsla) -> (Hsla, Hsla) {
        let h = color.h * 360.;
        let grey = color.s < 0.12;
        if self.dark {
            let s = if grey { 6. } else { (color.s * 100.).clamp(40., 90.) };
            (hsl(h, s * 0.7, 38.), hsl(h, s, 78.))
        } else {
            let s = if grey { 8. } else { (color.s * 100.).clamp(40., 85.) };
            (hsl(h, s * 0.7, 72.), hsl(h, s, 25.))
        }
    }

    fn highlight_theme(&self) -> Arc<HighlightTheme> {
        let base = if self.dark { HighlightTheme::default_dark() } else { HighlightTheme::default_light() };
        let mut theme = (*base).clone();
        theme.name = self.name.to_owned();
        let s = &self.syntax;
        let style = |c: Hsla| Some(theme_style(c));
        let syn = &mut theme.style.syntax;
        syn.keyword = style(s.keyword);
        syn.preproc = style(s.keyword);
        syn.boolean = style(s.number);
        syn.number = style(s.number);
        syn.constant = style(s.number);
        syn.string = style(s.string);
        syn.string_escape = style(s.number);
        syn.string_special = style(s.string);
        syn.comment = style(s.comment);
        syn.comment_doc = style(s.comment);
        syn.function = style(s.function);
        syn.constructor = style(s.type_);
        syn.type_ = style(s.type_);
        syn.enum_ = style(s.type_);
        syn.tag = style(s.keyword);
        syn.attribute = style(s.property);
        syn.property = style(s.property);
        syn.label = style(s.property);
        syn.operator = style(s.punctuation);
        syn.punctuation = style(s.punctuation);
        syn.punctuation_bracket = style(s.punctuation);
        syn.punctuation_delimiter = style(s.punctuation);
        syn.variable = None;
        theme.style.editor_background = Some(self.bg);
        theme.style.editor_foreground = Some(self.text);
        theme.style.editor_line_number = Some(self.diff_gutter);
        Arc::new(theme)
    }

    /// Write this palette over gpui-component's theme.
    fn write_kit(&self, t: &mut Theme) {
        // The base size; `fonts::write_kit` scales it by the font size setting.
        t.font_size = TEXT_BODY;
        // The kit's diff draws code at `rem * mono_font_size / 16` (rem = the
        // body size) in rows 1.6 times that: this gives TEXT_CODE / LINE_CODE.
        t.mono_font_size = TEXT_CODE * (16. / f32::from(TEXT_BODY));
        t.radius = RADIUS;
        t.radius_lg = RADIUS_LG;
        t.shadow = false;
        t.highlight_theme = self.highlight_theme();
        self.write_base(&mut t.colors);
        self.write_buttons(&mut t.colors);
        self.write_lists(&mut t.colors);
        self.write_frame(&mut t.colors);
        self.write_controls(&mut t.colors);
    }

    /// The page: text, borders, focus, links and the shared fills.
    fn write_base(&self, c: &mut ThemeColor) {
        c.background = self.bg;
        c.foreground = self.text;
        c.border = self.border;
        c.input = self.border_strong;
        c.ring = self.accent;
        c.caret = self.accent;
        c.selection = self.accent.opacity(0.3);
        c.muted = self.raised;
        c.muted_foreground = self.text_muted;
        // The kit's "accent" is the hover fill of menu and list items.
        c.accent = self.highlight;
        c.accent_foreground = self.text;
        c.link = self.accent_text;
        c.link_hover = self.accent_text;
        c.link_active = self.accent_text;
        c.drag_border = self.accent;
        c.drop_target = self.accent.opacity(0.15);
    }

    /// Buttons of every kind.
    fn write_buttons(&self, c: &mut ThemeColor) {
        c.primary = self.accent_fill;
        c.primary_hover = self.accent_fill_hover;
        c.primary_active = self.accent_fill;
        c.primary_foreground = self.on_accent;
        c.secondary = self.control;
        c.secondary_hover = self.raised;
        c.secondary_active = self.highlight;
        c.secondary_foreground = self.text;
        c.button = self.control;
        c.button_hover = self.raised;
        c.button_active = self.highlight;
        c.button_foreground = self.text;
        c.button_primary = self.accent_fill;
        c.button_primary_hover = self.accent_fill_hover;
        c.button_primary_active = self.accent_fill;
        c.button_primary_foreground = self.on_accent;
        c.button_secondary = self.control;
        c.button_secondary_hover = self.raised;
        c.button_secondary_active = self.highlight;
        c.button_secondary_foreground = self.text;
    }

    /// Menus, lists and tables.
    fn write_lists(&self, c: &mut ThemeColor) {
        c.popover = self.raised;
        c.popover_foreground = self.text;
        c.list = self.bg;
        c.list_even = self.bg;
        c.list_head = self.bg;
        c.list_hover = self.raised;
        c.list_active = self.highlight;
        c.list_active_border = self.accent;
        c.table = self.bg;
        c.table_even = self.bg;
        c.table_head = self.bg;
        c.table_head_foreground = self.text_muted;
        c.table_hover = self.raised;
        c.table_active = self.highlight;
        c.table_active_border = self.accent;
        c.table_row_border = self.border;
    }

    /// What frames the page: sidebar, tab, title and status bars.
    fn write_frame(&self, c: &mut ThemeColor) {
        c.sidebar = self.surface;
        c.sidebar_foreground = self.text;
        c.sidebar_border = self.border;
        c.sidebar_accent = self.hover;
        c.sidebar_accent_foreground = self.text;
        c.sidebar_primary = self.accent_fill;
        c.sidebar_primary_foreground = self.on_accent;
        c.tab_bar = self.surface;
        c.tab_bar_segmented = self.raised;
        c.tab = self.surface;
        c.tab_foreground = self.text_muted;
        c.tab_active = self.bg;
        c.tab_active_foreground = self.text_strong;
        c.title_bar = self.surface;
        c.title_bar_border = self.border;
        c.status_bar = self.surface;
        c.status_bar_border = self.border;
    }

    /// Scrollbars, state colours and the small controls.
    fn write_controls(&self, c: &mut ThemeColor) {
        c.scrollbar = hsla(0., 0., 0., 0.);
        c.scrollbar_thumb = self.scrollbar_thumb;
        c.scrollbar_thumb_hover = self.text_muted.opacity(0.55);
        c.success = self.open.fg;
        c.success_foreground = self.on_accent;
        c.danger = self.closed.fg;
        c.danger_foreground = self.on_accent;
        c.warning = self.pending.fg;
        c.info = self.accent_text;
        c.magenta = self.merged.fg;
        c.switch = self.stem;
        // The kit falls back to the background: a dark knob on the accent.
        c.switch_thumb = self.on_accent;
        c.slider_bar = self.accent;
        c.slider_thumb = self.bg;
        c.progress_bar = self.accent;
        c.skeleton = self.raised;
        c.group_box = self.surface;
        c.group_box_foreground = self.text;
    }
}

fn theme_style(color: Hsla) -> ThemeStyle {
    let Rgba { r, g, b, .. } = color.to_rgb();
    let hex = format!("#{:02x}{:02x}{:02x}", (r * 255.).round() as u8, (g * 255.).round() as u8, (b * 255.).round() as u8);
    serde_json::from_value(serde_json::json!({ "color": hex })).expect("a ThemeStyle from a colour")
}

/// The saved `theme` setting: `"dark"`, `"light"`, or absent (follow the
/// system). Anything else follows the system.
pub fn mode_from_setting(value: Option<&str>) -> Option<ThemeMode> {
    match value {
        Some("\"dark\"") => Some(ThemeMode::Dark),
        Some("\"light\"") => Some(ThemeMode::Light),
        _ => None,
    }
}

/// Switch to `mode` (`None`: the system's), then write the palette chosen for
/// it ([`Choices`] global, else Midnight / Daylight) over the kit theme.
/// `mode` is what is shown; the saved mode is [`Choices::mode`].
pub fn apply(mode: Option<ThemeMode>, mut window: Option<&mut Window>, cx: &mut App) {
    match mode {
        Some(mode) => Theme::change(mode, window.as_deref_mut(), cx),
        None => Theme::sync_system_appearance(window.as_deref_mut(), cx),
    }
    let choices = cx.try_global::<Choices>().copied().unwrap_or_default();
    let palette = if Theme::global(cx).is_dark() { choices.dark } else { choices.light };
    let fonts = crate::fonts::register_chosen(cx);
    Theme::update(cx, |t| {
        palette.write_kit(t);
        crate::fonts::write_kit(&fonts, t);
    });
    cx.set_global(palette);
    if let Some(window) = window {
        sync_title_bar(window, palette.dark);
    }
}

/// Make the window's native title bar dark or light like the palette (GPUI
/// follows only the Windows app mode). No-op where the window has no Win32
/// handle (other platforms, test windows).
pub fn sync_title_bar(window: &Window, dark: bool) {
    if let Some(hwnd) = hwnd(window) {
        fl_win::set_dark_title_bar(hwnd, dark);
    }
}

/// The window's Win32 handle, for `fl_win`. `None` on other platforms and
/// for test windows.
pub fn hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
