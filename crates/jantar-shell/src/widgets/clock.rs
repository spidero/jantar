//! Clock widget: strftime format from `[panel.widget.clock]`, updated exactly when the
//! displayed text can change (every minute, or every second for formats with seconds).

use std::time::{Duration, Instant};

use chrono::format::StrftimeItems;
use jantar_config::ClockSettings;
use jantar_ui::{Ctx, Rect, Size, Widget};
use tiny_skia::Pixmap;

use super::basic::style;

const FALLBACK: &str = "%H:%M";

pub struct Clock {
    format: String,
    period: u64,
    text: String,
    next: Instant,
}

/// Seconds between possible text changes for a strftime format.
fn period_for(format: &str) -> u64 {
    // Specifiers that show seconds (or a full timestamp).
    const SECONDS: [&str; 7] = ["%S", "%T", "%X", "%r", "%c", "%s", "%+"];
    if SECONDS.iter().any(|s| format.contains(s)) {
        1
    } else {
        60
    }
}

/// Validate a strftime format; invalid formats fall back to `%H:%M` with a warning.
fn checked_format(format: &str) -> String {
    match StrftimeItems::new(format).parse() {
        Ok(_) if !format.is_empty() => format.to_owned(),
        _ => {
            log::warn!("panel.widget.clock.format: invalid format \"{format}\", using \"{FALLBACK}\"");
            FALLBACK.to_owned()
        }
    }
}

impl Clock {
    pub fn new(settings: &ClockSettings) -> Self {
        let format = checked_format(&settings.format);
        let period = period_for(&format);
        let mut clock = Self {
            format,
            period,
            text: String::new(),
            next: Instant::now(),
        };
        clock.refresh();
        clock
    }

    /// Recompute the text and the instant of the next boundary.
    fn refresh(&mut self) {
        let now = chrono::Local::now();
        self.text = now.format(&self.format).to_string();
        let into = now.timestamp().rem_euclid(self.period as i64) as u64;
        let sub = Duration::from_nanos(u64::from(now.timestamp_subsec_nanos()));
        let wait = Duration::from_secs(self.period - into).saturating_sub(sub);
        // Wake slightly after the boundary so the new value is already current.
        self.next = Instant::now() + wait + Duration::from_millis(5);
    }
}

impl Widget for Clock {
    fn name(&self) -> &'static str {
        "clock"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let (w, h) = ctx.text.measure(&self.text, &style(ctx.theme, 1.0));
        Size::Fixed(if ctx.horizontal { w + 16 } else { h + 8 })
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let st = style(ctx.theme, ctx.scale);
        let (tw, th) = ctx.text.measure(&self.text, &st);
        let x = rect.x as i32 + (rect.w as i32 - tw as i32) / 2;
        let y = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
        ctx.text.draw(pixmap, &self.text, &st, x, y);
    }

    fn next_update(&self) -> Option<Instant> {
        Some(self.next)
    }

    fn update(&mut self, _now: Instant) -> bool {
        let old = std::mem::take(&mut self.text);
        self.refresh();
        old != self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_depends_on_format() {
        assert_eq!(period_for("%H:%M"), 60);
        assert_eq!(period_for("%H:%M:%S"), 1);
        assert_eq!(period_for("%T"), 1);
        assert_eq!(period_for("%a %d %b %H:%M"), 60);
    }

    #[test]
    fn invalid_format_falls_back() {
        assert_eq!(checked_format("%H:%M"), "%H:%M");
        assert_eq!(checked_format("%Q"), FALLBACK);
        assert_eq!(checked_format(""), FALLBACK);
    }

    #[test]
    fn next_update_is_within_period() {
        let c = Clock::new(&ClockSettings::default());
        let wait = c.next.saturating_duration_since(Instant::now());
        assert!(wait <= Duration::from_secs(61), "{wait:?}");
    }
}
