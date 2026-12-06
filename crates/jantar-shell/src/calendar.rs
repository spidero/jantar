//! The calendar shown by a click on the clock: today's full date, a month grid (weeks
//! from Monday in Polish, from Sunday in English), arrows and the scroll wheel to change
//! the month, a click on the month's name to come back to today.

use chrono::{Datelike, Local, NaiveDate};
use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{Paint, Pixmap, Transform};

use crate::tr::Lang;

const PAD: u32 = 12;
const CELL_W: u32 = 34;
const CELL_H: u32 = 28;
const HEADER: u32 = 32;
const GAP: u32 = 6;

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Prev,
    Next,
    /// The month's name: back to today's month.
    Month,
}

pub struct Calendar {
    lang: Lang,
    today: NaiveDate,
    /// The month shown (its first day).
    month: NaiveDate,
    hovered: Option<Spot>,
    /// Left edge of the grid (logical): centred when the date line is wider.
    left: u32,
}

impl Calendar {
    pub fn new(lang: Lang) -> Self {
        let today = Local::now().date_naive();
        Self {
            lang,
            today,
            month: first_of(today),
            hovered: None,
            left: PAD,
        }
    }

    fn date_line_h(theme: &Theme) -> u32 {
        line_height(theme.font_size.get() as f32 * 1.15)
    }

    fn day_h(theme: &Theme) -> u32 {
        CELL_H.max(line_height(theme.font_size.get() as f32) + 6)
    }

    /// Logical size: always six week rows, so the popup keeps its size between months.
    pub fn size(&mut self, text: &mut Text, theme: &Theme) -> (u32, u32) {
        let h = PAD + Self::date_line_h(theme) + GAP + HEADER + Self::day_h(theme) * 7 + PAD;
        let st = Style {
            font: &theme.font,
            px: theme.font_size.get() as f32 * 1.15,
            color: theme.foreground,
        };
        let (date_w, _) = text.measure(&full_date(self.lang, self.today), &st);
        let inner = (CELL_W * 7).max(date_w);
        self.left = PAD + (inner - CELL_W * 7) / 2;
        (PAD * 2 + inner, h)
    }

    fn header_y(theme: &Theme) -> u32 {
        PAD + Self::date_line_h(theme) + GAP
    }

    pub fn header_middle(theme: &Theme) -> u32 {
        Self::header_y(theme) + HEADER / 2
    }

    /// What is at (`x`, `y`) (logical, relative to the popup).
    pub fn spot_at(&self, theme: &Theme, x: f64, y: f64) -> Option<Spot> {
        let top = f64::from(Self::header_y(theme));
        if y < top || y >= top + f64::from(HEADER) {
            return None;
        }
        let x = x - f64::from(self.left);
        let w = f64::from(CELL_W * 7);
        match x {
            _ if (0.0..f64::from(CELL_W)).contains(&x) => Some(Spot::Prev),
            _ if (w - f64::from(CELL_W)..w).contains(&x) => Some(Spot::Next),
            _ if (0.0..w).contains(&x) => Some(Spot::Month),
            _ => None,
        }
    }

