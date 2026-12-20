//! Local time for all Jantar programs (on jiff).
//!
//! jiff keeps the system time zone for five minutes; [`now`] drops it as soon as
//! `/etc/localtime` or `TZ` changes, so the clock follows a new time zone at once
//! (the Date and time page changes it through timedated).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Mutex;

pub use jiff::ZonedDateTime;
pub use jiff::civil::Date;

/// What the system time zone was read from: the `/etc/localtime` link and `TZ`.
type ZoneKey = (Option<PathBuf>, Option<OsString>);

static ZONE_KEY: Mutex<Option<ZoneKey>> = Mutex::new(None);

/// The local date and time now.
pub fn now() -> ZonedDateTime {
    let key = (std::fs::read_link("/etc/localtime").ok(), std::env::var_os("TZ"));
    if let Ok(mut last) = ZONE_KEY.lock()
        && last.as_ref() != Some(&key)
    {
        if last.is_some() {
            jiff::tz::reset_system_time_zone_cache();
        }
        *last = Some(key);
    }
    ZonedDateTime::now()
}

/// Today's local date.
pub fn today() -> Date {
    now().date()
}

/// Seconds since the Unix epoch (no time zone needed).
pub fn unix_seconds() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// `t` in a strftime `format` (jiff syntax); `None` if the format has an unknown directive.
pub fn format(format: &str, t: &ZonedDateTime) -> Option<String> {
    jiff::fmt::strtime::format(format, t).ok()
}

/// A date in a strftime `format`, e.g. `"%Y-%m"`.
pub fn format_date(format: &str, d: Date) -> String {
    jiff::fmt::strtime::format(format, d).unwrap_or_default()
}

/// Whether a strftime `format` can be shown: every directive known to jiff.
pub fn format_is_valid(format: &str) -> bool {
    let sample = jiff::Timestamp::UNIX_EPOCH.to_zoned_datetime(jiff::tz::TimeZone::UTC);
    jiff::fmt::strtime::format(format, &sample).is_ok()
}

/// Whether a strftime `format` shows seconds (then a clock ticks every second).
pub fn format_shows_seconds(format: &str) -> bool {
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        // Flags, padding width, `.` (as in `%.f`) and `:` (as in `%::z`) come first.
        let directive = chars
            .by_ref()
            .find(|c| !matches!(c, '_' | '-' | '0'..='9' | '^' | '#' | '.' | ':'));
        if matches!(directive, Some('S' | 's' | 'T' | 'f' | 'N' | 'c' | 'r' | 'X')) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_checked() {
        for ok in [
            "%H:%M",
            "%a %d.%m %H:%M",
            "%-d %B %Y",
            "%I:%M %p",
            "%%",
            "%T",
            "%Z",
        ] {
            assert!(format_is_valid(ok), "{ok}");
        }
        for bad in ["%H:%", "%Ę", "%+", "%E"] {
            assert!(!format_is_valid(bad), "{bad}");
        }
    }

    #[test]
    fn seconds_are_found() {
        for yes in ["%H:%M:%S", "%T", "%s", "%.3f", "%-S", "%c", "%X", "%r"] {
            assert!(format_shows_seconds(yes), "{yes}");
        }
        for no in ["%H:%M", "%a %d.%m %H:%M", "%%S", "%R", "%x", "%::z"] {
            assert!(!format_shows_seconds(no), "{no}");
        }
    }

    #[test]
    fn dates_format() {
        let d = jiff::civil::date(2026, 12, 5);
        assert_eq!(format_date("%Y-%m", d), "2026-12");
    }
}
