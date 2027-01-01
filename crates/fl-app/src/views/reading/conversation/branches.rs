//! The timeline's line and what branches off it: the checks, the commits and
//! the events of the thread. Checks and commits open on a click. [`Grow`] says
//! how much of it is drawn.

use fl_types::{PrCheck, PrCommit};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Bounds, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ListState, ParentElement, Pixels, Rems, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, canvas, div, fill, px, size,
};

use crate::motion::{Line, TEXT_TRAVEL, hover_bg, stage, stage_join};
use crate::parts::{BRANCH_ARM, DOT, DOT_LARGE, dot};
use crate::theme::{ActivePalette as _, Palette, RADIUS_MD, STEM_LINE, TextScale as _, scaled};
use crate::tray::turning;

/// The line's centre from the left edge of the column.
const STEM: f32 = 13.;
/// The centre of the dot at the end of a branch.
const DOT_CENTER: f32 = 29.;
/// Where the text starts, past the line and its marks.
pub(super) const TEXT_LEFT: f32 = 40.;
/// An author's picture: the line runs behind its centre.
pub(super) const AVATAR: f32 = 2. * STEM;
/// The height of a branch at the default font size.
const EVENT_ROW: f32 = 31.;
/// Where the line starts when a branch is the first entry.
pub(super) const BRANCH_TOP: f32 = EVENT_ROW / 2. + BRANCH_ARM;
/// In the place of the dot of the checks while newer ones are asked for.
const RING: f32 = 13.;
/// The dot of an approval: a check mark is in it.
const CHECK_DOT: f32 = 17.;
/// Nearer to the line than a small dot, so that it does not touch the text.
const CHECK_CENTER: f32 = 26.;
/// Above the row of a merge: its branch comes back to the line beside it.
const MERGE_GAP: f32 = 44.;
/// How far that branch is from the line.
const MERGE_OUT: f32 = 30.;
/// A branch grows while the end of the line passes this part of the list (A1).
const REACH: f32 = 0.25;
/// The failed checks that a closed row names.
const NAMED: usize = 2;

/// A part of an animation: when it starts and how long it takes, both as a
/// part of the whole.
type Stage = (f32, f32);

/// How much of the line of an entry is drawn.
#[derive(Clone)]
pub(super) enum Grow {
    Whole,
    /// The line grows down the list, at this time. Dots and text are there.
    Down(ListState, f32),
    /// The entry just came, at this time.
    New(f32),
}

impl Grow {
    /// Where the line ends on the screen in [`Self::Down`], and how long a
    /// branch takes. The end runs past the list, so the last branch gets whole.
    fn front(list: &ListState, t: f32) -> (Pixels, Pixels) {
        let view = list.viewport_bounds();
        let reach = view.size.height * REACH;
        (view.top() + (view.size.height + reach) * stage(t, 0., 1.), reach.max(px(1.)))
    }

    /// How much there is of a branch that leaves the line at `from`.
    fn branch(&self, from: Pixels, (at, d): Stage) -> f32 {
        match self {
            Self::Whole => 1.,
            Self::Down(list, t) => {
                let (front, reach) = Self::front(list, *t);
                ((front - from) / reach).clamp(0., 1.)
            }
            Self::New(t) => stage(*t, at, d),
        }
    }

    /// The same for a dot or text, which [`Self::Down`] does not hide.
    fn mark(&self, (at, d): Stage) -> f32 {
        if let Self::New(t) = self { stage(*t, at, d) } else { 1. }
    }

    /// `el` fades in from the left.
    pub(super) fn text(&self, el: Div, stage: Stage) -> Div {
        let t = self.mark(stage);
        if t < 1. { div().relative().left(px(-TEXT_TRAVEL * (1. - t))).opacity(t).child(el) } else { el }
    }
}

/// The text of something new.
pub(super) const TEXT_IN: Stage = (0.55, 0.45);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum CheckClass {
    Failed,
    Pending,
    Passed,
    Neutral,
}

fn classify(check: &PrCheck) -> CheckClass {
    match check.conclusion.as_deref() {
        Some("SUCCESS") => CheckClass::Passed,
        Some("FAILURE" | "TIMED_OUT" | "CANCELLED") => CheckClass::Failed,
        None => CheckClass::Pending,
        Some(_) => CheckClass::Neutral,
    }
}