    /// The month shown, as "2026-12" (for the log).
    pub fn shown(&self) -> String {
        self.month.format("%Y-%m").to_string()
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// Act on a click; true when the calendar changed.
    pub fn click(&mut self, spot: Spot) -> bool {
        match spot {
            Spot::Prev => self.shift(-1),
            Spot::Next => self.shift(1),
            Spot::Month => {
                let today = first_of(self.today);
                let changed = self.month != today;
                self.month = today;
                changed
            }
        }
    }

    /// Show the month `by` months later (earlier when negative); true when it changed.
    pub fn shift(&mut self, by: i32) -> bool {
        let n = self.month.year() * 12 + self.month.month0() as i32 + by;
        match NaiveDate::from_ymd_opt(n.div_euclid(12), n.rem_euclid(12) as u32 + 1, 1) {
            Some(m) if m != self.month => {
                self.month = m;
                true
            }
            _ => false,
        }
    }

    pub fn draw(&self, text: &mut Text, theme: &Theme, pm: &mut Pixmap, scale: f32) {
        let px = |v: u32| (v as f32 * scale).round() as u32;
        let (pw, ph) = (pm.width(), pm.height());
        let bg = theme.background;
        pm.fill(tiny_skia::Color::from_rgba8(bg.r, bg.g, bg.b, 255));
        let font = theme.font_size.get() as f32;
        let style = |size: f32, color: Color| Style {
            font: &theme.font,
            px: size * scale,
            color,
        };
        let dim = with_alpha(theme.foreground, 120);
        let full = Rect {
            x: 0,
            y: 0,
            w: pw,
            h: ph,
        };

        // Today's full date.
        let date = full_date(self.lang, self.today);
        text.draw(
            pm,
            &date,
            &style(font * 1.15, theme.foreground),
            px(PAD) as i32,
            px(PAD) as i32,
            full,
        );

        // Header: arrows and the month.
        let hy = Self::header_y(theme);
        let left = self.left;
        for (spot, i) in [(Spot::Prev, 0), (Spot::Next, 6)] {
            if self.hovered == Some(spot) {
                fill(
                    pm,
                    px(left + CELL_W * i),
                    px(hy),
                    px(CELL_W),
                    px(HEADER),
                    with_alpha(theme.accent, 70),
                );
            }
        }
        if self.hovered == Some(Spot::Month) {
            fill(
                pm,
                px(left + CELL_W),
                px(hy),
                px(CELL_W * 5),
                px(HEADER),
                with_alpha(theme.accent, 40),
            );
        }
        let center =
            |text: &mut Text, pm: &mut Pixmap, s: &str, st: &Style, x0: u32, w: u32, y0: u32, h: u32| {
                let (tw, th) = text.measure(s, st);
                let x = px(x0) as i32 + (px(w) as i32 - tw as i32) / 2;
                let y = px(y0) as i32 + (px(h) as i32 - th as i32) / 2;
                text.draw(pm, s, st, x, y, full);
            };
        let head = style(font, theme.foreground);
        center(
            text,
            pm,
            "‹",
            &style(font * 1.4, theme.foreground),
            left,
            CELL_W,
            hy,
            HEADER,
        );
        center(
            text,
            pm,
            "›",
            &style(font * 1.4, theme.foreground),
            left + CELL_W * 6,
            CELL_W,
            hy,
            HEADER,
        );
        let title = format!(
            "{} {}",
            month_name(self.lang, self.month.month0()),
            self.month.year()
        );
        center(text, pm, &title, &head, left + CELL_W, CELL_W * 5, hy, HEADER);

        // Weekday names.
        let dh = Self::day_h(theme);
        let wy = hy + HEADER;
        let first = first_weekday(self.lang);
        for col in 0..7 {
            let wd = (first + col) % 7;
            center(
                text,
                pm,
                weekday_short(self.lang, wd),
                &style(font * 0.9, dim),
                left + CELL_W * col,
                CELL_W,
                wy,
                dh,
            );
        }

        // Days: six rows starting on the week of the 1st.
        let offset = (self.month.weekday().num_days_from_monday() + 7 - first) % 7;
        let start = self.month - chrono::Days::new(u64::from(offset));
        for i in 0..42u32 {
            let day = start + chrono::Days::new(u64::from(i));
            let (col, row) = (i % 7, i / 7);
            let (x, y) = (left + CELL_W * col, wy + dh * (row + 1));
            let in_month = day.month() == self.month.month();
            let color = if day == self.today {
                fill(pm, px(x + 2), px(y + 1), px(CELL_W - 4), px(dh - 2), theme.accent);
                theme.on_accent()
            } else if in_month {
                theme.foreground
            } else {
                with_alpha(theme.foreground, 70)
            };
            center(
                text,
                pm,
                &day.day().to_string(),
                &style(font, color),
                x,
                CELL_W,
                y,
                dh,
            );
        }

        // Border, as the menus have.
        let b = scale.round().max(1.0) as u32;
        let border = with_alpha(theme.accent, 160);
        fill(pm, 0, 0, pw, b, border);
        fill(pm, 0, ph.saturating_sub(b), pw, b, border);
        fill(pm, 0, 0, b, ph, border);
        fill(pm, pw.saturating_sub(b), 0, b, ph, border);
    }
}

fn first_of(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap_or(d)
}

/// First column of the week, counted from Monday = 0.
fn first_weekday(lang: Lang) -> u32 {
    match lang {
        Lang::Pl => 0,
        Lang::En => 6,
    }
}

/// Short weekday name; `wd` counted from Monday = 0.
fn weekday_short(lang: Lang, wd: u32) -> &'static str {
    const PL: [&str; 7] = ["pn", "wt", "śr", "cz", "pt", "so", "nd"];
    const EN: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
    match lang {
        Lang::Pl => PL[wd as usize % 7],
        Lang::En => EN[wd as usize % 7],
    }
}

