//! The icon rail: the collapsed sidebar (`sidebar.rs`, Ctrl+B). Navigation,
//! one menu for repositories (with the pinned ones), the expand button, the theme menu and the account
//! avatar.

use fl_types::{IssueId, RepoSummary};
use fl_ui::avatar;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use crate::motion::DropdownMenu as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Sizable as _, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};

use crate::theme::{ActivePalette as _, Choices, RADIUS, RAIL_BUTTON, RAIL_WIDTH};
use crate::view_ref::ViewRef;
use crate::workspace::Workspace;

/// `active`: the focused tab's view; its button is highlighted. `login`: the
/// signed-in account, shown as an avatar at the bottom.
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
    // Quiet at rest (faint, 16 px); the selected one gets the accent, a soft
    // box and a bar on the rail's left edge.
    let frame = |id: &'static str, tip: SharedString, selected: bool| {
        let (bg, fg) = if selected { (p.accent_fill.opacity(0.16), p.accent_text) } else { (p.surface.opacity(0.), p.text_faint) };
        let style = ButtonCustomVariant::new(cx).color(bg).foreground(fg).hover(p.raised).active(p.raised);
        Button::new(id)
            .custom(style)
            .size(px(RAIL_BUTTON))
            // The kit's padding grows with the text and would cut the icon.
            .p_0()
            .justify_center()
            .rounded(RADIUS)
            .tooltip(tip)
    };
    let button = |id: &'static str, icon: IconName, tip: SharedString| {
        frame(id, tip, false).child(gpui_kit::component::Icon::new(icon).with_size(px(16.)))
    };
    // A view's icon draws in the logo's two colours while selected.
    let view_button = |id: &'static str, view_ref: &ViewRef, tip: SharedString, selected: bool| {
        frame(id, tip, selected).child(crate::icons::nav(view_ref, 16., selected, p.text_faint, p))
    };
    let slot = |selected: bool, button: gpui_kit::AnyElement| {
        let inset = (RAIL_WIDTH - RAIL_BUTTON) / 2.;
        div().relative().child(button).when(selected, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(-inset))
                    .top(px((RAIL_BUTTON - 16.) / 2.))
                    .w(px(3.))
                    .h(px(16.))
                    .rounded_r(px(2.))
                    .bg(p.accent_fill),
            )
        })
    };
    let nav = |id: &'static str, view_ref: ViewRef, tip: SharedString| {
        let ws = ws.clone();
        // A filtered Pulls tab or a Search tab with a query still lights its button.
        let selected = active.is_some_and(|a| a.same_kind(&view_ref));
        let btn = view_button(id, &view_ref, tip, selected)
            .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.go_to(view_ref.clone(), window, cx)));
        slot(selected, btn.into_any_element())
    };

    let home = nav("nav-home", ViewRef::Home, ViewRef::Home.title());
    // Unread Inbox: a dot off the icon's corner, clear of its own dot; the count is in the tooltip.
    let inbox_tip = match inbox_unread {
        0 => ViewRef::Inbox.title(),
        n => format!("{} ({n} unread)", ViewRef::Inbox.title()).into(),
    };
    let inbox = nav("nav-inbox", ViewRef::Inbox, inbox_tip).when(inbox_unread > 0, |d| {
        d.child(
            div()
                .id("nav-inbox-count")
                .absolute()
                .top(px(4.))
                .right(px(4.))
                .size(px(8.))
                .rounded_full()
                .border_1()
                .border_color(p.surface)
                .bg(p.accent_fill),
        )
    });

    // Repositories, Starred, Explore and the pinned repos share one button.
    let repos_selected =
        active.is_some_and(|a| matches!(a, ViewRef::Repos | ViewRef::Repo { .. } | ViewRef::Starred | ViewRef::Explore));
    let repos = slot(
        repos_selected,
        view_button("nav-repos-menu", &ViewRef::Repos, "Repositories".into(), repos_selected)
            .dropdown_menu(repos_menu(ws, pinned))
            .into_any_element(),
    );
    let expand = {
        let ws = ws.clone();
        button("nav-expand", IconName::PanelLeftOpen, "Expand sidebar (Ctrl+B)".into())
            .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.toggle_sidebar(window, cx)))
    };
    let theme_icon = if p.dark { IconName::Moon } else { IconName::Sun };
    let theme_button = button("nav-theme", theme_icon, "Theme".into()).dropdown_menu(theme_menu(ws));

    let account = login.map(|login| {
        let style = ButtonCustomVariant::new(cx).color(p.surface.opacity(0.)).foreground(p.text).hover(p.raised).active(p.raised);
        Button::new("nav-account")
            .custom(style)
            .with_size(px(RAIL_BUTTON))
            .rounded(RADIUS)
            .mt(px(4.))
            .child(avatar(login, 26., p.avatar(login)))
            .tooltip(format!("Signed in as {login}"))
            .dropdown_menu(account_menu(ws, login))
    });

    let pulls = ViewRef::Pulls { repo_id: None };
    let draft_total: usize = draft_prs.iter().map(|(_, n)| *n).sum();
    let pulls_tip: SharedString = match draft_total {
        0 => pulls.title(),
        1 => format!("{} (1 unsent draft)", pulls.title()).into(),
        n => format!("{} ({n} unsent drafts)", pulls.title()).into(),
    };
    let pulls_nav = nav("nav-pulls", pulls, pulls_tip).when(draft_total > 0, |d| {
        d.child(
            div()
                .id("nav-pulls-drafts")
                .absolute()
                .top(px(4.))
                .right(px(4.))
                .size(px(8.))
                .rounded_full()
                .border_1()
                .border_color(p.surface)
                .bg(p.pending.fg),
        )
    });
    let issues = ViewRef::Issues { repo_id: None };
    let search = ViewRef::Search { q: String::new() };
    v_flex()
        .id("rail")
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .pt(px(8.))
        .pb(px(10.))
        .bg(p.surface)
        .child(home)
        .child(inbox)
        .child(pulls_nav)
        .child(nav("nav-issues", issues.clone(), issues.title()))
        .child(nav("nav-reviews", ViewRef::Reviews, ViewRef::Reviews.title()))
        .child(div().w(px(16.)).h(px(1.)).my(px(6.)).bg(p.border))
        .child(repos)
        .child(nav("nav-search", search.clone(), search.title()))
        .child(div().flex_1())
        .child(expand)
        .child(theme_button)
        .children(account)
}

