//! The icon rail: the collapsed sidebar (`sidebar.rs`, Ctrl+B). Navigation,
//! one menu for repositories (with the pinned ones), the theme menu and the
//! account avatar (`account_block.rs`).

use fl_types::RepoSummary;
use fl_ui::avatar;
use gpui_kit::component::button::{ButtonCustomVariant, ButtonVariants as _};
use crate::motion::DropdownMenu as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Selectable as _, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};

use crate::accounts::{AccountItem, Accounts};
use crate::parts::{self, DOT, frame_button};
use crate::sidebar::{Nav, theme_button};
use crate::theme::{ActivePalette as _, Choices, RAIL_BUTTON, RAIL_WIDTH, TextScale as _};
use crate::view_ref::ViewRef;
use crate::workspace::Workspace;

pub fn render(nav: &Nav, cx: &App) -> impl IntoElement + use<> {
    let Nav { ws, active, inbox_unread, pinned, draft_prs, account } = *nav;
    let p = cx.palette();
    // A view's icon draws in the logo's two colours while selected.
    let button = |id: &'static str, view_ref: &ViewRef, tip: SharedString, selected: bool| {
        let icon = crate::icons::nav(view_ref, 16., selected, p.text_muted, p);
        let button = frame_button(id, cx).size(px(RAIL_BUTTON)).tooltip(tip).child(icon);
        // The kit draws a custom button's `active` colour while it is selected.
        button.when(selected, |b| b.custom(ButtonCustomVariant::new(cx).active(p.selected)).selected(true))
    };
    let nav = |id: &'static str, view_ref: ViewRef, tip: SharedString| {
        let ws = ws.clone();
        // A filtered Pulls tab or a Search tab with a query still lights its button.
        let button = button(id, &view_ref, tip, active.same_kind(&view_ref))
            .on_click(move |_, window, cx| ws.update(cx, |ws, cx| ws.go_to(view_ref.clone(), window, cx)));
        div().relative().child(button)
    };
    // Off the icon's corner, clear of the icon's own dot.
    let dot = |id: &'static str, color: Hsla| parts::dot(DOT, color).id(id).absolute().top(px(5.)).right(px(5.));

    // Unread Inbox: a dot; the count is in the tooltip.
    let inbox_tip = match inbox_unread {
        0 => ViewRef::Inbox.title(),
        n => format!("{} ({n} unread)", ViewRef::Inbox.title()).into(),
    };
    let inbox = nav("nav-inbox", ViewRef::Inbox, inbox_tip)
        .when(inbox_unread > 0, |d| d.child(dot("nav-inbox-count", p.accent_fill)));

    let pulls = ViewRef::Pulls { repo_id: None };
    let draft_total: usize = draft_prs.iter().map(|(_, n)| *n).sum();
    let pulls_tip: SharedString = match draft_total {
        0 => pulls.title(),
        1 => format!("{} (1 unsent draft)", pulls.title()).into(),
        n => format!("{} ({n} unsent drafts)", pulls.title()).into(),
    };
    let pulls = nav("nav-pulls", pulls, pulls_tip)
        .when(draft_total > 0, |d| d.child(dot("nav-pulls-drafts", p.pending.fg)));

    // Repositories, Starred, Explore and the pinned repos share one button.
    let repos_selected =
        matches!(active, ViewRef::Repos | ViewRef::Repo { .. } | ViewRef::Starred | ViewRef::Explore);
    let repos = button("nav-repos-menu", &ViewRef::Repos, "Repositories".into(), repos_selected).dropdown_menu(repos_menu(ws, pinned));

    let issues = ViewRef::Issues { repo_id: None };
    let search = ViewRef::Search { q: String::new() };
    v_flex()
        .id("rail")
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_none()
        .items_center()
        .pt(px(6.))
        .pb(px(12.))
        .child(nav("nav-home", ViewRef::Home, ViewRef::Home.title()))
        .child(inbox)
        .child(pulls)
        .child(nav("nav-issues", issues.clone(), issues.title()))
        .child(nav("nav-reviews", ViewRef::Reviews, ViewRef::Reviews.title()))
        .child(div().h(px(14.)))
        .child(repos)
        .child(nav("nav-search", search.clone(), search.title()))
        .child(div().flex_1())
        .child(theme_button(ws, cx))
        .child(div().pt(px(8.)).child(account.clone()))
}

