//! The client-drawn title bar (the kit's `TitleBar`): the logo, the app
//! name, the command field (opens the `Ctrl+K` palette) and the kit's window
//! buttons. The window must use `TitleBar::window_options` (`main.rs`).
//!
//! On Windows the empty bar is a caption area (drag, double-click to
//! maximise, Snap); the command field occludes it, so it takes clicks.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, TitleBar, h_flex};
use gpui_kit::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px, svg,
};

use crate::theme::{ActivePalette as _, RADIUS, TITLE_BAR_HEIGHT, TextScale as _, scaled};
use crate::workspace::{GoBack, GoForward, OpenPalette, OpenRecents};

/// Back/forward navigation state shown in the title bar.
pub struct NavState {
    pub can_back: bool,
    pub can_forward: bool,
    pub back_label: Option<SharedString>,
    pub forward_label: Option<SharedString>,
}

pub fn render(nav: NavState, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    // The two-colour logo as two one-colour layers, so it follows the theme.
    let logo = div()
        .relative()
        .size(px(18.))
        .flex_none()
        .child(svg().path("logo/stem.svg").absolute().size_full().text_color(p.text_strong))
        .child(svg().path("logo/branch.svg").absolute().size_full().text_color(p.accent));
    let nav_btn_style = |enabled: bool| {
        let fg = if enabled { p.text_muted } else { p.text_faint.opacity(0.45) };
        ButtonCustomVariant::new(cx)
            .color(p.surface)
            .foreground(fg)
            .hover(if enabled { p.raised } else { p.surface })
            .active(if enabled { p.raised } else { p.surface })
    };
    let back_tip = match &nav.back_label {
        Some(label) => format!("Back to {label} (Alt+Left)"),
        None => "Back (Alt+Left)".to_owned(),
    };
    let forward_tip = match &nav.forward_label {
        Some(label) => format!("Forward to {label} (Alt+Right)"),
        None => "Forward (Alt+Right)".to_owned(),
    };
    let nav_buttons = h_flex()
        .occlude()
        .flex_none()
        .ml(px(6.))
        .gap(px(2.))
        .items_center()
        .child(
            Button::new("titlebar-back")
                .custom(nav_btn_style(nav.can_back))
                .size(px(24.))
                .p_0()
                .justify_center()
                .disabled(!nav.can_back)
                .icon(Icon::new(IconName::ArrowLeft).with_size(px(14.)))
                .tooltip(back_tip)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(GoBack), cx)),
        )
        .child(
            Button::new("titlebar-forward")
                .custom(nav_btn_style(nav.can_forward))
                .size(px(24.))
                .p_0()
                .justify_center()
                .disabled(!nav.can_forward)
                .icon(Icon::new(IconName::ArrowRight).with_size(px(14.)))
                .tooltip(forward_tip)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(GoForward), cx)),
        );
    let name = h_flex()
        .flex_1()
        .flex_basis(px(0.))
        .min_w_0()
        .gap(px(8.))
        .items_center()
        .child(logo)
        .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong).child("Forkline"))
        .child(nav_buttons);
    let command = h_flex()
        .id("titlebar-command")
        .test_support()
        .occlude()
        .flex_shrink_1()
        .w(px(360.))
        .min_w(px(160.))
        .h(scaled(28.))
        .px(px(10.))
        .gap(px(8.))
        .items_center()
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border)
        .text_small()
        .text_color(p.text_muted)
        .cursor_pointer()
        .child(Icon::new(IconName::Search).with_size(px(14.)))
        .child(div().flex_1().min_w_0().truncate().child("Search or run a command"))
        .child("Ctrl K")
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenPalette), cx));
    let command = crate::motion::hover_bg(command, p.control, Some(p.raised));
    let recent_btn = h_flex()
        .id("titlebar-recents")
        .test_support()
        .occlude()
        .h(scaled(26.))
        .px(px(8.))
        .gap(px(5.))
        .items_center()
        .rounded(RADIUS)
        .text_small()
        .text_color(p.text_muted)
        .cursor_pointer()
        .child(Icon::new(IconName::Clock).with_size(px(13.)))
        .child(div().min_w_0().truncate().child("Recent"))
        .tooltip(|window, cx| {
            gpui_kit::component::tooltip::Tooltip::new("Recent items (Ctrl+Tab)").build(window, cx)
        })
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenRecents), cx));
    let right = h_flex()
        .flex_1()
        .flex_basis(px(0.))
        .min_w(px(8.))
        .justify_end()
        .items_center()
        .pr(px(8.))
        .child(crate::motion::hover_bg(recent_btn, p.surface, Some(p.raised)));
    TitleBar::new()
        .h(scaled(TITLE_BAR_HEIGHT))
        .pl(px(14.))
        .bg(p.surface)
        .border_color(p.border)
        .text_body()
        .child(name)
        .child(command)
        // Balances the name, so the field sits in the middle.
        .child(right)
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
