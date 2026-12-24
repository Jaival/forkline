//! Inline collapsible Checks and Commits strips for a pull request stream.
//! The Diff view is `files.rs`.

use fl_types::{PrCheck, PrDetail};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use crate::motion::hover_bg;
use crate::parts::{DOT, dot};
use crate::theme::{ActivePalette as _, RADIUS, TextScale as _, scaled};
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px,
};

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

/// Whether any check on `pr` has failed (used to auto-expand the inline checks strip).
pub(in crate::views::reading) fn has_failed_check(pr: &PrDetail) -> bool {
    pr.checks.iter().any(|c| classify(c) == CheckClass::Failed)
}

/// Inline collapsible Checks strip for the unified PR stream.
pub(in crate::views::reading) fn checks_strip(
    pr: &PrDetail,
    expanded: bool,
    new_checks: bool,
    on_toggle: impl Fn(&mut gpui_kit::Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let p = *cx.palette();
    let total = pr.checks.len();
    let passed = pr.checks.iter().filter(|c| matches!(classify(c), CheckClass::Passed | CheckClass::Neutral)).count();
    let failed = pr.checks.iter().filter(|c| classify(c) == CheckClass::Failed).count();
    let pending = pr.checks.iter().filter(|c| classify(c) == CheckClass::Pending).count();

    let (status_icon, status_color, headline, detail) = if failed > 0 {
        (
            IconName::CircleX,
            p.closed.fg,
            format!("{failed} of {total} checks failed"),
            if passed > 0 { Some(format!("{passed} passed")) } else { None },
        )
    } else if pending > 0 {
        (
            IconName::Clock,
            p.pending.fg,
            format!("{passed} of {total} checks passed"),
            Some(format!("{pending} running")),
        )
    } else {
        let s = if total == 1 { "" } else { "s" };
        (IconName::CircleCheck, p.open.fg, format!("All {total} check{s} passed"), None)
    };

    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    let header = h_flex()
        .id("pr-checks-strip")
        .test_support()
        .w_full()
        .h(scaled(32.))
        .px(px(12.))
        .gap(px(8.))
        .items_center()
        .cursor_pointer()
        .text_secondary()
        .child(Icon::new(chevron).with_size(px(13.)).flex_none().text_color(p.text_muted))
        .child(Icon::new(status_icon).with_size(px(14.)).flex_none().text_color(status_color))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if failed > 0 { p.closed.fg } else { p.text })
                .child(headline),
        )
        .children(detail.map(|d| div().min_w_0().truncate().text_small().text_color(p.text_muted).child(d)))
        .when(new_checks, |d| {
            d.child(dot(DOT, p.accent).id("new-Checks").test_support())
        })
        .child(div().flex_1())
        .child(div().flex_none().text_small().text_color(p.text_faint).child(if expanded { "Hide" } else { "Show" }))
        .on_click(move |_, window, cx| on_toggle(window, cx));
    let header = hover_bg(header, p.surface, Some(p.hover));

    let border = if failed > 0 { p.closed.fg.opacity(0.45) } else { p.border };
    let mut card = v_flex()
        .w_full()
        .rounded(RADIUS)
        .border_1()
        .border_color(border)
        .bg(p.surface)
        .overflow_hidden()
        .child(header);

    if expanded {
        let rows = sorted(&pr.checks).into_iter().enumerate().map(|(ix, c)| {
            let (icon, color) = match classify(c) {
                CheckClass::Passed => (IconName::Check, p.open.fg),
                CheckClass::Failed => (IconName::X, p.closed.fg),
                CheckClass::Pending => (IconName::Clock, p.pending.fg),
                CheckClass::Neutral => (IconName::Minus, p.neutral.fg),
            };
            let result = c.conclusion.as_deref().unwrap_or(&c.status).to_lowercase().replace('_', " ");
            let row = h_flex()
                .flex_none()
                .w_full()
                .h(scaled(28.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .text_secondary()
                .border_t_1()
                .border_color(p.border)
                .child(Icon::new(icon).with_size(px(13.)).flex_none().text_color(color))
                .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(c.name.clone()))
                .child(div().flex_none().text_small().text_color(p.text_muted).child(result));
            let Some(url) = link(c) else { return row.into_any_element() };
            let row = row
                .id(("check", ix))
                .test_support()
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child(Icon::new(IconName::ExternalLink).with_size(px(13.)).flex_none().text_color(p.text_muted));
            hover_bg(row, p.surface, Some(p.hover)).into_any_element()
        });
        card = card.child(v_flex().id("pr-checks-list").test_support().max_h(px(180.)).overflow_y_scroll().children(rows));
    }
    card.into_any_element()
}

/// Inline collapsible Commits strip for the unified PR stream.
pub(in crate::views::reading) fn commits_strip(
    pr: &PrDetail,
    expanded: bool,
    new_commits: bool,
    on_toggle: impl Fn(&mut gpui_kit::Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let p = *cx.palette();
    let mono = cx.theme().mono_font_family.clone();
    let total = pr.commits.len();
    let count_label = if total == 1 { "1 commit".to_owned() } else { format!("{total} commits") };
    let latest = pr.commits.last();
    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };

    let header = h_flex()
        .id("pr-commits-strip")
        .test_support()
        .w_full()
        .h(scaled(32.))
        .px(px(12.))
        .gap(px(8.))
        .items_center()
        .cursor_pointer()
        .text_secondary()
        .child(Icon::new(chevron).with_size(px(13.)).flex_none().text_color(p.text_muted))
        .child(Icon::new(IconName::GitCommitHorizontal).with_size(px(14.)).flex_none().text_color(p.text_muted))
        .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(p.text).child(count_label))
        .when_some(latest, |d, c| {
            let sha: String = c.oid.chars().take(7).collect();
            d.child(
                div()
                    .flex_none()
                    .font_family(mono.clone())
                    .text_small()
                    .text_color(p.accent_text)
                    .child(sha),
            )
            .child(div().flex_1().min_w_0().truncate().text_small().text_color(p.text_muted).child(c.headline.clone()))
        })
        .when(latest.is_none(), |d| d.child(div().flex_1()))
        .when(new_commits, |d| {
            d.child(dot(DOT, p.accent).id("new-Commits").test_support())
        })
        .child(div().flex_none().text_small().text_color(p.text_faint).child(if expanded { "Hide" } else { "Show" }))
        .on_click(move |_, window, cx| on_toggle(window, cx));
    let header = hover_bg(header, p.surface, Some(p.hover));

    let mut card = v_flex()
        .w_full()
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .overflow_hidden()
        .child(header);

    if expanded {
        let now = fl_sync::now();
        let rows = pr.commits.iter().enumerate().map(|(ix, c)| {
            let sha: String = c.oid.chars().take(7).collect();
            h_flex()
                .id(SharedString::from(format!("pr-commit-{ix}")))
                .flex_none()
                .w_full()
                .h(scaled(28.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .text_secondary()
                .border_t_1()
                .border_color(p.border)
                .child(div().flex_none().font_family(mono.clone()).text_small().text_color(p.accent_text).child(sha))
                .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(c.headline.clone()))
                .children(c.author.clone().map(|a| div().flex_none().text_small().text_color(p.text_muted).child(a)))
                .children(
                    c.authored_at
                        .map(|at| div().flex_none().text_small().text_color(p.text_muted).child(crate::text::ago(now - at))),
                )
        });
        card = card.child(v_flex().id("pr-commits-list").test_support().max_h(px(180.)).overflow_y_scroll().children(rows));
    }
    card.into_any_element()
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
