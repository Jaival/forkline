//! The shared base of full-window overlays and the look of their boxes.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Div, InteractiveElement as _, Stateful, Styled, div};

use crate::theme::{Palette, RADIUS_LG};

/// A full-window layer. While `live` (not closing) it takes the mouse.
/// Callers add behaviour: close on click, dim, layout.
pub fn backdrop(id: &'static str, live: bool) -> Stateful<Div> {
    div().id(id).absolute().top_0().left_0().size_full().when(live, |d| d.occlude())
}

pub trait DialogSurface: Styled + Sized {
    /// The corners, border, fill, text colour and shadow of a dialog box.
    fn dialog_surface(self, p: &Palette) -> Self {
        self.rounded(RADIUS_LG).border_1().border_color(p.edge).bg(p.raised).text_color(p.text).shadow(p.shadows())
    }
}

impl<E: Styled> DialogSurface for E {}
