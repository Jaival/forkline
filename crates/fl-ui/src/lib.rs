//! Widgets, motion, the type scale and colour maths for a GPUI app. Nothing
//! here knows Forkline.
//!
//! Colours come from the gpui-component theme ([`gpui_kit::component::Theme`])
//! or from the caller, so a widget fits whatever palette the app writes there.
//! The text styles in [`scale`] need that theme's `font_size` to be
//! [`scale::TEXT_BODY`] (times the user's font size setting).

mod avatar;
pub mod color;
pub mod motion;
pub mod scale;
mod smooth_scroll;
mod toast;

pub use avatar::{avatar, initials};
pub use smooth_scroll::SmoothWheel;
pub use toast::Toast;

#[cfg(test)]
mod tests;
