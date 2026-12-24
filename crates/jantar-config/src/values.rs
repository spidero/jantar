//! Value types validated while deserializing, so errors carry the position in the file.

use std::fmt;
use std::time::Duration;

use serde::Deserialize;

/// RGBA color written as `"#rrggbb"` or `"#rrggbbaa"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Relative luminance (WCAG 2), 0 = black, 1 = white.
    pub fn luminance(self) -> f32 {
        let lin = |c: u8| {
            let c = f32::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// Contrast ratio with `other` (WCAG 2): 1 to 21.
    pub fn contrast(self, other: Color) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque; parses back to the same color.
impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)?;
        if self.a != 255 {
            write!(f, "{:02x}", self.a)?;
        }
        Ok(())
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("invalid color \"{s}\", expected \"#rrggbb\" or \"#rrggbbaa\"");
        let hex = s.strip_prefix('#').ok_or_else(bad)?;
        if !(hex.len() == 6 || hex.len() == 8) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| bad());
        Ok(Self {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if hex.len() == 8 { byte(6)? } else { 255 },
        })
    }
}

/// A strftime format (jiff syntax, see [`crate::time`]), e.g. `"%H:%M"`; checked when the file is read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct TimeFormat(String);

impl TimeFormat {
    /// For defaults; the caller guarantees the format is valid.
    pub fn new_unchecked(s: &str) -> Self {
        Self(s.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TimeFormat {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        if s.is_empty() {
            return Err("empty time format".into());
        }
        if crate::time::format_is_valid(&s) {
            Ok(Self(s))
        } else {
            Err(format!(
                "invalid time format \"{s}\" (strftime, e.g. \"%H:%M\" or \"%a %d.%m %H:%M\")"
            ))
        }
    }
}

/// A key combination in labwc's syntax: modifiers `W` (Super), `C` (Ctrl), `A` (Alt),
/// `S` (Shift), `M` (Mod5) or `H` (Hyper), each followed by `-`, then an xkb key name, e.g.
/// `"F12"`, `"W-grave"` or `"C-A-t"`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct KeyCombo(String);

impl KeyCombo {
    /// For defaults; the caller guarantees the combination is valid.
    pub fn new_unchecked(s: &str) -> Self {
        Self(s.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same combination however it is written: modifiers in one order, a letter in
    /// lower case ("S-W-R" and "W-S-r" are one key for labwc).
    pub fn normalized(&self) -> String {
        let (mods, key) = match self.0.rsplit_once('-') {
            Some((mods, key)) => (mods, key),
            None => ("", self.0.as_str()),
        };
        let mut out = String::new();
        for m in ["W", "C", "A", "S", "M", "H"] {
            if mods.split('-').any(|x| x == m) {
                out.push_str(m);
                out.push('-');
            }
        }
        if key.len() == 1 {
            out.push_str(&key.to_ascii_lowercase());
        } else {
            out.push_str(key);
        }
        out
    }
}

impl TryFrom<String> for KeyCombo {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("invalid key \"{s}\" (e.g. \"F12\", \"W-grave\" or \"C-A-t\")");
        let (mods, key) = match s.rsplit_once('-') {
            Some((mods, key)) => (Some(mods), key),
            None => (None, s.as_str()),
        };
        let key_ok =
            !key.is_empty() && key.len() <= 32 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let mods_ok = mods.is_none_or(|m| {
            m.split('-')
                .all(|m| matches!(m, "W" | "C" | "A" | "S" | "M" | "H"))
        });
        if key_ok && mods_ok {
            Ok(Self(s))
        } else {
            Err(bad())
        }
    }
}

/// An xkb name or comma-separated list of them (layouts `"pl,us"`, a variant `"dvorak"`,
/// options `"grp:alt_shift_toggle"`); empty = the system's setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct XkbNames(String);

impl XkbNames {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl TryFrom<String> for XkbNames {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let ok = s.len() <= 200
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-,:+()".contains(&b));
        if ok {
            Ok(Self(s))
        } else {
            Err(format!(
                "invalid xkb name \"{s}\" (e.g. \"pl\", \"pl,us\" or \"grp:alt_shift_toggle\")"
            ))
        }
    }
}

/// The name of a cursor theme (a folder under `icons`): up to 100 characters, no control
/// characters, slashes, `$`, backslashes or quotes (it goes into labwc's `environment`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct CursorThemeName(String);

impl CursorThemeName {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl TryFrom<String> for CursorThemeName {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let s = s.trim().to_owned();
        let ok = s.chars().count() <= 100
            && !s.chars().any(|c| c.is_control() || "/$\\\"'`".contains(c))
            && s != "."
            && s != "..";
        if ok {
            Ok(Self(s))
        } else {
            Err(format!(
                "invalid cursor theme name \"{s}\" (e.g. \"breeze_cursors\" or \"Adwaita\")"
            ))
        }
    }
}

/// The name of a virtual desktop: up to 32 characters, no control characters (it goes into
/// labwc's rc.xml, escaped).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct DesktopName(String);

impl DesktopName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DesktopName {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        if s.chars().count() > 32 {
            Err(format!("desktop name \"{s}\" is longer than 32 characters"))
        } else if s.chars().any(char::is_control) {
            Err("a desktop name must not contain control characters".into())
        } else {
            Ok(Self(s.trim().to_owned()))
        }
    }
}

/// Opacity from 0.0 (transparent) to 1.0 (opaque).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct Opacity(f32);

impl Opacity {
    pub const OPAQUE: Self = Self(1.0);

    pub const fn new_unchecked(v: f32) -> Self {
        Self(v)
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for Opacity {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (0.0..=1.0).contains(&v) {
            Ok(Self(v as f32))
        } else {
            Err(format!("opacity {v} out of range, expected 0.0 to 1.0"))
        }
    }
}

/// A part of a whole, from 0.0 to 1.0 (a place on the screen as a fraction of its size).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct Fraction(f32);

impl Fraction {
    pub const fn new_unchecked(v: f32) -> Self {
        Self(v)
    }

    /// The middle.
    pub fn half() -> Self {
        Self(0.5)
    }

    /// `v` kept within 0.0 to 1.0 (NaN: the middle).
    pub fn clamped(v: f32) -> Self {
        Self(if v.is_nan() { 0.5 } else { v.clamp(0.0, 1.0) })
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for Fraction {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (0.0..=1.0).contains(&v) {
            Ok(Self(v as f32))
        } else {
            Err(format!("{v} out of range, expected 0.0 to 1.0"))
        }
    }
}

/// A length: percent of the available space or logical pixels.
/// Written as `"100%"`, `"800px"` or a bare integer (pixels).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "RawLength")]
pub enum Length {
    Percent(f32),
    Px(u32),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawLength {
    Px(i64),
    Text(String),
}

impl TryFrom<RawLength> for Length {
    type Error = String;

    fn try_from(raw: RawLength) -> Result<Self, String> {
        let px = |n: i64| {
            u32::try_from(n)
                .ok()
                .filter(|&n| n > 0)
                .map(Length::Px)
                .ok_or_else(|| format!("length {n} must be a positive number of pixels"))
        };
        match raw {
            RawLength::Px(n) => px(n),
            RawLength::Text(s) => {
                let t = s.trim();
                if let Some(p) = t.strip_suffix('%') {
                    match p.trim().parse::<f32>() {
                        Ok(v) if v > 0.0 && v <= 100.0 => Ok(Length::Percent(v)),
                        _ => Err(format!("invalid length \"{s}\", percent must be in (0, 100]")),
                    }
                } else if let Some(n) = t.strip_suffix("px") {
                    n.trim()
                        .parse::<i64>()
                        .map_err(|_| format!("invalid length \"{s}\""))
                        .and_then(px)
                } else {
                    Err(format!(
                        "invalid length \"{s}\", expected e.g. \"100%\" or \"800px\""
                    ))
                }
            }
        }
    }
}

/// A time interval written as `"90s"`, `"10m"` or `"1h"` (at least one second).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Interval(pub Duration);

impl TryFrom<String> for Interval {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("invalid interval \"{s}\", expected e.g. \"30s\", \"10m\" or \"1h\"");
        let t = s.trim();
        let split = t.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
        let (num, unit) = t.split_at(split);
        let n: u64 = num.parse().map_err(|_| bad())?;
        let secs = match unit.trim() {
            "s" => n,
            "m" => n.checked_mul(60).ok_or_else(bad)?,
            "h" => n.checked_mul(3600).ok_or_else(bad)?,
            _ => return Err(bad()),
        };
        if secs == 0 {
            return Err(format!("interval \"{s}\" must be at least 1s"));
        }
        Ok(Self(Duration::from_secs(secs)))
    }
}

/// Written back in the largest whole unit, as a person would type it: `5m`, `2h`, `90s`.
impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secs = self.0.as_secs();
        match secs {
            s if s != 0 && s % 3600 == 0 => write!(f, "{}h", s / 3600),
            s if s != 0 && s % 60 == 0 => write!(f, "{}m", s / 60),
            s => write!(f, "{s}s"),
        }
    }
}

/// An integer within `[MIN, MAX]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "i64")]
pub struct Bounded<const MIN: u32, const MAX: u32>(u32);

impl<const MIN: u32, const MAX: u32> Bounded<MIN, MAX> {
    /// Panics at compile time (in const contexts) if out of range.
    pub const fn new(v: u32) -> Self {
        assert!(v >= MIN && v <= MAX);
        Self(v)
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl<const MIN: u32, const MAX: u32> TryFrom<i64> for Bounded<MIN, MAX> {
    type Error = String;

    fn try_from(v: i64) -> Result<Self, String> {
        u32::try_from(v)
            .ok()
            .filter(|n| (MIN..=MAX).contains(n))
            .map(Self)
            .ok_or_else(|| format!("value {v} out of range, expected {MIN} to {MAX}"))
    }
}

/// Pointer speed of a mouse or touchpad, -1.0 (slowest) to 1.0 (fastest), 0.0 the
/// device's default (libinput).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct Speed(f32);

impl Speed {
    pub const fn new_unchecked(v: f32) -> Self {
        Self(v)
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for Speed {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (-1.0..=1.0).contains(&v) {
            Ok(Self(v as f32))
        } else {
            Err(format!("speed {v} out of range, expected -1.0 to 1.0"))
        }
    }
}

/// How far one step of the wheel or the fingers scrolls, 0.2 to 5.0 times the usual.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct ScrollFactor(f32);

impl ScrollFactor {
    pub const fn new_unchecked(v: f32) -> Self {
        Self(v)
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for ScrollFactor {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (0.2..=5.0).contains(&v) {
            Ok(Self(v as f32))
        } else {
            Err(format!("scroll speed {v} out of range, expected 0.2 to 5.0"))
        }
    }
}

/// Magnification factor for the panel icon zoom, 1.0 to 3.0.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct Scale(f32);

impl Scale {
    pub const fn new_unchecked(v: f32) -> Self {
        Self(v)
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for Scale {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (1.0..=3.0).contains(&v) {
            Ok(Self(v as f32))
        } else {
            Err(format!("scale {v} out of range, expected 1.0 to 3.0"))
        }
    }
}

/// A time of day, "HH:MM" (24-hour) in jantar.toml; minutes after midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct DayTime(u16);

impl DayTime {
    /// Panics at compile time (in const contexts) if past 23:59.
    pub const fn new(hour: u16, minute: u16) -> Self {
        assert!(hour < 24 && minute < 60);
        Self(hour * 60 + minute)
    }

    /// Minutes after midnight.
    pub fn minutes(self) -> u16 {
        self.0
    }
}

impl std::fmt::Display for DayTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl TryFrom<String> for DayTime {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("time {s:?} is not HH:MM (00:00 to 23:59)");
        let (h, m) = s.trim().split_once(':').ok_or_else(bad)?;
        let h: u16 = h.parse().map_err(|_| bad())?;
        let m: u16 = m.parse().map_err(|_| bad())?;
        if h < 24 && m < 60 && s.trim().len() <= 5 {
            Ok(Self(h * 60 + m))
        } else {
            Err(bad())
        }
    }
}

/// A place's latitude, -90.0 (south) to 90.0 (north).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct Latitude(f64);

impl Latitude {
    pub fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Latitude {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (-90.0..=90.0).contains(&v) {
            Ok(Self(v))
        } else {
            Err(format!("latitude {v} out of range, expected -90.0 to 90.0"))
        }
    }
}

/// A place's longitude, -180.0 (west) to 180.0 (east).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct Longitude(f64);

impl Longitude {
    pub fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Longitude {
    type Error = String;

    fn try_from(v: f64) -> Result<Self, String> {
        if (-180.0..=180.0).contains(&v) {
            Ok(Self(v))
        } else {
            Err(format!("longitude {v} out of range, expected -180.0 to 180.0"))
        }
    }
}
