//! The timeline's line and what branches off it: the checks, the commits and
//! the events of the thread. Checks and commits open on a click.

use fl_types::{PrCheck, PrCommit};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px,
};

use crate::motion::hover_bg;
use crate::parts::{BRANCH_ARM, DOT, branch_end, dot};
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
/// The failed checks that a closed row names.
const NAMED: usize = 2;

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
pub(super) fn checks(all: &[PrCheck], open: bool, new: bool, asking: bool, toggle: Toggle, cx: &App) -> Div {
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
    branch(row, color, p).children(ring).when(open, |d| {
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
pub(super) fn commits(all: &[PrCommit], open: bool, new: bool, toggle: Toggle, cx: &App) -> Div {
    let p = cx.palette();
    let count = if all.len() == 1 { "1 commit".to_owned() } else { format!("{} commits", all.len()) };
    let row = toggle_row("pr-commits-strip", toggle, p)
        .child(strong(count, p.text))
        .children(all.last().map(|c| div().min_w_0().truncate().child(c.headline.clone())))
        .child(row_end(open, new.then_some("new-Commits"), p));
    let mono = &cx.theme().mono_font_family;
    let now = fl_sync::now();
    let small = |text: String| div().flex_none().text_small().child(text);
    branch(row, p.stem, p).when(open, |d| {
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
pub(super) fn event(who: &str, what: Div, when: Option<String>, color: Hsla, p: &Palette) -> Div {
    let row = event_row()
        .child(strong(who.to_owned(), p.text))
        .child(what.min_w_0().truncate())
        .children(when.map(|when| div().flex_none().child(when)));
    branch(row, color, p)
}

/// The line behind an entry. `top`: where it starts, at the default font
/// size; `None` when it comes from the entry above.
pub(super) fn stem(top: Option<f32>, p: &Palette) -> Div {
    let line = div().absolute().left(px(STEM - STEM_LINE / 2.)).w(px(STEM_LINE)).bottom_0().bg(p.stem);
    match top {
        Some(top) => line.top(scaled(top)),
        // One pixel into the entry above: heights end on part of a pixel,
        // which would leave a seam.
        None => line.top(px(-1.)),
    }
}

/// `row` at the end of a branch: a bend off the line and a dot.
fn branch(row: impl IntoElement, color: Hsla, p: &Palette) -> Div {
    let end = branch_end(STEM, DOT_CENTER, scaled(EVENT_ROW / 2.), color);
    div().relative().pl(px(TEXT_LEFT)).text_secondary().text_color(p.text_muted).children(end).child(row)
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