/// The account menu (sidebar and rail): every known account with its unread
/// count (the active one checked), then "Add account…", "Sign out",
/// "Remove account…" and "Activity" with the state of sync. A kit menu, so it closes on an outside click and on
/// Esc.
pub fn account_menu(
    ws: &Entity<Workspace>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let ws = ws.clone();
    move |mut menu, _, cx| {
        let (store, auth) = {
            let w = ws.read(cx);
            (w.store().clone(), w.auth(cx).cloned())
        };
        let mut accounts = Accounts::list(&store, cx);
        // Unclaimed database signed in with a token (e.g. a test seed): still
        // show the current row.
        if accounts.is_empty()
            && let Some(a) = auth.as_ref().filter(|a| a.signed_in)
        {
            let unread = store.read(cx).db().read(fl_db::queries::inbox::unread_count).ok();
            accounts.push(AccountItem {
                id: 0,
                login: a.login.clone().unwrap_or_else(|| "?".to_owned()),
                active: true,
                signed_out: false,
                unread,
            });
        }
        menu = menu.min_w(px(210.));
        let active_signed_in = accounts.iter().find(|a| a.active).is_some_and(|a| !a.signed_out);
        let signed_in = auth.as_ref().map_or(active_signed_in, |a| a.signed_in);
        // Not after the only account was removed: the empty one has no user.
        let removable = accounts.iter().any(|a| a.active) && Accounts::can_remove(cx);
        for acct in accounts {
            let login = acct.login;
            let unread = acct.unread;
            let row_signed_out = acct.signed_out || (acct.active && !signed_in);
            let active = acct.active;
            let account_id = acct.id;
            let ws = ws.clone();
            let mut item = PopupMenuItem::element(move |_, cx| {
                let p = cx.palette();
                let right = if row_signed_out {
                    Some(div().text_small().text_color(p.text_muted).child("Signed out"))
                } else {
                    unread.filter(|&n| n > 0).map(|n| {
                        div()
                            .text_small()
                            .text_color(if active { p.accent_text } else { p.text_muted })
                            .child(crate::text::count(n))
                    })
                };
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .items_center()
                    .child(avatar(&login, 20., p.avatar(&login)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(row_signed_out, |d| d.text_color(p.text_muted))
                            .child(login.clone()),
                    )
                    .children(right)
            })
            .checked(active);
            if !active {
                item = item.on_click(move |_, window, cx| {
                    ws.update(cx, |ws, cx| ws.switch_to_account(account_id, window, cx));
                });
            }
            menu = menu.item(item);
        }
        let state: SharedString = ws.read(cx).sync_watch().read(cx).state(cx).line().into();
        let ws_activity = ws.clone();
        let activity = PopupMenuItem::element(move |_, cx| {
            let state = div().text_small().text_color(cx.palette().text_muted).child(state.clone());
            h_flex().flex_1().min_w_0().gap(px(8.)).items_center().child(div().flex_1().child("Activity")).child(state)
        })
        .on_click(move |_, window, cx| ws_activity.update(cx, |ws, cx| ws.open_activity(window, cx)));
        if auth.as_ref().is_some_and(|a| a.env_override) {
            return menu.separator().label("Set by FORKLINE_GITHUB_TOKEN. Unset it to sign out.").separator().item(activity);
        }
        let ws_add = ws.clone();
        menu = menu.separator().item(
            PopupMenuItem::new("Add account…")
                .on_click(move |_, window, cx| ws_add.update(cx, |ws, cx| ws.open_add_account(window, cx))),
        );
        if signed_in {
            let ws_out = ws.clone();
            menu = menu.item(
                PopupMenuItem::new("Sign out")
                    .on_click(move |_, _, cx| ws_out.update(cx, |ws, cx| ws.sign_out(cx))),
            );
        }
        if removable {
            let ws_remove = ws.clone();
            menu = menu.item(
                PopupMenuItem::new("Remove account…")
                    .on_click(move |_, window, cx| ws_remove.update(cx, |ws, cx| ws.remove_account(window, cx))),
            );
        }
        menu.separator().item(activity)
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
