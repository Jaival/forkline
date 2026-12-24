//! The labelled sidebar on the left edge (the default): navigation with
//! names and the inbox count, pinned repositories, then the account, the theme menu and the collapse button. Ctrl+B swaps it for the
//! icon rail (`rail.rs`); both use the same `nav-*` element ids.

use fl_types::{IssueId, RepoSummary};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use crate::motion::DropdownMenu as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px,
};

use crate::{icons, rail};
use crate::theme::{ActivePalette as _, RADIUS, RADIUS_SM, SIDEBAR_WIDTH, TextScale as _, scaled};
use crate::view_ref::ViewRef;
use crate::workspace::{OpenRecents, Workspace};

/// What the sidebar and the rail show.
pub struct Nav<'a> {
    pub ws: &'a Entity<Workspace>,
    /// The active view; its row is highlighted.
    pub active: &'a ViewRef,
    pub inbox_unread: u32,
    pub pinned: &'a [RepoSummary],
    /// PRs with unsent inline review comments, and how many each has.
    pub draft_prs: &'a [(IssueId, usize)],
}

/// `login`: the account, shown at the bottom.
pub fn render(nav: &Nav, login: Option<&str>, cx: &App) -> impl IntoElement + use<> {
    let entry = |id: &'static str, view_ref: ViewRef| entry(nav, id, view_ref, cx);
    v_flex()
        .id("sidebar")
        .w(scaled(SIDEBAR_WIDTH))
        .h_full()
        .flex_none()
        .p(px(8.))
        .bg(cx.palette().surface)
        .text_body()
        .child(entry("nav-home", ViewRef::Home))
        .child(entry("nav-inbox", ViewRef::Inbox))
        .child(entry("nav-pulls", ViewRef::Pulls { repo_id: None }))
        .child(entry("nav-issues", ViewRef::Issues { repo_id: None }))
        .child(entry("nav-reviews", ViewRef::Reviews))
        .children(drafts_row(nav, cx))
        .child(heading("Browse", cx))
        .child(entry("nav-repos", ViewRef::Repos))
        .child(entry("nav-starred", ViewRef::Starred))
        .child(entry("nav-explore", ViewRef::Explore))
        .child(entry("nav-search", ViewRef::Search { q: String::new() }))
        .child(pinned_heading(nav, cx))
        .child(pinned_list(nav, cx))
        .child(account_block(nav.ws, login, cx))
}

/// One view's row.
fn entry(nav: &Nav, id: &'static str, view_ref: ViewRef, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    let count = if view_ref == ViewRef::Inbox { nav.inbox_unread } else { 0 };
    let ws = nav.ws.clone();
    // A filtered Pulls tab or a Search tab with a query still lights its row.
    let selected = nav.active.same_kind(&view_ref);
    let (bg, fg) = if selected { (p.selected, p.text_strong) } else { (p.surface, p.text_muted) };
    let count = (count > 0).then(|| {
        let text = crate::text::count(count);
        div().text_small().text_color(if selected { p.accent_text } else { p.text_muted }).child(text)
    });
    let row = h_flex()
        .id(id)
        .test_support()
        .h(scaled(30.))
        .px(px(10.))
        .gap(px(10.))
        .items_center()
        .rounded(RADIUS)
        .text_color(fg)
        .cursor_pointer()
        .child(icons::nav(&view_ref, 16., selected, p.text_muted, p))
        .child(div().flex_1().min_w_0().truncate().child(view_ref.title()))
        .children(count)
        .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.go_to(view_ref.clone(), window, cx)));
    crate::motion::hover_bg(row, bg, (!selected).then_some(p.hover))
}

fn heading(text: &'static str, cx: &App) -> Div {
    let p = cx.palette();
    h_flex()
        .h(scaled(28.))
        .mt(px(10.))
        .px(px(10.))
        .items_center()
        .text_label()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_faint)
        .child(div().flex_1().child(text))
}

fn icon_button(id: &'static str, icon: IconName, tip: &str, cx: &App) -> Button {
    let p = cx.palette();
    let style = ButtonCustomVariant::new(cx).color(p.surface).foreground(p.text_muted).hover(p.hover).active(p.hover);
    Button::new(id).custom(style).small().icon(Icon::new(icon).with_size(px(16.))).tooltip(tip.to_string())
}

fn pinned_heading(nav: &Nav, cx: &App) -> Div {
    let colours: Vec<(String, i64)> = nav.pinned.iter().map(|r| (format!("{}/{}", r.owner, r.name), r.id)).collect();
    heading("Pinned", cx).when(!colours.is_empty(), |h| {
        h.child(icon_button("nav-pinned-colours", IconName::Palette, "Repository colours", cx).dropdown_menu(rail::colour_menu(nav.ws.clone(), colours)))
    })
}

