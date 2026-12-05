//! Clock widget: strftime format from `[panel.widget.clock]`, updated exactly when the
//! displayed text can change (every minute, or every second for formats with seconds).

use std::time::{Duration, Instant};

use chrono::format::{Item, Numeric, StrftimeItems};
use jantar_config::ClockSettings;
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Request, Response, Size, Widget};
use tiny_skia::Pixmap;

use super::basic::style;

pub struct Clock {
    hovered: bool,
    format: String,
    period: u64,
    text: String,
    next: Instant,
}

/// Seconds between possible text changes for a strftime format: 1 when it shows seconds
/// (in any form: `%S`, `%-S`, `%T`, `%c`, `%s`, ...), otherwise 60. Composite specifiers
/// are already expanded by the parser, so checking the numeric items is enough.
fn period_for(format: &str) -> u64 {
    let seconds = StrftimeItems::new(format).any(|item| match item {
        Item::Numeric(n, _) => matches!(n, Numeric::Second | Numeric::Timestamp | Numeric::Nanosecond),
        Item::Fixed(f) => shows_seconds(&f),
        _ => false,
    });
    if seconds { 1 } else { 60 }
}

/// Fixed items that include seconds (RFC 2822/3339 timestamps, fractional seconds).
fn shows_seconds(f: &chrono::format::Fixed) -> bool {
    use chrono::format::Fixed;
    matches!(
        f,
        Fixed::RFC2822
            | Fixed::RFC3339
            | Fixed::Nanosecond
            | Fixed::Nanosecond3
            | Fixed::Nanosecond6
            | Fixed::Nanosecond9
    )
}

impl Clock {
    pub fn new(settings: &ClockSettings) -> Self {
        // Validated by jantar-config when the file was read.
        let format = settings.format.as_str().to_owned();
        let period = period_for(&format);
        let mut clock = Self {
            hovered: false,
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
        if self.hovered {
            super::basic::button_background(ctx, pixmap, rect, 56);
        }
        let st = style(ctx.theme, ctx.scale);
        let (tw, th) = ctx.text.measure(&self.text, &st);
        let x = rect.x as i32 + (rect.w as i32 - tw as i32) / 2;
        let y = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
        ctx.text.draw(pixmap, &self.text, &st, x, y, rect);
    }

    fn pointer(&mut self, ctx: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let was = self.hovered;
        let mut request = None;
        match ev {
            PointerEvent::Enter | PointerEvent::Motion { .. } => self.hovered = true,
            PointerEvent::Leave => self.hovered = false,
            PointerEvent::Press {
                button: Button::Left, ..
            } => request = Some(Request::Calendar),
            PointerEvent::Press {
                button: Button::Right,
                x,
                y,
            } => {
                request = Some(Request::ClockMenu {
                    x: x / ctx.scale,
                    y: y / ctx.scale,
                })
            }
            _ => {}
        }
        Response {
            redraw: was != self.hovered,
            request,
        }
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
        // Padding modifiers and composite specifiers.
        assert_eq!(period_for("%H:%M:%-S"), 1);
        assert_eq!(period_for("%H:%M:%_S"), 1);
        assert_eq!(period_for("%c"), 1);
        assert_eq!(period_for("%s"), 1);
        assert_eq!(period_for("%+"), 1);
        assert_eq!(period_for("%R"), 60);
        assert_eq!(period_for("%A, %d %B %Y"), 60);
    }

    #[test]
    fn next_update_is_within_period() {
        let c = Clock::new(&ClockSettings::default());
        let wait = c.next.saturating_duration_since(Instant::now());
        assert!(wait <= Duration::from_secs(61), "{wait:?}");
    }
}