fn month_name(lang: Lang, m0: u32) -> &'static str {
    const PL: [&str; 12] = [
        "Styczeń",
        "Luty",
        "Marzec",
        "Kwiecień",
        "Maj",
        "Czerwiec",
        "Lipiec",
        "Sierpień",
        "Wrzesień",
        "Październik",
        "Listopad",
        "Grudzień",
    ];
    const EN: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match lang {
        Lang::Pl => PL[m0 as usize % 12],
        Lang::En => EN[m0 as usize % 12],
    }
}

/// "sobota, 5 grudnia 2026" / "Saturday, 5 December 2026".
pub fn full_date(lang: Lang, d: NaiveDate) -> String {
    const PL_DAYS: [&str; 7] = [
        "poniedziałek",
        "wtorek",
        "środa",
        "czwartek",
        "piątek",
        "sobota",
        "niedziela",
    ];
    // Polish months after a day number take the genitive.
    const PL_MONTHS: [&str; 12] = [
        "stycznia",
        "lutego",
        "marca",
        "kwietnia",
        "maja",
        "czerwca",
        "lipca",
        "sierpnia",
        "września",
        "października",
        "listopada",
        "grudnia",
    ];
    const EN_DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let wd = d.weekday().num_days_from_monday() as usize;
    match lang {
        Lang::Pl => format!(
            "{}, {} {} {}",
            PL_DAYS[wd],
            d.day(),
            PL_MONTHS[d.month0() as usize],
            d.year()
        ),
        Lang::En => format!(
            "{}, {} {} {}",
            EN_DAYS[wd],
            d.day(),
            month_name(lang, d.month0()),
            d.year()
        ),
    }
}

fn with_alpha(c: Color, a: u8) -> Color {
    Color { a, ..c }
}

fn fill(pm: &mut Pixmap, x: u32, y: u32, w: u32, h: u32, c: Color) {
    if let Some(r) = tiny_skia::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.r, c.g, c.b, c.a);
        pm.fill_rect(r, &paint, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_change_across_years() {
        let mut c = Calendar::new(Lang::Pl);
        c.month = NaiveDate::from_ymd_opt(2026, 12, 1).expect("date");
        assert!(c.shift(1));
        assert_eq!(c.month, NaiveDate::from_ymd_opt(2027, 1, 1).expect("date"));
        assert!(c.shift(-2));
        assert_eq!(c.month, NaiveDate::from_ymd_opt(2026, 11, 1).expect("date"));
        assert!(c.click(Spot::Month));
        assert_eq!(c.month, first_of(c.today));
    }

    #[test]
    fn full_dates_read_naturally() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 5).expect("date");
        assert_eq!(full_date(Lang::Pl, d), "sobota, 5 grudnia 2026");
        assert_eq!(full_date(Lang::En, d), "Saturday, 5 December 2026");
    }
}
