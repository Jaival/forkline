//! Header of the reading pane: where the item is and the actions on it, its
//! title, the facts and the people.

use fl_types::{IssueState, Label, QueueRow, User};
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px, rgb,
};

use super::{Detail, SHEET_PADDING};
use crate::icons::{ListIcons, Mark};
use crate::motion::hover_bg;
use crate::parts::{DOT, dot};
use crate::theme::{ActivePalette as _, Palette, RADIUS_SM, TextScale as _, scaled};
use crate::workspace::GoBack;

/// What the header shows beside the detail.
pub(super) struct Extra<'a> {
    pub assignees: &'a [User],
    pub labels_pending: bool,
    pub assignees_pending: bool,
    pub back_label: Option<SharedString>,
    /// Over a diff: one line, with the title in it.
    pub compact: bool,
    /// The buttons at the right end of the path line.
    pub actions: AnyElement,
}

/// What a queue row and the detail both know.
struct Item<'a> {
    repo: &'a str,
    number: Option<i64>,
    title: &'a str,
    state: Option<IssueState>,
    author: Option<&'a str>,
    mark: Mark,
}

impl<'a> Item<'a> {
    /// `row` is the selected queue row (absent in an item tab); `detail`
    /// arrives a moment later and wins.
    fn new(row: Option<&'a QueueRow>, detail: Option<&'a Detail>) -> Option<Self> {
        if let Some(detail) = detail {
            let item = detail.row();
            let draft = detail.pr().map_or_else(|| row.is_some_and(|r| r.draft), |pr| pr.is_draft);
            return Some(Self {
                repo: &item.repo,
                number: Some(item.number),
                title: &item.title,
                state: Some(item.state),
                author: Some(&item.author),
                mark: Mark::new(item.is_pr, Some(item.state), draft),
            });
        }
        row.map(|row| Self {
            repo: &row.repo,
            number: row.number,
            title: &row.title,
            state: row.state,
            author: row.author.as_deref(),
            mark: Mark::new(row.is_pr, row.state, row.draft),
        })
    }
}

pub(super) fn render(row: Option<&QueueRow>, detail: Option<&Detail>, extra: Extra<'_>, cx: &App) -> AnyElement {
    let Some(item) = Item::new(row, detail) else { return div().into_any_element() };
    let p = cx.palette();
    if extra.compact {
        let title: SharedString = item.title.to_owned().into();
        let tip = title.clone();
        let title = div()
            .id("reading-title")
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_strong)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(title);
        return div().flex_none().py(px(11.)).child(path(&item, extra.back_label, title, extra.actions, cx)).into_any_element();
    }
    let people = people(detail, &extra, p);
    v_flex()
        .flex_none()
        .pt(px(11.))
        .pb(px(12.))
        .child(path(&item, extra.back_label, div().flex_1(), extra.actions, cx))
        .child(
            div()
                .px(px(SHEET_PADDING))
                .pt(px(11.))
                .text_reading_title()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_strong)
                .child(item.title.to_owned()),
        )
        .child(facts(&item, detail, cx).px(px(SHEET_PADDING)).pt(px(7.)))
        .children(people.map(|d| d.px(px(SHEET_PADDING)).pt(px(6.))))
        .into_any_element()
}

/// The way back, repository and number, `middle`, and the actions.
fn path(item: &Item<'_>, back_label: Option<SharedString>, middle: impl gpui_kit::IntoElement, actions: AnyElement, cx: &App) -> Div {
    let p = cx.palette();
    let back = back_label.map(|label| {
        let back = h_flex()
            .id("reading-back")
            .test_support()
            .h(scaled(22.))
            .px(px(6.))
            .ml(px(-6.))
            .gap(px(4.))
            .items_center()
            .rounded(RADIUS_SM)
            .cursor_pointer()
            .child(Icon::new(IconName::ArrowLeft).with_size(px(12.)))
            .child(div().max_w(px(160.)).truncate().child(label))
            .tooltip(|window, cx| Tooltip::new("Back (Alt+Left / Esc)").build(window, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(GoBack), cx));
        hover_bg(back, p.bg, Some(p.raised))
    });
    let full: SharedString = item.repo.to_owned().into();
    let name = item.repo.rsplit('/').next().unwrap_or(item.repo).to_owned();
    h_flex()
        // With and without the `Thread | Diff` buttons.
        .h(scaled(29.))
        .pl(px(SHEET_PADDING))
        .pr(px(12.))
        .gap(px(8.))
        .items_center()
        .text_secondary()
        .text_color(p.text_muted)
        .when_some(back, |d, back| d.child(back).child(div().text_color(p.text_faint).child("/")))
        .when(!item.repo.is_empty(), |d| {
            d.child(crate::repo_color::dot(item.repo, cx)).child(
                div()
                    .id("reading-repo")
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                    .child(name),
            )
        })
        .children(item.number.map(|number| div().flex_none().child(format!("#{number}"))))
        .child(middle)
        .child(actions)
}