/// Failures first, then pending, then the rest; by name inside each class.
fn sorted(checks: &[PrCheck]) -> Vec<&PrCheck> {
    let mut out: Vec<&PrCheck> = checks.iter().collect();
    out.sort_by(|a, b| {
        let class = |c: &PrCheck| match classify(c) {
            CheckClass::Neutral => CheckClass::Passed,
            class => class,
        };
        class(a).cmp(&class(b)).then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// The check's page. The URL comes from whoever made the check, so only
/// `https` opens.
fn link(check: &PrCheck) -> Option<String> {
    check.url.clone().filter(|url| url.starts_with("https://"))
}

type Toggle = Box<dyn Fn(&mut App)>;

/// The checks of a pull request: the result, the failed ones by name, and
/// all of them when `open`. `asking`: the dot is a ring that turns.
pub(super) fn checks(all: &[PrCheck], open: bool, new: bool, asking: bool, toggle: Toggle, grow: &Grow, cx: &App) -> Div {
    let p = cx.palette();
    let count = |class| all.iter().filter(|c| classify(c) == class).count();
    let (total, failed, pending) = (all.len(), count(CheckClass::Failed), count(CheckClass::Pending));
    let s = if total == 1 { "" } else { "s" };
    let (color, text) = if failed > 0 {
        (p.closed.fg, format!("{failed} of {total} check{s} failed"))
    } else if pending > 0 {
        (p.pending.fg, format!("{} of {total} check{s} passed", total - pending))
    } else {
        (p.open.fg, format!("All {total} check{s} passed"))
    };
    let sorted = sorted(all);
    let row = toggle_row("pr-checks-strip", toggle, p)
        .child(strong(text, if failed > 0 { p.closed.fg } else { p.text }))
        .children(sorted.iter().take(failed.min(NAMED)).enumerate().map(|(ix, c)| failed_check(ix, c, p)))
        .when(failed > NAMED, |d| d.child(div().flex_none().child(format!("+{}", failed - NAMED))))
        .when(pending > 0, |d| d.child(div().flex_none().child(format!("{pending} running"))))
        .child(row_end(open, new.then_some("new-Checks"), p));
    let ring = asking.then(|| {
        div()
            .absolute()
            .left(px(DOT_CENTER - RING / 2.))
            .top(scaled(EVENT_ROW / 2.))
            .mt(px(-RING / 2.))
            .rounded_full()
            .bg(p.bg)
            .id("pr-checks-fetched")
            .test_support()
            .aria_label("Asking GitHub for newer checks")
            .child(turning("checks-ring".into(), RING, p))
    });
    branch(row.into_any_element(), color, grow, p).children(ring).when(open, |d| {
        d.child(
            v_flex()
                .id("pr-checks-list")
                .test_support()
                .children(sorted.into_iter().enumerate().map(|(ix, c)| check_row(ix, c, p))),
        )
    })
}

/// A failed check by name; it opens its page.
fn failed_check(ix: usize, check: &PrCheck, p: &Palette) -> impl IntoElement {
    let strong = p.text_strong;
    let name = h_flex()
        .id(("failed-check", ix))
        .test_support()
        .min_w_0()
        .gap(px(5.))
        .items_center()
        .text_color(p.text_body)
        .child(div().min_w_0().truncate().child(check.name.clone()));
    name.when_some(link(check), |d, url| {
        d.child(external(p)).hover(move |s| s.text_color(strong)).on_click(move |_, _, cx| {
            // Not a click on the row.
            cx.stop_propagation();
            cx.open_url(&url);
        })
    })
}

fn check_row(ix: usize, check: &PrCheck, p: &Palette) -> AnyElement {
    let (icon, color) = match classify(check) {
        CheckClass::Passed => (IconName::Check, p.open.fg),
        CheckClass::Failed => (IconName::X, p.closed.fg),
        CheckClass::Pending => (IconName::Clock, p.pending.fg),
        CheckClass::Neutral => (IconName::Minus, p.neutral.fg),
    };
    let result = check.conclusion.as_deref().unwrap_or(&check.status).to_lowercase().replace('_', " ");
    let row = list_row()
        .child(Icon::new(icon).with_size(px(13.)).flex_none().text_color(color))
        .child(div().flex_1().min_w_0().truncate().text_color(p.text_body).child(check.name.clone()))
        .child(div().flex_none().text_small().child(result));
    let Some(url) = link(check) else { return row.into_any_element() };
    let row = row
        .id(("check", ix))
        .test_support()
        .cursor_pointer()
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(external(p));
    hover_bg(row, p.bg, Some(p.hover)).into_any_element()
}

/// The commits of a pull request: how many and the last one, and all of them
/// when `open`.
pub(super) fn commits(all: &[PrCommit], open: bool, new: bool, toggle: Toggle, grow: &Grow, cx: &App) -> Div {
    let p = cx.palette();
    let count = if all.len() == 1 { "1 commit".to_owned() } else { format!("{} commits", all.len()) };
    let row = toggle_row("pr-commits-strip", toggle, p)
        .child(strong(count, p.text))
        .children(all.last().map(|c| div().min_w_0().truncate().child(c.headline.clone())))
        .child(row_end(open, new.then_some("new-Commits"), p));
    let mono = &cx.theme().mono_font_family;
    let now = fl_sync::now();
    let small = |text: String| div().flex_none().text_small().child(text);
    branch(row.into_any_element(), p.stem, grow, p).when(open, |d| {
        d.child(v_flex().id("pr-commits-list").test_support().children(all.iter().map(|c| {
            list_row()
                .child(small(c.oid.chars().take(7).collect()).font_family(mono.clone()).text_color(p.accent_text))
                .child(div().flex_1().min_w_0().truncate().text_color(p.text_body).child(c.headline.clone()))
                .children(c.author.clone().map(small))
                .children(c.authored_at.map(|at| small(crate::text::ago(now - at))))
        })))
    })
}

/// Something that happened: who did what. `color`: the state it brought.
pub(super) fn event(who: &str, what: Div, when: Option<String>, color: Hsla, grow: &Grow, p: &Palette) -> Div {
    let row = grow.text(event_text(who, what, when, p), TEXT_IN);
    branch(row.into_any_element(), color, grow, p)
}

/// An approval without text: a check mark is in its dot.
pub(super) fn approval(who: &str, what: Div, when: Option<String>, grow: &Grow, p: &Palette) -> Div {
    let middle = scaled(EVENT_ROW / 2.);
    let (sheet, part) = (p.bg, grow.mark((0.3, 0.7)));
    let check = drawing(move |bounds, window| {
        let line = Line::start(-4., 0.3).to(-1.2, 3.1).to(4.2, -2.9);
        line.paint(part, bounds.center(), px(1.), px(STEM_LINE), sheet, window);
    });
    row_beside(grow.text(event_text(who, what, when, p), (0., 1.)).into_any_element(), p)
        .child(bend(middle, p.open.fg, grow, (0.1, 0.4)))
        .child(landing(CHECK_DOT, CHECK_CENTER, middle, p.open.fg, grow.mark((0., 0.4))))
        .child(at(check, CHECK_DOT, CHECK_CENTER, middle))
}

/// A merge: a branch comes back to the line, which goes on in the colour of
/// the merge. `who`: empty when it is not known yet.
pub(super) fn merged(who: &str, base: &str, when: Option<String>, grow: &Grow, p: &Palette) -> Div {
    let (middle, color) = (scaled(MERGE_GAP + EVENT_ROW / 2.), p.merged.fg);
    let what = div().child(format!("{} into {base}", if who.is_empty() { "Merged" } else { "merged this" }));
    let on_line = grow.clone();
    let join = drawing(move |bounds, window| {
        let part = match on_line {
            Grow::New(t) => stage_join(t, 0., 0.55),
            _ => on_line.branch(bounds.top(), (0., 1.)),
        };
        let line = Line::join(STEM, MERGE_OUT, 0., f32::from(bounds.size.height));
        line.paint(part, bounds.origin, px(1.), px(STEM_LINE), color, window);
    });
    row_beside(grow.text(event_text(who, what, when, p), (0.45, 0.4)).into_any_element(), p)
        .pt(scaled(MERGE_GAP))
        .child(join.absolute().top_0().left_0().w(px(MERGE_OUT)).h(middle))
        .child(run(color, grow, (0.55, 0.45)).top(middle))
        .child(landing(DOT_LARGE, STEM, middle, color, grow.mark((0.48, 0.2))))
}

fn event_text(who: &str, what: Div, when: Option<String>, p: &Palette) -> Div {
    event_row()
        .when(!who.is_empty(), |d| d.child(strong(who.to_owned(), p.text)))
        .child(what.min_w_0().truncate())
        .children(when.map(|when| div().flex_none().child(when)))
}

/// The line behind an entry. `top`: where it starts, at the default font
/// size; `None` when it comes from the entry above.
pub(super) fn stem(top: Option<f32>, color: Hsla, grow: &Grow) -> Div {
    let line = run(color, grow, (0., 0.4));
    match top {
        Some(top) => line.top(scaled(top)),
        // One pixel into the entry above: heights end on part of a pixel,
        // which would leave a seam.
        None => line.top(px(-1.)),
    }
}

/// The line down to the end of the entry; the caller says from where.
fn run(color: Hsla, grow: &Grow, stage: Stage) -> Div {
    let grow = grow.clone();
    let line = drawing(move |bounds, window| {
        let height = match &grow {
            Grow::Down(list, t) => (Grow::front(list, *t).0 - bounds.top()).clamp(px(0.), bounds.size.height),
            _ => bounds.size.height * grow.mark(stage),
        };
        window.paint_quad(fill(Bounds::new(bounds.origin, size(bounds.size.width, height)), color));
    });
    line.absolute().left(px(STEM - STEM_LINE / 2.)).w(px(STEM_LINE)).bottom_0()
}

/// `row` at the end of a branch: a bend off the line and a dot.
fn branch(row: AnyElement, color: Hsla, grow: &Grow, p: &Palette) -> Div {
    let middle = scaled(EVENT_ROW / 2.);
    row_beside(row, p)
        .child(bend(middle, color, grow, (0.1, 0.5)))
        .child(landing(DOT, DOT_CENTER, middle, color, grow.mark((0.5, 0.3))))
}

fn row_beside(row: AnyElement, p: &Palette) -> Div {
    div().relative().pl(px(TEXT_LEFT)).text_secondary().text_color(p.text_muted).child(row)
}

/// Off the line and level to the dot at `middle`.
fn bend(middle: Rems, color: Hsla, grow: &Grow, stage: Stage) -> Div {
    let grow = grow.clone();
    let line = drawing(move |bounds, window| {
        let line = Line::branch((STEM, f32::from(bounds.size.height)), (DOT_CENTER, 0.));
        line.paint(grow.branch(bounds.bottom(), stage), bounds.origin, px(1.), px(STEM_LINE), color, window);
    });
    line.absolute().left_0().top(middle).w(px(DOT_CENTER)).h(scaled(BRANCH_ARM))
}

/// A dot that grows to its `width`, at the part `t` of it.
fn landing(width: f32, center: f32, middle: Rems, color: Hsla, t: f32) -> Div {
    at(dot(width * t, color), width * t, center, middle)
}

/// `el`, `width` wide and high, with its middle at a point of the row.
fn at(el: Div, width: f32, center: f32, middle: Rems) -> Div {
    el.absolute().size(px(width)).left(px(center - width / 2.)).top(middle).mt(px(-width / 2.))
}

/// An element that only paints.
fn drawing(paint: impl FnOnce(Bounds<Pixels>, &mut Window) + 'static) -> Div {
    div().child(canvas(|_, _, _| (), move |bounds, (), window, _| paint(bounds, window)).size_full())
}

fn event_row() -> Div {
    h_flex().h(scaled(EVENT_ROW)).gap(px(8.)).items_center()
}

/// The row of a branch that opens on a click.
fn toggle_row(id: &'static str, toggle: Toggle, p: &Palette) -> impl IntoElement + ParentElement + FluentBuilder {
    let hover = p.text_strong;
    event_row()
        .id(id)
        .test_support()
        .cursor_pointer()
        .hover(move |s| s.text_color(hover))
        .on_click(move |_, _, cx| toggle(cx))
}

/// The right end of a [`toggle_row`]: a dot for something new (`new` is its
/// id), and which way it opens.
fn row_end(open: bool, new: Option<&'static str>, p: &Palette) -> Div {
    let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
    h_flex()
        .flex_1()
        .justify_end()
        .gap(px(8.))
        .items_center()
        .children(new.map(|id| dot(DOT, p.accent).id(id).test_support()))
        .child(Icon::new(chevron).with_size(px(14.)).flex_none())
}

/// A row of the list under a branch.
fn list_row() -> Div {
    h_flex().h(scaled(28.)).mx(px(-8.)).px(px(8.)).gap(px(8.)).items_center().rounded(RADIUS_MD)
}

fn strong(text: impl Into<SharedString>, color: Hsla) -> Div {
    div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(color).child(text.into())
}

fn external(p: &Palette) -> Icon {
    Icon::new(IconName::ExternalLink).with_size(px(13.)).flex_none().text_color(p.text_muted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, conclusion: Option<&str>) -> PrCheck {
        PrCheck { id: 0, name: name.into(), status: "COMPLETED".into(), conclusion: conclusion.map(Into::into), url: None, at: None }
    }

    #[test]
    fn failures_first_then_pending_then_by_name() {
        let checks = [
            check("b", Some("SUCCESS")),
            check("a", Some("SKIPPED")),
            check("z", None),
            check("y", Some("TIMED_OUT")),
            check("c", Some("FAILURE")),
        ];
        let names: Vec<_> = sorted(&checks).iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["c", "y", "z", "a", "b"]);
    }

    #[test]
    fn only_https_check_urls_open() {
        let with = |url: Option<&str>| link(&PrCheck { url: url.map(Into::into), ..check("ci", None) });
        assert_eq!(with(Some("https://ci.example/1")).as_deref(), Some("https://ci.example/1"));
        for url in [None, Some("http://ci.example/1"), Some("file:///c:/x.exe"), Some("")] {
            assert_eq!(with(url), None, "{url:?}");
        }
    }
}