fn pinned_row(ws: &Entity<Workspace>, r: &RepoSummary, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    let name = format!("{}/{}", r.owner, r.name);
    let ws = ws.clone();
    let repo_id = r.id;
    let counts = format!("{} · {}", r.open_prs, r.open_issues);
    let tip = format!("{name}\n{} open PRs · {} open issues", r.open_prs, r.open_issues);
    let row = h_flex()
        .id(SharedString::from(format!("nav-pinned-{repo_id}")))
        .test_support()
        .h(scaled(28.))
        .px(px(10.))
        .gap(px(10.))
        .items_center()
        .rounded(RADIUS)
        .text_color(p.text_muted)
        .cursor_pointer()
        .child(crate::repo_color::dot(&name, cx))
        // The owner is often the same on every row: show the name, the
        // full name on hover.
        .child(div().flex_1().min_w_0().truncate().child(r.name.clone()))
        .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        .child(div().text_small().child(counts))
        .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Repo { repo_id }, window, cx)));
    crate::motion::hover_bg(row, p.hover.opacity(0.), Some(p.hover))
}

/// The pinned repositories, or a hint when there are none.
fn pinned_list(nav: &Nav, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    v_flex()
        .id("nav-pinned-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .children(nav.pinned.iter().map(|r| pinned_row(nav.ws, r, cx)))
        .when(nav.pinned.is_empty(), |list| {
            // Pinned repos get every issue and PR synced; without
            // any, the lists show only the viewer's own items.
            let ws = nav.ws.clone();
            list.child(
                v_flex()
                    .px(px(10.))
                    .gap(px(6.))
                    .items_start()
                    .child(div().text_small().text_color(p.text_faint).child("Pin repositories to sync all their issues and pull requests."))
                    .child(
                        Button::new("nav-pin-repos")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::Pin).with_size(px(14.)))
                            .label("Pin repositories")
                            .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.go_to(ViewRef::Repos, window, cx))),
                    ),
            )
        })
}

/// The unsent inline review comments, if any.
fn drafts_row(nav: &Nav, cx: &App) -> Option<impl IntoElement + use<>> {
    let (p, draft_prs) = (cx.palette(), nav.draft_prs);
    if draft_prs.is_empty() {
        return None;
    }
    let total: usize = draft_prs.iter().map(|(_, n)| *n).sum();
    let single_pr = (draft_prs.len() == 1).then_some(draft_prs[0].0);
    let ws = nav.ws.clone();
    let row = h_flex()
        .id("nav-drafts")
        .test_support()
        .mt(px(4.))
        .h(scaled(28.))
        .px(px(10.))
        .gap(px(8.))
        .items_center()
        .rounded(RADIUS)
        .text_secondary()
        .text_color(p.text)
        .cursor_pointer()
        .child(div().size(px(6.)).flex_none().rounded_full().bg(p.pending.fg))
        .child(div().flex_1().min_w_0().truncate().child("Unsent drafts"))
        .child(
            div()
                .px(px(6.))
                .rounded(RADIUS_SM)
                .bg(p.pending.fill)
                .text_color(p.pending.on_fill)
                .text_label()
                .child(total.to_string()),
        )
        .on_click(move |_, window, cx| match single_pr {
            Some(id) => ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id }, window, cx)),
            None => window.dispatch_action(Box::new(OpenRecents), cx),
        });
    Some(crate::motion::hover_bg(row, p.surface, Some(p.hover)))
}

/// The account, the theme menu and the collapse button.
fn account_block(ws: &Entity<Workspace>, login: Option<&str>, cx: &App) -> Div {
    let p = cx.palette();
    let account = login.map(|login| {
        let style = ButtonCustomVariant::new(cx).color(p.surface).foreground(p.text).hover(p.hover).active(p.hover);
        Button::new("nav-account")
            .custom(style)
            .flex_1()
            .min_w_0()
            .justify_start()
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(8.))
                    .items_center()
                    .child(fl_ui::avatar(login, 26., p.avatar(login)))
                    .child(div().min_w_0().truncate().child(login.to_owned())),
            )
            .dropdown_menu(rail::account_menu(ws))
    });
    let theme_icon = if p.dark { IconName::Moon } else { IconName::Sun };
    let collapse = {
        let ws = ws.clone();
        icon_button("nav-collapse", IconName::PanelLeftClose, "Collapse sidebar (Ctrl+B)", cx)
            .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.toggle_sidebar(window, cx)))
    };
    h_flex()
        .pt(px(6.))
        .px(px(4.))
        .gap(px(4.))
        .items_center()
        .children(account)
        .when(login.is_none(), |h| h.child(div().flex_1()))
        .child(icon_button("nav-theme", theme_icon, "Theme", cx).dropdown_menu(rail::theme_menu(ws)))
        .child(collapse)
}
