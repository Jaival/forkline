//! Short text for numbers shown in the UI.

/// A duration in seconds as "12 s", "2 min", "3 h", "4 d", "3 wk" or "2 y".
/// Negative durations (clock skew) read as "0 s".
pub fn ago(secs: i64) -> String {
    match secs.max(0) {
        s @ ..60 => format!("{s} s"),
        s @ ..3_600 => format!("{} min", s / 60),
        s @ ..86_400 => format!("{} h", s / 3_600),
        s @ ..604_800 => format!("{} d", s / 86_400),
        s @ ..31_536_000 => format!("{} wk", s / 604_800),
        s => format!("{} y", s / 31_536_000),
    }
}

/// A badge count, capped at "99+".
pub fn count(n: u32) -> String {
    if n > 99 { "99+".to_owned() } else { n.to_string() }
}

#[cfg(test)]
mod tests {
    use super::{ago, count};

    #[test]
    fn ago_steps() {
        assert_eq!(ago(-3), "0 s");
        assert_eq!(ago(12), "12 s");
        assert_eq!(ago(59), "59 s");
        assert_eq!(ago(125), "2 min");
        assert_eq!(ago(7_200), "2 h");
        assert_eq!(ago(3 * 86_400), "3 d");
        assert_eq!(ago(3 * 604_800), "3 wk");
        assert_eq!(ago(2 * 31_536_000), "2 y");
    }

    #[test]
    fn count_caps() {
        assert_eq!(count(7), "7");
        assert_eq!(count(99), "99");
        assert_eq!(count(100), "99+");
    }
}
