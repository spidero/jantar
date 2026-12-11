//! Color schemes of jantar-term: the built-in ones and the user's own, from
//! `[term.schemes.<id>]` in `jantar.toml`. `[term] colors` names the one in use.

use serde::Deserialize;

use crate::{Color, Config, Theme};

/// A terminal color scheme.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermScheme {
    /// Shown in the settings.
    pub name: String,
    pub foreground: Color,
    pub background: Color,
    /// The text cursor; none = the foreground.
    #[serde(default)]
    pub cursor: Option<Color>,
    /// The 16 ANSI colors: black, red, green, yellow, blue, magenta, cyan, white, then the
    /// same eight bright.
    pub palette: [Color; 16],
    /// A frame around the text (as an 8-bit home computer); none = the background.
    #[serde(default)]
    pub border: Option<Color>,
    /// Darker every other pixel row and the 256 colors as shades of the foreground, like
    /// a monochrome phosphor monitor.
    #[serde(default)]
    pub scanlines: bool,
}

impl TermScheme {
    pub fn cursor(&self) -> Color {
        self.cursor.unwrap_or(self.foreground)
    }
}

/// The scheme used when `[term] colors` is not set or names no scheme.
pub const DEFAULT_TERM_SCHEME: &str = "standard";

/// Ids of the built-in schemes, in the order the settings list them. "standard" follows
/// the desktop's `[theme]`.
pub const BUILTIN_TERM_SCHEMES: [&str; 9] = [
    "standard",
    "green",
    "amber",
    "c64",
    "solarized-dark",
    "solarized-light",
    "gruvbox-dark",
    "nord",
    "dracula",
];

