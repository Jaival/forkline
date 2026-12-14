//! Avatars drawn from a login's initials.

use gpui_kit::{Div, FontWeight, Hsla, ParentElement as _, Styled as _, div, px};

/// A round avatar of `size` px: the login's initials in `fg` on `bg`.
pub fn avatar(login: &str, size: f32, (bg, fg): (Hsla, Hsla)) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px((size * 0.4).round().max(8.)))
        .line_height(px(size))
        .font_weight(if size < 20. { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
        .flex()
        .justify_center()
        .child(initials(login))
}

/// Up to two capitals from the words of a login (`lena-dev` -> `LD`).
pub fn initials(login: &str) -> String {
    let words = login.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| !w.is_empty());
    let mut out: String = words.filter_map(|w| w.chars().next()).take(2).collect();
    if out.is_empty() {
        out = login.chars().take(1).collect();
    }
    out.to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn initials_take_the_first_letter_of_each_word() {
        assert_eq!(initials("lena-dev"), "LD");
        assert_eq!(initials("jaival"), "J");
        assert_eq!(initials("zed-industries"), "ZI");
        assert_eq!(initials("a-b-c"), "AB");
        assert_eq!(initials("42"), "4");
        assert_eq!(initials(""), "");
    }
}
