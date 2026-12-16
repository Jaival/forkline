//! Header of the reading pane: repo and number, title, state and meta line.

use fl_types::{IssueState, Label, QueueRow, User};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px, rgb,
};

use super::Detail;
use crate::icons::{ListIcons, Mark};
use crate::motion::hover_bg;
use crate::theme::{ActivePalette as _, Palette, RADIUS_SM, StateColor, TextScale as _, scaled};
use crate::workspace::GoBack;

/// What the header shows beside the detail: the item's GitHub page, assignees
/// and pending markers.
pub(super) struct Extra<'a> {
    pub url: Option<String>,
    pub assignees: &'a [User],
    pub labels_pending: bool,
    pub assignees_pending: bool,
    pub back_label: Option<SharedString>,
}

/// `row` is the selected queue row (absent in an item tab); `detail` arrives a
/// moment later. Render from `detail` when it is there, else from `row`.
pub(super) fn render(row: Option<&QueueRow>, detail: Option<&Detail>, extra: Extra<'_>, cx: &App) -> AnyElement {
    let p = cx.palette();
    let mono = cx.theme().mono_font_family.clone();
    let block = v_flex().flex_none().pt(px(18.)).px(px(24.)).pb(px(14.)).gap(px(8.));
    let (repo, number, title, state, author) = match (detail, row) {
        (Some(detail), _) => {
            let item = detail.row();
            (&item.repo, Some(item.number), &item.title, Some(item.state), Some(&item.author))
        }
        (None, Some(row)) => (&row.repo, row.number, &row.title, row.state, row.author.as_ref()),
        (None, None) => return block.into_any_element(),
    };

    let pr = detail.and_then(Detail::pr);
    let is_pr = pr.is_some() || row.is_some_and(|r| r.is_pr);
    let is_draft = pr.map_or_else(|| row.is_some_and(|r| r.draft), |pr| pr.is_draft);
    let badge = state.map(|state| {
        let mark = Mark::new(is_pr, Some(state), is_draft);
        let text = match (state, mark) {
            (_, Mark::PrDraft) => "Draft",
            (IssueState::Open, _) => "Open",
            (IssueState::Merged, _) => "Merged",
            (IssueState::Closed, _) => "Closed",
        };
        (text, mark.icon(ListIcons::get(cx)), mark.color(p))
    });
    let labels: &[Label] = match detail {
        Some(Detail::Issue { detail, .. }) => &detail.labels,
        Some(Detail::Pr(pr)) => &pr.labels,
        None => &[],
    };
    let person = |login: &str| {
        h_flex()
            .gap(px(6.))
            .items_center()
            .child(fl_ui::avatar(login, 18., p.avatar(login)))
            .child(div().text_color(p.text).child(login.to_owned()))
    };

    let meta = h_flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.))
        .text_secondary()
        .text_color(p.text_muted)
        .children(badge.map(|(text, icon, color)| state_pill(text, icon, color)))
        .when_some(pr, |d, pr| {
            d.child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(person(&pr.row.author))
                    .child("wants to merge into")
                    .child(branch(&pr.base_ref, &mono, p)),
            )
            .child({
                let head = pr.head_ref.clone();
                h_flex().min_w_0().gap(px(6.)).items_center().child("from").child(
                    branch(&head, &mono, p)
                        .id("head-branch")
                        .test_support()
                        .cursor_pointer()
                        .tooltip(|window, cx| Tooltip::new("Copy branch name").build(window, cx))
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(head.clone()))),
                )
            })
            .child(
                h_flex()
                    .gap(px(4.))
                    .child(div().text_color(p.added).child(format!("+{}", pr.additions)))
                    .child(div().text_color(p.removed).child(format!("\u{2212}{}", pr.deletions))),
            )
        })
        .when_some(detail, |d, detail| match detail {
            Detail::Issue { detail, .. } => d
                .child(h_flex().gap(px(6.)).child(person(&detail.row.author)).child("opened this issue"))
                .child(format!("{} comments", detail.row.comments)),
            Detail::Pr(_) => d,
        })
        .when(detail.is_none(), |d| d.children(author.map(|a| person(a))))
        .children(labels.iter().map(|label| {
            let (border, text) = p.label(parse_color(&label.color).unwrap_or(p.text_muted));
            div()
                .px(px(8.))
                .rounded_full()
                .border_1()
                .border_color(border)
                .text_color(text)
                .child(label.name.clone())
        }))
        .when(extra.labels_pending, |d| d.child(pending("labels-pending", "labels pending", p)))
        .when(detail.is_some() && !extra.assignees.is_empty(), |d| {
            let logins: Vec<&str> = extra.assignees.iter().map(|u| u.login.as_str()).collect();
            d.child(format!("Assigned: {}", logins.join(", ")))
        })
        .when(extra.assignees_pending, |d| d.child(pending("assignees-pending", "assignees pending", p)));

    let mut path = h_flex()
        .gap(px(6.))
        .items_center()
        .text_secondary()
        .text_color(p.text_muted);
    if let Some(back_label) = extra.back_label {
        let back = h_flex()
            .id("reading-back")
            .test_support()
            .h(scaled(22.))
            .px(px(6.))
            .ml(px(-6.))
            .gap(px(4.))
            .items_center()
            .rounded(RADIUS_SM)
            .text_color(p.text_muted)
            .cursor_pointer()
            .child(Icon::new(IconName::ArrowLeft).with_size(px(12.)))
            .child(div().max_w(px(160.)).truncate().child(back_label))
            .tooltip(|window, cx| Tooltip::new("Back (Alt+Left / Esc)").build(window, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(GoBack), cx));
        path = path
            .child(hover_bg(back, p.bg, Some(p.raised)))
            .child(div().text_color(p.text_faint).child("/"));
    }
    path = path.child(div().font_family(mono).text_small().child(repo.clone()));
    if let Some(number) = number {
        path = path.child(format!("#{number}"));
    }
    if let Some(url) = extra.url {
        path = path.child(div().flex_1()).child(
            Button::new("open-on-github")
                .ghost()
                .small()
                .icon(IconName::ExternalLink)
                .tooltip("Open on GitHub (O)")
                .on_click(move |_, _, cx| cx.open_url(&url)),
        );
    }
    block
        .child(path)
        .child(
            div()
                .text_reading_title()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_strong)
                .child(title.clone()),
        )
        .child(meta)
        .into_any_element()
}

/// A branch name on its chip.
fn branch(name: &str, mono: &SharedString, p: &Palette) -> Div {
    div()
        .min_w_0()
        .truncate()
        .px(px(6.))
        .rounded(RADIUS_SM)
        .bg(p.raised)
        .text_color(p.accent_text)
        .font_family(mono.clone())
        .text_label()
        .child(name.to_owned())
}

/// The state with its icon, on the state's fill.
fn state_pill(text: &'static str, icon: Icon, color: StateColor) -> Div {
    h_flex()
        .h(scaled(22.))
        .pl(px(7.))
        .pr(px(9.))
        .gap(px(5.))
        .items_center()
        .rounded_full()
        .bg(color.fill)
        .text_color(color.on_fill)
        .font_weight(FontWeight::MEDIUM)
        .child(icon.with_size(px(13.)))
        .child(text)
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
