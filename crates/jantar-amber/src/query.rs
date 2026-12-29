//! What the search form (Alt+F7) takes: sizes ("10 MB"), times ("2026-12-01", "7d") and
//! regular expressions, turned into what [`crate::ops::search`] compares with.

use regex::{Regex, RegexBuilder};

/// A size typed: a number with an optional unit (decimal as the panels show them, `KiB`
/// and such binary). `None` when it is not one.
pub fn size(text: &str) -> Option<u64> {
    let text = text.trim().replace(',', ".");
    let split = text
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ' ')
        .unwrap_or(text.len());
    let number: f64 = text[..split].replace(' ', "").parse().ok()?;
    let unit = text[split..].trim().to_lowercase();
    let (letter, base) = match unit.strip_suffix("ib") {
        Some(letter) => (letter, 1024.0_f64),
        None => (unit.strip_suffix('b').unwrap_or(&unit), 1000.0),
    };
    let power = match letter {
        "" if base < 1024.0 => 0,
        "k" => 1,
        "m" => 2,
        "g" => 3,
        "t" => 4,
        _ => return None,
    };
    Some((number * base.powi(power)).round() as u64)
}

/// A moment typed, in Unix seconds: `2026-12-01`, `2026-12-01 14:30`, or how long before
/// `now`: `3h`, `7d`, `2w`, `6m` (months), `1y`. With `end` a day alone is its last second.
pub fn moment(text: &str, end: bool, now: i64) -> Option<i64> {
    let text = text.trim();
    if let Some(unit) = text.chars().last().filter(char::is_ascii_alphabetic) {
        let n: i64 = text[..text.len() - 1].trim().parse().ok().filter(|n| *n >= 0)?;
        let seconds = match unit.to_ascii_lowercase() {
            'h' => 3600,
            'd' => 86_400,
            'w' => 7 * 86_400,
            'm' => 30 * 86_400,
            'y' => 365 * 86_400,
            _ => return None,
        };
        return n.checked_mul(seconds).map(|s| now.saturating_sub(s));
    }
    let (day, time) = match text.split_once(' ') {
        Some((d, t)) => (d, Some(t.trim())),
        None => (text, None),
    };
    let mut parts = day.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (hour, minute, second) = match time {
        Some(t) => {
            let (h, m) = t.split_once(':')?;
            (h.parse().ok()?, m.parse().ok()?, if end { 59 } else { 0 })
        }
        None if end => (23, 59, 59),
        None => (0, 0, 0),
    };
    let at = jiff::civil::DateTime::new(
        y.parse().ok()?,
        m.parse().ok()?,
        d.parse().ok()?,
        hour,
        minute,
        second,
        0,
    )
    .ok()?;
    let zoned = at.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
    Some(zoned.timestamp().as_second())
}

/// A regular expression, case ignored; the error in one line.
pub fn regex(text: &str) -> Result<Regex, String> {
    RegexBuilder::new(text)
        .case_insensitive(true)
        .build()
        .map_err(|e| one_line(&e))
}

/// The same for the bytes of files (of any encoding).
pub fn bytes_regex(text: &str) -> Result<regex::bytes::Regex, String> {
    regex::bytes::RegexBuilder::new(text)
        .case_insensitive(true)
        .build()
        .map_err(|e| one_line(&e))
}

/// The library draws the place of the error over several lines; the last one says what.
pub fn one_line(e: &regex::Error) -> String {
    let text = e.to_string();
    let last = text.lines().last().unwrap_or_default().trim();
    last.strip_prefix("error: ").unwrap_or(last).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size("500"), Some(500));
        assert_eq!(size("1,5 MB"), Some(1_500_000));
        assert_eq!(size("10k"), Some(10_000));
        assert_eq!(size("2 GiB"), Some(2 << 30));
        assert_eq!(size("3 B"), Some(3));
        for bad in ["", "MB", "1 X", "1.2.3", "5 ib", "-1"] {
            assert_eq!(size(bad), None, "{bad}");
        }
    }

    #[test]
    fn moments() {
        let now = 1_000_000_000;
        assert_eq!(moment("7d", false, now), Some(now - 7 * 86_400));
        assert_eq!(moment("3 h", true, now), Some(now - 3 * 3600));
        let start = moment("2026-12-01", false, now).expect("a day");
        assert_eq!(moment("2026-12-01", true, now), Some(start + 86_399));
        assert_eq!(moment("2026-12-01 14:30", false, now), Some(start + 52_200));
        for bad in [
            "",
            "2026-13-01",
            "2026-12",
            "7x",
            "d",
            "yesterday",
            "-3d",
            "1.12.2026",
            "7ż",
        ] {
            assert_eq!(moment(bad, false, now), None, "{bad}");
        }
    }

    #[test]
    fn bad_expressions_say_why_in_one_line() {
        let e = regex("a(b").expect_err("unclosed");
        assert!(!e.contains('\n') && e.contains("unclosed"), "{e}");
        assert!(regex("^IMG_\\d+").expect("good").is_match("img_12.jpg"));
    }
}