/// The account menu (sidebar and rail): who is signed in, and Sign out. A
/// kit menu, so it closes on an outside click and on Esc.
pub fn account_menu(
    ws: &Entity<Workspace>,
    login: &str,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let ws = ws.clone();
    let title = format!("Signed in as {login}");
    move |menu, _, cx| {
        let menu = menu.label(title.clone());
        if ws.read(cx).auth(cx).is_some_and(|a| a.env_override) {
            return menu.label("Set by FORKLINE_GITHUB_TOKEN. Unset it to sign out.");
        }
        let ws = ws.clone();
        menu.separator()
            .item(PopupMenuItem::new("Sign out").on_click(move |_, _, cx| ws.update(cx, |ws, cx| ws.sign_out(cx))))
    }
}

/// The rail's repositories menu: Repositories, Starred and Explore, then
/// each pinned repo and the "Colour" submenu. Also built by `--open-menu`
/// (see `menu_preview.rs`).
pub fn repos_menu(
    ws: &Entity<Workspace>,
    pinned: &[RepoSummary],
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    // (owner/name, counts, id)
    let entries: Vec<(String, String, i64)> = pinned
        .iter()
        .map(|r| (format!("{}/{}", r.owner, r.name), format!("{} · {}", r.open_prs, r.open_issues), r.id))
        .collect();
    let ws_for_menu = ws.clone();
    move |mut menu, window, cx| {
        for view_ref in [ViewRef::Repos, ViewRef::Starred, ViewRef::Explore] {
            let ws = ws_for_menu.clone();
            let item = PopupMenuItem::new(view_ref.title()).icon(view_ref.icon());
            menu = menu.item(item.on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.go_to(view_ref.clone(), window, cx))));
        }
        menu = menu.separator().label("Pinned");
        if entries.is_empty() {
            return menu.item(PopupMenuItem::new("No pinned repositories").disabled(true));
        }
        for (name, counts, repo_id) in &entries {
            let ws = ws_for_menu.clone();
            let repo_id = *repo_id;
            let (name, counts) = (name.clone(), counts.clone());
            menu = menu.item(
                PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(crate::repo_color::dot(&name, cx))
                        .child(name.clone())
                        .child(div().text_color(cx.palette().text_muted).child(counts.clone()))
                })
                .on_click(move |_, window, cx| {
                    ws.update(cx, |ws, cx| ws.open(ViewRef::Repo { repo_id }, window, cx));
                }),
            );
        }
        let repos = entries.iter().map(|(name, _, id)| (name.clone(), *id)).collect();
        menu.separator().submenu("Colour", window, cx, colour_menu(ws_for_menu.clone(), repos))
    }
}

/// The pinned menu's "Colour" submenu: one submenu of colours per repo
/// (`owner/name`, id).
pub fn colour_menu(
    ws: Entity<Workspace>,
    repos: Vec<(String, i64)>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    // Read when the menu opens: the workspace may be drawing when it is built.
    move |mut menu, window, cx| {
        let store = ws.read(cx).store().clone();
        for (name, repo_id) in &repos {
            let (name, repo_id, store) = (name.clone(), *repo_id, store.clone());
            menu = menu.submenu(name.clone(), window, cx, move |menu, _, cx| {
                crate::repo_color::menu_items(menu, &store, repo_id, &name, cx)
            });
        }
        menu
    }
}

/// The theme menu: System / Light / Dark (the saved mode checked), then
/// "Appearance…" and "Settings".
pub fn theme_menu(ws: &Entity<Workspace>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let ws_theme = ws.clone();
    move |menu, _, cx| {
        let mode = cx.try_global::<Choices>().and_then(|c| c.mode);
        let item = |label: &'static str, pick: Option<ThemeMode>| {
            let ws = ws_theme.clone();
            PopupMenuItem::new(label)
                .checked(mode == pick)
                .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.set_mode(pick, window, cx)))
        };
        let (ws, ws_settings) = (ws_theme.clone(), ws_theme.clone());
        menu.item(item("System", None))
            .item(item("Light", Some(ThemeMode::Light)))
            .item(item("Dark", Some(ThemeMode::Dark)))
            .separator()
            .item(
                PopupMenuItem::new("Appearance…")
                    .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.open_appearance(window, cx))),
            )
            .item(
                PopupMenuItem::new("Settings")
                    .on_click(move |_, window, cx| ws_settings.update(cx, |ws, cx| ws.go_to(ViewRef::Settings, window, cx))),
            )
    }
}
