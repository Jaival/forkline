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
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px,
};

use crate::{icons, rail};
use crate::theme::{ActivePalette as _, RADIUS, RADIUS_SM, SIDEBAR_WIDTH, TextScale as _, scaled};
use crate::view_ref::ViewRef;
use crate::workspace::{OpenRecents, Workspace};

/// `active`: the active view; its row is highlighted. `login`: the
/// signed-in account, shown at the bottom. `draft_prs`: PRs with unsent inline
/// review comments (shown when workspace tabs are off).
pub fn render(
    ws: &Entity<Workspace>,
    active: Option<&ViewRef>,
    inbox_unread: u32,
    pinned: &[RepoSummary],
    draft_prs: &[(IssueId, usize)],
    login: Option<&str>,
    cx: &App,
) -> impl IntoElement + use<> {
    let p = cx.palette();
    let nav = |id: &'static str, view_ref: ViewRef, count: u32| {
        let ws = ws.clone();
        // A filtered Pulls tab or a Search tab with a query still lights its row.
        let selected = active.is_some_and(|a| a.same_kind(&view_ref));
        // Selected: the accent-tinted row colour; hover: the neutral raised one.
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
        crate::motion::hover_bg(row, bg, (!selected).then_some(p.raised))
    };
    let heading = |text: &'static str| {
        h_flex()
            .h(scaled(28.))
            .mt(px(10.))
            .px(px(10.))
            .items_center()
            .text_label()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_faint)
            .child(div().flex_1().child(text))
    };
    let icon_button = |id: &'static str, icon: IconName, tip: &str| {
        let style = ButtonCustomVariant::new(cx).color(p.surface).foreground(p.text_muted).hover(p.raised).active(p.raised);
        Button::new(id).custom(style).small().icon(Icon::new(icon).with_size(px(16.))).tooltip(tip.to_string())
    };

    let pinned_rows = pinned.iter().map(|r| {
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
        crate::motion::hover_bg(row, p.raised.opacity(0.), Some(p.raised))
    });
    let colours: Vec<(String, i64)> = pinned.iter().map(|r| (format!("{}/{}", r.owner, r.name), r.id)).collect();
    let pinned_heading = heading("Pinned").when(!colours.is_empty(), |h| {
        h.child(icon_button("nav-pinned-colours", IconName::Palette, "Repository colours").dropdown_menu(rail::colour_menu(ws.clone(), colours)))
    });

    let account = login.map(|login| {
        let style = ButtonCustomVariant::new(cx).color(p.surface).foreground(p.text).hover(p.raised).active(p.raised);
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
            .dropdown_menu(rail::account_menu(ws, login))
    });
    let theme_icon = if p.dark { IconName::Moon } else { IconName::Sun };
    let collapse = {
        let ws = ws.clone();
        icon_button("nav-collapse", IconName::PanelLeftClose, "Collapse sidebar (Ctrl+B)")
            .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.toggle_sidebar(window, cx)))
    };

    let drafts_row = (!draft_prs.is_empty()).then(|| {
        let total: usize = draft_prs.iter().map(|(_, n)| *n).sum();
        let single_pr = (draft_prs.len() == 1).then_some(draft_prs[0].0);
        let ws = ws.clone();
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
        crate::motion::hover_bg(row, p.surface, Some(p.raised))
    });

    v_flex()
        .id("sidebar")
        .w(scaled(SIDEBAR_WIDTH))
        .h_full()
        .flex_none()
        .p(px(8.))
        .bg(p.surface)
        .text_body()
        .child(nav("nav-home", ViewRef::Home, 0))
        .child(nav("nav-inbox", ViewRef::Inbox, inbox_unread))
        .child(nav("nav-pulls", ViewRef::Pulls { repo_id: None }, 0))
        .child(nav("nav-issues", ViewRef::Issues { repo_id: None }, 0))
        .child(nav("nav-reviews", ViewRef::Reviews, 0))
        .children(drafts_row)
        .child(heading("Browse"))
        .child(nav("nav-repos", ViewRef::Repos, 0))
        .child(nav("nav-starred", ViewRef::Starred, 0))
        .child(nav("nav-explore", ViewRef::Explore, 0))
        .child(nav("nav-search", ViewRef::Search { q: String::new() }, 0))
        .child(pinned_heading)
        .child(
            v_flex()
                .id("nav-pinned-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(pinned_rows)
                .when(pinned.is_empty(), |list| {
                    // Pinned repos get every issue and PR synced; without
                    // any, the lists show only the viewer's own items.
                    let ws = ws.clone();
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
                }),
        )
        .child(
            h_flex()
                .pt(px(6.))
                .px(px(4.))
                .gap(px(4.))
                .items_center()
                .children(account)
                .when(login.is_none(), |h| h.child(div().flex_1()))
                .child(icon_button("nav-theme", theme_icon, "Theme").dropdown_menu(rail::theme_menu(ws)))
                .child(collapse),
        )
}
