//! The type scale and corner radii.

use gpui_kit::{Pixels, Rems, Styled, px, rems};

// Type scale (px at the default font size). Every text style also sets its
// line height, so a font with taller metrics cannot change a fixed row height.
// Views draw these through [`scaled`], so they follow the font size setting.
pub const TEXT_BODY: Pixels = px(13.5);
pub const TEXT_SECONDARY: Pixels = px(12.5);
pub const TEXT_SMALL: Pixels = px(12.);
pub const TEXT_LABEL: Pixels = px(11.5);
/// The title of a list or a settings page.
pub const TEXT_PANE_TITLE: Pixels = px(21.);
pub const TEXT_DIALOG_TITLE: Pixels = px(17.);
pub const TEXT_READING_TITLE: Pixels = px(23.);
pub const LINE_BODY: Pixels = px(20.);
pub const LINE_SECONDARY: Pixels = px(18.);
pub const LINE_SMALL: Pixels = px(16.);
pub const LINE_LABEL: Pixels = px(16.);
pub const LINE_PANE_TITLE: Pixels = px(28.);
pub const LINE_DIALOG_TITLE: Pixels = px(24.);
pub const LINE_READING_TITLE: Pixels = px(30.);
/// Code in the diff: the kit's row height is 1.6 x the code font size.
pub const TEXT_CODE: Pixels = px(12.5);
pub const LINE_CODE: Pixels = px(20.);

/// Every (size, line height) pair; an app's font tests can check that its
/// fonts' letters fit inside these line boxes.
pub const TEXT_STYLES: [(Pixels, Pixels); 8] = [
    (TEXT_BODY, LINE_BODY),
    (TEXT_SECONDARY, LINE_SECONDARY),
    (TEXT_SMALL, LINE_SMALL),
    (TEXT_LABEL, LINE_LABEL),
    (TEXT_PANE_TITLE, LINE_PANE_TITLE),
    (TEXT_DIALOG_TITLE, LINE_DIALOG_TITLE),
    (TEXT_READING_TITLE, LINE_READING_TITLE),
    (TEXT_CODE, LINE_CODE),
];

/// `v` px at the default font size, as a length that follows the font size
/// setting. The kit's rem is the body text size ([`TEXT_BODY`] at 100 %), so
/// this is `v / TEXT_BODY` rem. Use it for text and for the fixed heights of
/// rows that hold text.
pub fn scaled(v: f32) -> Rems {
    rems(v / f32::from(TEXT_BODY))
}

/// The type scale as styles: each sets a size and its line height, so a font
/// with taller metrics cannot change a row's height.
pub trait TextScale: Styled + Sized {
    fn text_body(self) -> Self {
        self.text_size(scaled(TEXT_BODY.into())).line_height(scaled(LINE_BODY.into()))
    }
    fn text_secondary(self) -> Self {
        self.text_size(scaled(TEXT_SECONDARY.into())).line_height(scaled(LINE_SECONDARY.into()))
    }
    fn text_small(self) -> Self {
        self.text_size(scaled(TEXT_SMALL.into())).line_height(scaled(LINE_SMALL.into()))
    }
    fn text_label(self) -> Self {
        self.text_size(scaled(TEXT_LABEL.into())).line_height(scaled(LINE_LABEL.into()))
    }
    fn text_pane_title(self) -> Self {
        self.text_size(scaled(TEXT_PANE_TITLE.into())).line_height(scaled(LINE_PANE_TITLE.into()))
    }
    fn text_dialog_title(self) -> Self {
        self.text_size(scaled(TEXT_DIALOG_TITLE.into())).line_height(scaled(LINE_DIALOG_TITLE.into()))
    }
    fn text_reading_title(self) -> Self {
        self.text_size(scaled(TEXT_READING_TITLE.into())).line_height(scaled(LINE_READING_TITLE.into()))
    }
}

impl<T: Styled> TextScale for T {}

// Corner radii.
/// Chips and key boxes.
pub const RADIUS_SM: Pixels = px(4.);
/// Buttons, inputs, cards.
pub const RADIUS: Pixels = px(6.);
/// Rows and icon buttons on the frame.
pub const RADIUS_MD: Pixels = px(8.);
/// Dialogs, floating boxes and list rows.
pub const RADIUS_LG: Pixels = px(10.);
/// The sheet on the frame.
pub const RADIUS_SHEET: Pixels = px(14.);
