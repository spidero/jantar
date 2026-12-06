//! Terminal colors: the 16 ANSI colors, the 256-color cube and greys, and the special
//! colors (foreground, background, cursor, dim variants), for each `[term] colors` scheme.

use alacritty_terminal::term::color::{COUNT, Colors};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use jantar_config::{TermColors, Theme};

const fn rgb(v: u32) -> Rgb {
    Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

/// Warm colors that sit well on the dark amber-brown desktop scheme.
const DARK: [Rgb; 16] = [
    rgb(0x2a221b),
    rgb(0xe0605a),
    rgb(0x98b86a),
    rgb(0xe8b04a),
    rgb(0x6a9ad8),
    rgb(0xc58ad0),
    rgb(0x6cc0b8),
    rgb(0xd8c8b0),
    rgb(0x6a5c4c),
    rgb(0xf07a70),
    rgb(0xb0d080),
    rgb(0xf5c870),
    rgb(0x8ab4ec),
    rgb(0xdca4e4),
    rgb(0x8ad8d0),
    rgb(0xf8ecd8),
];

/// Deeper colors readable on a light background.
const LIGHT: [Rgb; 16] = [
    rgb(0x2a2a2a),
    rgb(0xc03a30),
    rgb(0x3f8a2c),
    rgb(0x9a7000),
    rgb(0x1f5fb4),
    rgb(0x9a3fa8),
    rgb(0x19808a),
    rgb(0xb8b8b4),
    rgb(0x6a6a68),
    rgb(0xe0483c),
    rgb(0x4fa83a),
    rgb(0xb88a00),
    rgb(0x2f74d0),
    rgb(0xb450c4),
    rgb(0x1f9aa6),
    rgb(0x8a8a88),
];

/// The 16 colors of an 8-bit home computer, in ANSI order.
const C64: [Rgb; 16] = [
    rgb(0x000000), // black
    rgb(0x9a6759), // light red
    rgb(0x9ad284), // light green
    rgb(0xb8c76f), // yellow
    rgb(0x887ecb), // light blue
    rgb(0x8e5aa6), // purple
    rgb(0x70a4b2), // cyan
    rgb(0x959595), // light grey
    rgb(0x444444), // dark grey
    rgb(0xc08878), // red, lighter
    rgb(0xb4e8a0), // green, lighter
    rgb(0xd8e690), // yellow, lighter
    rgb(0x9a8cdc), // blue, lighter
    rgb(0xb07ec8), // purple, lighter
    rgb(0x98c8d6), // cyan, lighter
    rgb(0xffffff), // white
];
/// Brightness difference below which text on a monochrome monitor is redrawn readable.
const MIN_MONO_CONTRAST: f32 = 0.3;
const C64_SCREEN: Rgb = rgb(0x40318d);
const C64_TEXT: Rgb = rgb(0x887ecb);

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
    pub fn new(scheme: TermColors, theme: &Theme) -> Self {
        let c = |c: jantar_config::Color| Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        };
        let (ansi, fg, bg, cursor, border, scanlines) = match scheme {
            TermColors::Standard => {
                let light = theme.background.luminance() > 0.5;
                let ansi = if light { LIGHT } else { DARK };
                (
                    ansi,
                    c(theme.foreground),
                    c(theme.background),
                    c(theme.accent),
                    None,
                    false,
                )
            }
            TermColors::Green => {
                let (fg, bg) = (rgb(0x41ff7a), rgb(0x06120a));
                (mono(fg, bg), fg, bg, fg, None, true)
            }
            TermColors::Amber => {
                let (fg, bg) = (rgb(0xffb02e), rgb(0x140c02));
                (mono(fg, bg), fg, bg, fg, None, true)
            }
            TermColors::C64 => (C64, C64_TEXT, C64_SCREEN, C64_TEXT, Some(C64_TEXT), false),
        };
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

/// The phosphor color at brightness `level` (0..=1); never as dark as the background, so
/// "black" text stays visible.
fn shade(tint: Rgb, bg: Rgb, level: f32) -> Rgb {
    mix(tint, bg, 0.3 + 0.7 * level)
}

/// The ANSI colors of a monochrome monitor: shades of one phosphor color.
fn mono(fg: Rgb, bg: Rgb) -> [Rgb; 16] {
    let mut out = [fg; 16];
    for (i, color) in DARK.iter().enumerate() {
        out[i] = shade(fg, bg, luma(*color));
    }
    // Bright white is the full phosphor color, black a faint glow.
    out[15] = fg;
    out[0] = mix(fg, bg, 0.22);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_give_their_colors() {
        let theme = Theme::default();
        let p = Palette::new(TermColors::Standard, &theme);
        assert_eq!(p.get(NamedColor::Background as usize).r, theme.background.r);
        assert_eq!(p.get(1), DARK[1]);
        // The cube: index 196 is pure red.
        assert_eq!(p.get(196), Rgb { r: 255, g: 0, b: 0 });
        let green = Palette::new(TermColors::Green, &theme);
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
        let c64 = Palette::new(TermColors::C64, &theme);
        assert_eq!(c64.border, Some(C64_TEXT));
        assert_eq!(c64.get(NamedColor::Background as usize), C64_SCREEN);
    }
}
