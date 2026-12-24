//! What stands above the lines: the diff's buttons in the pane's header, and
//! the header of each file.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{DiffFile, DiffMode};
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    Window, div, px,
};

use super::FilesTab;
use super::list::{counts, ring, status};
use crate::theme::{ActivePalette as _, TextScale as _, scaled};

/// Height of a file's header, and of a collapsed file's.
const FILE_HEADER: f32 = 32.;
const FILE_HEADER_SHUT: f32 = 26.;
/// What the kit's header puts beside its content (padding, the collapse button
/// and the gap after it), in rems.
const HEADER_SHELL: f32 = 2.5;

impl FilesTab {
    /// The diff's buttons in the pane's header. `narrow`: no list beside the
    /// diff, so a button opens it.
    pub(in crate::views::reading) fn tools(&self, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let Some(diff) = &self.diff else { return div().into_any_element() };
        let muted = cx.palette().text_muted;
        let button = |id: &'static str, icon: IconName| {
            Button::new(id).small().ghost().icon(Icon::new(icon).with_size(px(15.))).text_color(muted)
        };
        let diff = diff.read(cx);
        let split = diff.mode() == DiffMode::Split;
        h_flex()
            .gap(px(2.))
            .when(diff.selected_lines().is_some(), |d| {
                d.child(
                    button("files-comment", IconName::MessageSquare)
                        .tooltip("Comment on the selected lines")
                        .on_click(cx.listener(|this, _, window, cx| this.comment_on_selection(window, cx))),
                )
            })
            .when(narrow, |d| {
                d.child(
                    button("files-list-open", IconName::PanelLeft)
                        .selected(self.list_open)
                        .tooltip("Files")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.list_open = !this.list_open;
                            cx.notify();
                        })),
                )
            })
            .child(
                button("files-mode", IconName::Columns2)
                    .selected(split)
                    .tooltip(if split { "Unified" } else { "Side by side" })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mode(cx))),
            )
            .into_any_element()
    }
}

/// The header of `file` in the diff: folder and name, what happened to it,
/// and its Viewed mark. The kit's rows are as wide as the longest line, so the
/// header takes the width of the pane itself: the mark stays in sight.
pub(super) fn file_header(tab: &Entity<FilesTab>, file: &DiffFile, window: &Window, cx: &App) -> AnyElement {
    let p = cx.palette();
    let this = tab.read(cx);
    let path = file.path().clone();
    let viewed = this.viewed.contains(&path);
    let current = this.current.and_then(|ix| this.files.get(ix)).is_some_and(|f| *f.path() == path);
    let shut = this.diff.as_ref().is_some_and(|d| d.read(cx).is_file_collapsed(&path));
    let (folder, name) = match path.rfind('/') {
        Some(slash) => path.split_at(slash + 1),
        None => ("", path.as_ref()),
    };
    let from = file.original_path().filter(|old| file.modified_path().is_some_and(|new| new != *old));
    let mark = Button::new(SharedString::from(format!("files-viewed-{path}")))
        .xsmall()
        .ghost()
        .text_color(p.text_muted)
        .child(
            h_flex()
                .gap(px(6.))
                .map(|d| {
                    if viewed {
                        d.child(Icon::new(IconName::Check).with_size(px(14.)))
                    } else {
                        d.child(h_flex().size(px(14.)).justify_center().child(ring(12., p)))
                    }
                })
                .child("Viewed")
                .when(current, |d| d.child(div().text_color(p.text_faint).child("V"))),
        )
        .on_click({
            let (tab, path) = (tab.clone(), path.clone());
            move |_, _, cx| tab.update(cx, |this, cx| this.set_viewed(path.clone(), !viewed, cx))
        });
    h_flex()
        .w(window.content_mask().bounds.size.width - window.rem_size() * HEADER_SHELL)
        .h(scaled(if shut { FILE_HEADER_SHUT } else { FILE_HEADER }))
        .gap(px(8.))
        .text_secondary()
        .text_color(p.text_muted)
        .children(from.map(|old| div().min_w_0().truncate().child(format!("{old} \u{2192}"))))
        .child(
            h_flex()
                .min_w_0()
                .child(div().min_w_0().truncate().child(folder.to_owned()))
                .child(
                    div()
                        .flex_none()
                        .map(|d| {
                            if viewed {
                                d.text_color(p.text_read)
                            } else {
                                d.font_weight(FontWeight::SEMIBOLD).text_color(p.text_strong)
                            }
                        })
                        .child(name.to_owned()),
                ),
        )
        .children(status(file, p))
        .child(counts(file, p))
        .child(div().flex_1())
        .child(mark)
        .into_any_element()
}