const fn hex(v: u32) -> Color {
    Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const fn palette(v: [u32; 16]) -> [Color; 16] {
    let mut out = [Color::rgb(0, 0, 0); 16];
    let mut i = 0;
    while i < 16 {
        out[i] = hex(v[i]);
        i += 1;
    }
    out
}

/// Warm colors that sit well on the dark amber-brown desktop scheme.
const DARK: [Color; 16] = palette([
    0x2a221b, 0xe0605a, 0x98b86a, 0xe8b04a, 0x6a9ad8, 0xc58ad0, 0x6cc0b8, 0xd8c8b0, 0x6a5c4c, 0xf07a70,
    0xb0d080, 0xf5c870, 0x8ab4ec, 0xdca4e4, 0x8ad8d0, 0xf8ecd8,
]);

/// Deeper colors readable on a light background.
const LIGHT: [Color; 16] = palette([
    0x2a2a2a, 0xc03a30, 0x3f8a2c, 0x9a7000, 0x1f5fb4, 0x9a3fa8, 0x19808a, 0xb8b8b4, 0x6a6a68, 0xe0483c,
    0x4fa83a, 0xb88a00, 0x2f74d0, 0xb450c4, 0x1f9aa6, 0x8a8a88,
]);

/// The 16 colors of an 8-bit home computer, in ANSI order.
const C64: [Color; 16] = palette([
    0x000000, 0x9a6759, 0x9ad284, 0xb8c76f, 0x887ecb, 0x8e5aa6, 0x70a4b2, 0x959595, 0x444444, 0xc08878,
    0xb4e8a0, 0xd8e690, 0x9a8cdc, 0xb07ec8, 0x98c8d6, 0xffffff,
]);
const C64_SCREEN: Color = hex(0x40318d);
const C64_TEXT: Color = hex(0x887ecb);

const SOLARIZED: [Color; 16] = palette([
    0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x002b36, 0xcb4b16,
    0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
]);

const GRUVBOX_DARK: [Color; 16] = palette([
    0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934,
    0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
]);

const NORD: [Color; 16] = palette([
    0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a, 0xbf616a,
    0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
]);

const DRACULA: [Color; 16] = palette([
    0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4, 0xff6e6e,
    0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
]);

/// The built-in scheme `id`; "standard" takes its colors from `theme`.
pub fn builtin_term_scheme(id: &str, theme: &Theme) -> Option<TermScheme> {
    let plain = |name: &str, fg: u32, bg: u32, cursor: Option<u32>, palette: [Color; 16]| TermScheme {
        name: name.into(),
        foreground: hex(fg),
        background: hex(bg),
        cursor: cursor.map(hex),
        palette,
        border: None,
        scanlines: false,
    };
    Some(match id {
        "standard" => {
            let light = theme.background.luminance() > 0.5;
            TermScheme {
                name: "Desktop scheme".into(),
                foreground: opaque(theme.foreground),
                background: opaque(theme.background),
                cursor: Some(opaque(theme.accent)),
                palette: if light { LIGHT } else { DARK },
                border: None,
                scanlines: false,
            }
        }
        "green" => mono("Green monitor", hex(0x41ff7a), hex(0x06120a)),
        "amber" => mono("Amber monitor", hex(0xffb02e), hex(0x140c02)),
        "c64" => TermScheme {
            name: "8-bit home computer (C64)".into(),
            foreground: C64_TEXT,
            background: C64_SCREEN,
            cursor: None,
            palette: C64,
            border: Some(C64_TEXT),
            scanlines: false,
        },
        "solarized-dark" => plain("Solarized Dark", 0x839496, 0x002b36, Some(0x93a1a1), SOLARIZED),
        "solarized-light" => plain("Solarized Light", 0x657b83, 0xfdf6e3, Some(0x586e75), SOLARIZED),
        "gruvbox-dark" => plain("Gruvbox Dark", 0xebdbb2, 0x282828, None, GRUVBOX_DARK),
        "nord" => plain("Nord", 0xd8dee9, 0x2e3440, None, NORD),
        "dracula" => plain("Dracula", 0xf8f8f2, 0x282a36, None, DRACULA),
        _ => return None,
    })
}

fn opaque(c: Color) -> Color {
    Color { a: 255, ..c }
}

impl Config {
    /// The scheme `[term] colors` names: the user's own first, then a built-in one, else
    /// the default (a warning tells about the unknown name).
    pub fn term_scheme(&self) -> TermScheme {
        self.find_term_scheme(&self.term.colors)
            .or_else(|| builtin_term_scheme(DEFAULT_TERM_SCHEME, &self.theme))
            .expect("the default scheme is built in")
    }

    /// The scheme with this id, if there is one.
    pub fn find_term_scheme(&self, id: &str) -> Option<TermScheme> {
        if !BUILTIN_TERM_SCHEMES.contains(&id)
            && let Some(own) = self.term.schemes.get(id)
        {
            return Some(own.clone());
        }
        builtin_term_scheme(id, &self.theme)
    }

    /// Every scheme to choose from: the built-in ones, then the user's own (by id).
    pub fn term_scheme_ids(&self) -> Vec<String> {
        BUILTIN_TERM_SCHEMES
            .iter()
            .map(|s| (*s).to_string())
            .chain(
                self.term
                    .schemes
                    .keys()
                    .filter(|id| !BUILTIN_TERM_SCHEMES.contains(&id.as_str()))
                    .cloned(),
            )
            .collect()
    }

    pub(crate) fn term_warnings(&self, out: &mut Vec<String>) {
        for id in self.term.schemes.keys() {
            if BUILTIN_TERM_SCHEMES.contains(&id.as_str()) {
                out.push(format!(
                    "term.schemes.{id}: \"{id}\" is a built-in scheme; give your own scheme another name"
                ));
            }
        }
        if self.find_term_scheme(&self.term.colors).is_none() {
            out.push(format!(
                "term.colors: no scheme \"{}\" (built-in: {}; or your own in [term.schemes.<name>])",
                self.term.colors,
                BUILTIN_TERM_SCHEMES.join(", ")
            ));
        }
    }
}

/// Brightness 0..=1, as a monochrome monitor shows it.
pub fn luma(c: Color) -> f32 {
    (0.299 * f32::from(c.r) + 0.587 * f32::from(c.g) + 0.114 * f32::from(c.b)) / 255.0
}

/// `a` × `t` + `b` × (1 − `t`), opaque.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: u8, y: u8| (f32::from(x) * t + f32::from(y) * (1.0 - t)).round() as u8;
    Color::rgb(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b))
}

/// The phosphor color at brightness `level` (0..=1); never as dark as the background, so
/// "black" text stays visible.
pub fn shade(tint: Color, bg: Color, level: f32) -> Color {
    mix(tint, bg, 0.3 + 0.7 * level)
}

/// A monochrome monitor: the ANSI colors are shades of one phosphor color.
fn mono(name: &str, fg: Color, bg: Color) -> TermScheme {
    let mut out = [fg; 16];
    for (i, color) in DARK.iter().enumerate() {
        out[i] = shade(fg, bg, luma(*color));
    }
    // Bright white is the full phosphor color, black a faint glow.
    out[15] = fg;
    out[0] = mix(fg, bg, 0.22);
    TermScheme {
        name: name.into(),
        foreground: fg,
        background: bg,
        cursor: None,
        palette: out,
        border: None,
        scanlines: true,
    }
}
