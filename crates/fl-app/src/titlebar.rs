//! The client-drawn title bar (the kit's `TitleBar`): the logo, the sidebar,
//! back, forward and recent-item buttons, the command field (opens the `Ctrl+K` palette) and the kit's window
//! buttons. The window must use `TitleBar::window_options` (`main.rs`).
//!
//! On Windows the empty bar is a caption area (drag, double-click to
//! maximise, Snap); the command field occludes it, so it takes clicks.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, TitleBar, h_flex};
use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px, svg,
};

use crate::parts::icon_button;
use crate::theme::{ActivePalette as _, RADIUS_MD, TITLE_BAR_HEIGHT, TextScale as _, scaled};
use crate::workspace::{GoBack, GoForward, OpenPalette, OpenRecents, ToggleSidebar};

/// Back/forward navigation state shown in the title bar.
pub struct NavState {
    pub can_back: bool,
    pub can_forward: bool,
    pub back_label: Option<SharedString>,
    pub forward_label: Option<SharedString>,
}

/// `sidebar`: the labelled sidebar shows (the button collapses it).
pub fn render(nav: NavState, sidebar: bool, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    // The two-colour logo as two one-colour layers, so it follows the theme.
    let logo = div()
        .relative()
        .size(px(20.))
        .mr(px(12.))
        .flex_none()
        .child(svg().path("logo/stem.svg").absolute().size_full().text_color(p.text_strong))
        .child(svg().path("logo/branch.svg").absolute().size_full().text_color(p.accent));
    let toggle = if sidebar {
        icon_button("nav-collapse", IconName::PanelLeftClose, "Collapse sidebar (Ctrl+B)", cx)
    } else {
        icon_button("nav-expand", IconName::PanelLeftOpen, "Expand sidebar (Ctrl+B)", cx)
    };
    let back_tip = match &nav.back_label {
        Some(label) => format!("Back to {label} (Alt+Left)"),
        None => "Back (Alt+Left)".to_owned(),
    };
    let forward_tip = match &nav.forward_label {
        Some(label) => format!("Forward to {label} (Alt+Right)"),
        None => "Forward (Alt+Right)".to_owned(),
    };
    let left = h_flex()
        .flex_1()
        .flex_basis(px(0.))
        .min_w_0()
        .items_center()
        .child(logo)
        .child(
            h_flex()
                .occlude()
                .flex_none()
                .gap(px(2.))
                .child(toggle.on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)))
                .child(
                    icon_button("titlebar-back", IconName::ArrowLeft, back_tip, cx)
                        .disabled(!nav.can_back)
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(GoBack), cx)),
                )
                .child(
                    icon_button("titlebar-forward", IconName::ArrowRight, forward_tip, cx)
                        .disabled(!nav.can_forward)
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(GoForward), cx)),
                )
                .child(
                    icon_button("titlebar-recents", IconName::Clock, "Recent items (Ctrl+Tab)", cx)
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenRecents), cx)),
                ),
        );
    let command = h_flex()
        .id("titlebar-command")
        .test_support()
        .occlude()
        .flex_shrink_1()
        .w(px(340.))
        .min_w(px(160.))
        .h(scaled(30.))
        .px(px(11.))
        .gap(px(8.))
        .items_center()
        .rounded(RADIUS_MD)
        .border_1()
        .border_color(p.edge)
        .text_secondary()
        .text_color(p.text_muted)
        .cursor_pointer()
        .child(Icon::new(IconName::Search).with_size(px(16.)))
        .child(div().flex_1().min_w_0().truncate().child("Search or run a command"))
        .child(div().text_small().text_color(p.text_faint).child("Ctrl K"))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenPalette), cx));
    TitleBar::new()
        .h(scaled(TITLE_BAR_HEIGHT))
        .pl(px(15.))
        .bg(p.surface)
        .border_b_0()
        .text_body()
        .child(left)
        .child(crate::motion::hover_bg(command, p.bg, Some(p.raised)))
        // Balances the left side, so the field sits in the middle.
        .child(div().flex_1().flex_basis(px(0.)).min_w(px(8.)))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};
    use gpui_kit::test::TestWindowExt as _;

    use crate::test_support::open;

    #[gpui_kit::test]
    fn the_command_field_opens_the_palette(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = open(cx, dir.path());
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("titlebar-command", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert!(ws.read(cx).palette().is_some()));
    }
}
