//! The file list of the Files tab.

use gpui_kit::assets::IconName;
use gpui_kit::component::diff::DiffFileStatus;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use super::FilesTab;
use crate::motion::hover_bg;
use crate::theme::{ActivePalette as _, RADIUS, RADIUS_SHEET, TextScale as _, scaled};

const FILE_LIST_WIDTH: f32 = 220.;

impl FilesTab {
    pub(super) fn file_list(&self, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.palette();
        let viewed = self.files.iter().filter(|f| self.viewed.contains(f.path())).count();
        let rows = self.files.iter().enumerate().map(|(ix, file)| {
            let is_viewed = self.viewed.contains(file.path());
            let (letter, color) = match file.status() {
                DiffFileStatus::Added => ("A", theme.open.fg),
                DiffFileStatus::Deleted => ("D", theme.closed.fg),
                DiffFileStatus::Renamed | DiffFileStatus::Copied => ("R", theme.accent_text),
                _ => ("M", theme.pending.fg),
            };
            let name = file.path().rsplit('/').next().unwrap_or(file.path()).to_owned();
            h_flex()
                .id(("files-row", ix))
                .h(scaled(26.))
                .px(px(8.))
                .gap(px(6.))
                .items_center()
                .rounded(RADIUS)
                .text_small()
                .font_family(cx.theme().mono_font_family.clone())
                .when(self.current == Some(ix), |d| d.text_color(theme.text))
                .when(is_viewed, |d| d.text_color(theme.text_muted))
                .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
                .map(|d| hover_bg(d, if self.current == Some(ix) { theme.selected } else { theme.hover.opacity(0.) }, Some(theme.hover)))
                .child(div().w(px(12.)).flex_none().text_color(color).child(letter))
                .child(
                    div()
                        .w(px(12.))
                        .flex_none()
                        .when(is_viewed, |d| d.child(Icon::new(IconName::Check).with_size(px(12.)).text_color(theme.open.fg))),
                )
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().flex_none().text_color(theme.open.fg).child(format!("+{}", file.additions())))
        });
        v_flex()
            .id("files-list")
            .w(px(FILE_LIST_WIDTH))
            .flex_none()
            .h_full()
            .p(px(6.))
            .gap(px(1.))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.surface)
            // The corner of the sheet, inside its border.
            .rounded_bl(RADIUS_SHEET - px(1.))
            .child(
                div()
                    .px(px(4.))
                    .pb(px(4.))
                    .text_small()
                    .text_color(theme.text_muted)
                    .child(format!("Files \u{b7} {viewed} of {} viewed", self.files.len())),
            )
            .children(rows)
            .into_any_element()
    }
}
