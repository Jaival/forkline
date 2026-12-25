//! Short text for numbers shown in the UI.

use chrono::TimeZone as _;
use fl_types::Timestamp;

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

/// The time of day at `at`, as "14:20".
pub fn clock(at: Timestamp) -> String {
    chrono::Local.timestamp_opt(at, 0).single().map_or_else(|| "later".to_owned(), |t| t.format("%H:%M").to_string())
}

/// A badge count, capped at "99+".
pub fn count(n: u32) -> String {
    if n > 99 { "99+".to_owned() } else { n.to_string() }
}

/// A number with a comma between its thousands: "1,284".
pub fn grouped(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{ago, count, grouped};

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

    #[test]
    fn thousands_get_a_comma() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_284), "1,284");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