/// One line: the state, who wants what, and how much changes.
fn facts(item: &Item<'_>, detail: Option<&Detail>, cx: &App) -> Div {
    let p = cx.palette();
    let state = item.state.map(|state| {
        let text = match (state, item.mark) {
            (_, Mark::PrDraft) => "Draft",
            (IssueState::Open, _) => "Open",
            (IssueState::Merged, _) => "Merged",
            (IssueState::Closed, _) => "Closed",
        };
        h_flex()
            .flex_none()
            .mr(px(3.))
            .gap(px(6.))
            .items_center()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(item.mark.color(p).fg)
            .child(item.mark.icon(ListIcons::get(cx)).with_size(px(15.)))
            .child(text)
    });
    let line = h_flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(8.))
        .text_secondary()
        .text_color(p.text_muted)
        .children(state)
        .children(item.author.map(|author| {
            div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(author.to_owned())
        }));
    let pr = match detail {
        None => return line,
        Some(Detail::Issue { detail, .. }) => {
            return line.child(format!("opened this issue \u{b7} {} comments", detail.row.comments));
        }
        Some(Detail::Pr(pr)) => pr,
    };
    let branch = |name: &str| {
        div()
            .min_w_0()
            .truncate()
            .font_family(cx.theme().mono_font_family.clone())
            .text_color(p.accent_text)
            .child(name.to_owned())
    };
    let head = pr.head_ref.clone();
    line.child("wants to merge")
        .child(
            branch(&head)
                .id("head-branch")
                .test_support()
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::new("Copy branch name").build(window, cx))
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(head.clone()))),
        )
        .child("into")
        .child(branch(&pr.base_ref))
        .child(
            h_flex()
                .flex_none()
                .gap(px(5.))
                .child(div().text_color(p.added).child(format!("+{}", pr.additions)))
                .child(div().text_color(p.removed).child(format!("\u{2212}{}", pr.deletions))),
        )
}

/// Labels, reviewers and assignees; `None` when there are none.
fn people(detail: Option<&Detail>, extra: &Extra<'_>, p: &Palette) -> Option<Div> {
    let detail = detail?;
    let (labels, reviewers): (&[Label], &[String]) = match detail {
        Detail::Issue { detail, .. } => (&detail.labels, &[]),
        Detail::Pr(pr) => (&pr.labels, &pr.review_requests),
    };
    let assignees: Vec<&str> = extra.assignees.iter().map(|u| u.login.as_str()).collect();
    if labels.is_empty() && reviewers.is_empty() && assignees.is_empty() && !extra.labels_pending && !extra.assignees_pending {
        return None;
    }
    let names = |what: &'static str, names: String| {
        h_flex().gap(px(5.)).child(what).child(div().text_color(p.text).child(names))
    };
    let row = h_flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(14.))
        .gap_y(px(3.))
        .text_secondary()
        .text_color(p.text_muted)
        .children(labels.iter().map(|label| {
            let color = parse_color(&label.color).unwrap_or(p.text_muted);
            h_flex().gap(px(6.)).items_center().child(dot(DOT, p.label(color).1)).child(label.name.clone())
        }))
        .when(extra.labels_pending, |d| d.child(pending("labels-pending", "labels pending", p)))
        .when(!reviewers.is_empty(), |d| d.child(names("Reviewers", reviewers.join(", "))))
        .when(!assignees.is_empty(), |d| d.child(names("Assigned", assignees.join(", "))))
        .when(extra.assignees_pending, |d| d.child(pending("assignees-pending", "assignees pending", p)));
    Some(row)
}

/// A change GitHub has not confirmed yet.
fn pending(id: &'static str, text: &'static str, p: &Palette) -> impl gpui_kit::IntoElement {
    div()
        .id(id)
        .test_support()
        .px(px(8.))
        .rounded_full()
        .bg(p.neutral.fill)
        .text_color(p.neutral.on_fill)
        .child(SharedString::from(text))
}

/// GitHub label colour: six hex digits, no `#`.
pub(super) fn parse_color(hex: &str) -> Option<Hsla> {
    u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6).map(|c| rgb(c).into())
}
