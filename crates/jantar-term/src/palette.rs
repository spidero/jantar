//! Terminal colors: the 16 ANSI colors, the 256-color cube and greys, and the special
//! colors (foreground, background, cursor, dim variants), from the `[term] colors` scheme
//! (jantar-config holds the schemes).

use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use jantar_config::TermScheme;

fn rgb(c: jantar_config::Color) -> Rgb {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

/// Brightness difference below which text on a monochrome monitor is redrawn readable.
const MIN_MONO_CONTRAST: f32 = 0.3;

/// The colors in use; programs may change some of them (OSC 4/10/11), see `resolve`.
pub struct Palette {
    colors: [Rgb; COUNT],
    /// Window border around the text (the C64 frame); None = the background.
    pub border: Option<Rgb>,
    /// Darker every other pixel row, like a phosphor monitor.
    pub scanlines: bool,
    /// Background of selected text.
    pub selection: Rgb,
}

impl Palette {
    pub fn new(scheme: &TermScheme) -> Self {
        let mut ansi = [Rgb::default(); 16];
        for (out, c) in ansi.iter_mut().zip(scheme.palette) {
            *out = rgb(c);
        }
        let (fg, bg, cursor) = (
            rgb(scheme.foreground),
            rgb(scheme.background),
            rgb(scheme.cursor()),
        );
        let (border, scanlines) = (scheme.border.map(rgb), scheme.scanlines);
        let mut colors = [Rgb::default(); COUNT];
        colors[..16].copy_from_slice(&ansi);
        // 6×6×6 cube and 24 greys, as xterm.
        for i in 0..216 {
            let level = |n: usize| if n == 0 { 0 } else { (n * 40 + 55) as u8 };
            colors[16 + i] = Rgb {
                r: level(i / 36),
                g: level(i / 6 % 6),
                b: level(i % 6),
            };
        }
        for i in 0..24 {
            let v = (8 + i * 10) as u8;
            colors[232 + i] = Rgb { r: v, g: v, b: v };
        }
        if scanlines {
            // A monochrome monitor shows the 256 colors as its own shades too.
            let tint = ansi[15];
            for color in &mut colors[16..256] {
                *color = shade(tint, bg, luma(*color));
            }
        }
        colors[NamedColor::Foreground as usize] = fg;
        colors[NamedColor::Background as usize] = bg;
        colors[NamedColor::Cursor as usize] = cursor;
        for i in 0..8 {
            colors[NamedColor::DimBlack as usize + i] = mix(ansi[i], bg, 0.66);
        }
        colors[NamedColor::BrightForeground as usize] = fg;
        colors[NamedColor::DimForeground as usize] = mix(fg, bg, 0.66);
        Self {
            colors,
            border,
            scanlines,
            selection: mix(cursor, bg, 0.35),
        }
    }

    /// Text color on `bg`: on a monochrome monitor colored text on a colored background
    /// may end up as the same shade, so text too close to its background is drawn in
    /// the background color (on a light shade) or the full phosphor color (on a dark one),
    /// like inverse video.
    pub fn readable(&self, fg: Rgb, bg: Rgb) -> Rgb {
        if !self.scanlines || (luma(fg) - luma(bg)).abs() >= MIN_MONO_CONTRAST {
            return fg;
        }
        if luma(bg) > 0.45 {
            self.colors[NamedColor::Background as usize]
        } else {
            self.colors[NamedColor::Foreground as usize]
        }
    }

    pub fn get(&self, i: usize) -> Rgb {
        self.colors[i]
    }

    /// A cell color: the program's override (OSC 4) if any, else ours.
    pub fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        let i = match color {
            Color::Spec(rgb) => return rgb,
            Color::Indexed(i) => usize::from(i),
            Color::Named(n) => n as usize,
        };
        overrides[i].unwrap_or(self.colors[i])
    }
}

fn luma(c: Rgb) -> f32 {
    (0.299 * f32::from(c.r) + 0.587 * f32::from(c.g) + 0.114 * f32::from(c.b)) / 255.0
}

/// `a` × `t` + `b` × (1 − `t`).
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |x: u8, y: u8| (f32::from(x) * t + f32::from(y) * (1.0 - t)).round() as u8;
    Rgb {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
    }
}

/// The phosphor color at brightness `level` (0..=1), as `jantar_config::shade`.
fn shade(tint: Rgb, bg: Rgb, level: f32) -> Rgb {
    mix(tint, bg, 0.3 + 0.7 * level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_give_their_colors() {
        let theme = jantar_config::Theme::default();
        let scheme = |id| jantar_config::builtin_term_scheme(id, &theme).expect("built in");
        let p = Palette::new(&scheme("standard"));
        assert_eq!(p.get(NamedColor::Background as usize).r, theme.background.r);
        assert_eq!(p.get(1), rgb(scheme("standard").palette[1]));
        // The cube: index 196 is pure red.
        assert_eq!(p.get(196), Rgb { r: 255, g: 0, b: 0 });
        let green = Palette::new(&scheme("green"));
        assert!(green.scanlines);
        // Every color is a shade of green.
        for i in 0..256 {
            let c = green.get(i);
            assert!(c.g >= c.r && c.g >= c.b, "{i}: {c:?}");
        }
        // Blue text on a green background: both green shades, so the text turns readable.
        let (blue, bg) = (green.get(4), green.get(2));
        let text = green.readable(blue, bg);
        assert!(
            (luma(text) - luma(bg)).abs() >= MIN_MONO_CONTRAST,
            "{text:?} on {bg:?}"
        );
        // The color schemes keep the program's colors.
        assert_eq!(p.readable(p.get(4), p.get(2)), p.get(4));
        let c64 = scheme("c64");
        let p64 = Palette::new(&c64);
        assert_eq!(p64.border, c64.border.map(rgb));
        assert_eq!(p64.get(NamedColor::Background as usize), rgb(c64.background));
        // A scheme without a cursor color uses the foreground.
        let nord = Palette::new(&scheme("nord"));
        assert_eq!(
            nord.get(NamedColor::Cursor as usize),
            nord.get(NamedColor::Foreground as usize)
        );
    }
}
