//! The file list of the Files tab: every changed file on one line, with what
//! is viewed, what is on show and where the open comments are.
//!
//! The files keep the order of the patch, so a folder's files stand together;
//! the folder is beside each name, and there are no folder rows.

use fl_types::ReviewThread;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{DiffFile, DiffFileStatus};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px, uniform_list,
};

use super::FilesTab;
use crate::motion::hover_bg;
use crate::parts::{DOT, branch_end, dot};
use crate::theme::{ActivePalette as _, Palette, RADIUS_LG, ROW_INSET, ROW_PADDING, STEM_LINE, TextScale as _, scaled};
use crate::views::reading::ToggleDiff;
use crate::views::rows;

const FILE_ROW: f32 = 34.;
/// The centres of the line and of the dot on the file on show, from the row's
/// left edge, and where the name starts.
const STEM: f32 = ROW_PADDING + 8.;
const DOT_CENTER: f32 = STEM + 12.;
const NAME_LEFT: f32 = 42.;

impl FilesTab {
    /// `back`: where the button above the list goes. `fill`: what the list
    /// lies on, for the marks to stand clear of the line.
    pub(in crate::views) fn file_list(&self, back: impl Into<SharedString>, fill: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let viewed = self.files.iter().filter(|f| self.viewed.contains(f.path())).count();
        let back = Button::new("files-back")
            .small()
            .ghost()
            .icon(Icon::new(IconName::ArrowLeft).with_size(px(14.)))
            .label(back)
            .text_color(p.text_muted)
            .tooltip("Back (D or Esc)")
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleDiff), cx));
        let header = rows::header("Files", self.file_count().map(|n| n as u32), cx).child(div().flex_1()).when(viewed > 0, |d| {
            d.child(
                div().flex_none().pt(px(4.)).text_secondary().text_color(p.text_muted).child(format!("{viewed} viewed")),
            )
        });
        let list = uniform_list(
            "files-list",
            self.files.len(),
            cx.processor(move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.file_row(ix, fill, cx)).collect::<Vec<_>>()
            }),
        )
        .size_full()
        .px(px(ROW_INSET))
        .track_scroll(&self.list_scroll);
        v_flex()
            .size_full()
            .child(h_flex().flex_none().pt(px(4.)).pl(px(ROW_INSET + 2.)).child(back))
            .child(header)
            .child(div().relative().flex_1().min_h_0().child(list).vertical_scrollbar(&self.list_scroll))
            .into_any_element()
    }

    fn file_row(&self, ix: usize, fill: Hsla, cx: &Context<Self>) -> AnyElement {
        let p = cx.palette();
        let file = &self.files[ix];
        let path = file.path().clone();
        let viewed = self.viewed.contains(&path);
        let current = self.current == Some(ix);
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let open: Vec<&ReviewThread> = self.threads.iter().filter(|t| !t.is_resolved && *t.path == *path).collect();
        let row = h_flex()
            .id(("files-row", ix))
            .test_support()
            .relative()
            .w_full()
            .h(scaled(FILE_ROW))
            .pl(px(NAME_LEFT))
            .pr(px(ROW_PADDING))
            .gap(px(8.))
            .rounded(RADIUS_LG)
            .text_small()
            .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
            .child(stem(ix > 0, ix + 1 < self.files.len(), p))
            .children(mark(viewed, current, self.files.len() == 1, fill, p))
            .child(
                div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .text_body()
                    .map(|d| if viewed { d.text_color(p.text_read) } else { d.font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong) })
                    .child(name.to_owned()),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(p.text_faint).child(folder.to_owned()))
            .when_some(open.first(), |d, first| {
                let id = first.id;
                d.child(
                    h_flex()
                        .id(("files-comments", ix))
                        .test_support()
                        .flex_none()
                        .gap(px(5.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.pending.fg)
                        .child(dot(DOT, p.pending.fg))
                        .child(open.len().to_string())
                        .tooltip(|window, cx| Tooltip::new("Open comments: go to the first").build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.show_thread(id, cx);
                        })),
                )
            })
            .children(status(file, p))
            .child(counts(file, p))
            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx));
        let (rest, hover) = if current { (p.selected, None) } else { (p.hover.opacity(0.), Some(p.hover)) };
        hover_bg(row, rest, hover).into_any_element()
    }
}

/// The line from the file above to the file below.
fn stem(up: bool, down: bool, p: &Palette) -> Div {
    div()
        .absolute()
        .left(px(STEM - STEM_LINE / 2.))
        .w(px(STEM_LINE))
        .bg(p.stem)
        // One pixel into the row above: a row can end on part of a pixel.
        .map(|d| if up { d.top(px(-1.)) } else { d.top_1_2() })
        .map(|d| if down { d.bottom_0() } else { d.bottom_1_2() })
}

/// On the line: a tick (viewed) or a ring (not yet); off it, on a branch, the
/// dot of the file on show. The `only` file has no line to branch off.
fn mark(viewed: bool, current: bool, only: bool, fill: Hsla, p: &Palette) -> Vec<Div> {
    if current {
        return branch_end(STEM, DOT_CENTER, scaled(FILE_ROW / 2.), p.accent).into_iter().skip(usize::from(only)).collect();
    }
    const CLEAR: f32 = 16.;
    let hole = h_flex()
        .absolute()
        .left(px(STEM - CLEAR / 2.))
        .top_1_2()
        .mt(px(-CLEAR / 2.))
        .size(px(CLEAR))
        .justify_center()
        .rounded_full()
        .bg(fill);
    vec![if viewed {
        hole.child(Icon::new(IconName::Check).with_size(px(13.)).text_color(p.text_muted))
    } else {
        hole.child(ring(8., p))
    }]
}

/// Not viewed yet.
pub(super) fn ring(size: f32, p: &Palette) -> Div {
    div().size(px(size)).flex_none().rounded_full().border_1().border_color(p.text_muted)
}

/// What happened to the file, if its text did not only change.
pub(super) fn status(file: &DiffFile, p: &Palette) -> Option<Div> {
    let (text, color) = match file.status() {
        DiffFileStatus::Added => ("New", p.added),
        DiffFileStatus::Deleted => ("Deleted", p.removed),
        DiffFileStatus::Renamed => ("Renamed", p.text_muted),
        DiffFileStatus::Copied => ("Copied", p.text_muted),
        _ => return None,
    };
    Some(div().flex_none().text_small().text_color(color).child(text))
}

/// Lines added and removed.
pub(super) fn counts(file: &DiffFile, p: &Palette) -> Div {
    let (added, removed) = (file.additions(), file.deletions());
    h_flex()
        .flex_none()
        .gap(px(5.))
        .text_small()
        .when(added > 0, |d| d.child(div().text_color(p.added).child(format!("+{added}"))))
        .when(removed > 0, |d| d.child(div().text_color(p.removed).child(format!("\u{2212}{removed}"))))
}
