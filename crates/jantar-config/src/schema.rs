//! The `jantar.toml` schema. Every struct has `#[serde(default)]`, so any section or key
//! may be omitted, and `deny_unknown_fields`, so typos are reported.

use serde::Deserialize;

use crate::values::{Bounded, Color, Interval, Length, Opacity, Scale, TimeFormat};
use crate::{BUILTIN_WIDGETS, SCHEMA_VERSION};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Schema version, for future migrations.
    pub version: u32,
    pub theme: Theme,
    pub wallpaper: Wallpaper,
    pub desktop: Desktop,
    pub panel: Panel,
    /// `[[display]]`: saved monitor layout, restored by the shell.
    #[serde(rename = "display")]
    pub displays: Vec<DisplayLayout>,
    /// `[plugins.<name>]` sections, validated by each plugin.
    pub plugins: toml::Table,
}

/// One monitor of the saved layout. It is recognised by make, model and serial number
/// (so it keeps its place on another connector); `name` (connector) is used when the
/// monitor reports none of them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DisplayLayout {
    pub make: String,
    pub model: String,
    pub serial: String,
    pub name: String,
    /// Top-left corner in the global (logical) space.
    pub position: [i32; 2],
}

impl DisplayLayout {
    /// Whether this entry describes the monitor with these properties.
    pub fn matches(&self, name: &str, make: &str, model: &str, serial: &str) -> bool {
        if self.make.is_empty() && self.model.is_empty() && self.serial.is_empty() {
            !self.name.is_empty() && self.name == name
        } else {
            self.make == make && self.model == model && self.serial == serial
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            theme: Theme::default(),
            wallpaper: Wallpaper::default(),
            desktop: Desktop::default(),
            panel: Panel::default(),
            displays: Vec::new(),
            plugins: toml::Table::new(),
        }
    }
}

impl Config {
    /// Non-fatal problems worth logging.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for name in &self.panel.widgets {
            if !BUILTIN_WIDGETS.contains(&name.as_str()) {
                out.push(format!(
                    "panel.widgets: unknown widget \"{name}\" (known: {})",
                    BUILTIN_WIDGETS.join(", ")
                ));
            }
        }
        for (key, value) in [
            ("wallpaper.image", &self.wallpaper.image),
            ("wallpaper.slideshow.dir", &self.wallpaper.slideshow.dir),
        ] {
            if value.starts_with('/') {
                out.push(format!(
                    "{key}: absolute path \"{value}\" will not work on another computer; \
                     use \"~/...\" or a path relative to the config directory"
                ));
            }
        }
        out
    }
}

// ---------------------------------------------------------------- theme

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    pub accent: Color,
    pub background: Color,
    pub foreground: Color,
    /// Font family name (fontconfig).
    pub font: String,
    /// Font size in logical pixels.
    pub font_size: Bounded<6, 72>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: Color::rgb(0xe8, 0xa0, 0x30),
            background: Color::rgb(0x1c, 0x16, 0x10),
            foreground: Color::rgb(0xf0, 0xe1, 0xc8),
            font: "sans-serif".into(),
            font_size: Bounded::new(14),
        }
    }
}

// ---------------------------------------------------------------- wallpaper

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperMode {
    #[default]
    Single,
    Slideshow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Cover the output, cropping if needed.
    #[default]
    Fill,
    /// Whole image visible, letterboxed.
    Fit,
    Center,
    Tile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transition {
    #[default]
    Crossfade,
    None,
}

impl WallpaperMode {
    /// The name used in `jantar.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Slideshow => "slideshow",
        }
    }
}

impl Fit {
    /// The name used in `jantar.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Fit => "fit",
            Self::Center => "center",
            Self::Tile => "tile",
        }
    }
}

impl Transition {
    /// The name used in `jantar.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crossfade => "crossfade",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Wallpaper {
    pub mode: WallpaperMode,
    /// Color shown when there is no image (and behind letterboxed images).
    pub color: Color,
    /// Image path; empty = plain `color`.
    pub image: String,
    pub fit: Fit,
    pub slideshow: Slideshow,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            mode: WallpaperMode::Single,
            color: Color::rgb(0x3a, 0x2c, 0x1e),
            image: String::new(),
            fit: Fit::Fill,
            slideshow: Slideshow::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Slideshow {
    /// Directory with images; empty = `$XDG_PICTURES_DIR/Tapety`.
    pub dir: String,
    pub interval: Interval,
    pub transition: Transition,
    pub transition_ms: Bounded<0, 10_000>,
    pub shuffle: bool,
}

impl Default for Slideshow {
    fn default() -> Self {
        Self {
            dir: String::new(),
            interval: Interval(std::time::Duration::from_secs(600)),
            transition: Transition::Crossfade,
            transition_ms: Bounded::new(800),
            shuffle: true,
        }
    }
}

// ---------------------------------------------------------------- desktop

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SystemIcon {
    Computer,
    Trash,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Desktop {
    pub icons: bool,
    pub system_icons: Vec<SystemIcon>,
    pub icon_size: Bounded<16, 256>,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            icons: true,
            system_icons: vec![SystemIcon::Computer, SystemIcon::Trash],
            icon_size: Bounded::new(48),
        }
    }
}

// ---------------------------------------------------------------- panel

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl Edge {
    pub fn is_horizontal(self) -> bool {
        matches!(self, Edge::Bottom | Edge::Top)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Start,
    #[default]
    Center,
    End,
}

/// Which outputs get a panel: `"primary"`, `"all"` or a list of output names.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "RawOutputs")]
pub enum Outputs {
    #[default]
    Primary,
    All,
    Named(Vec<String>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawOutputs {
    Word(String),
    List(Vec<String>),
}

impl TryFrom<RawOutputs> for Outputs {
    type Error = String;

    fn try_from(raw: RawOutputs) -> Result<Self, String> {
        match raw {
            RawOutputs::Word(w) if w == "primary" => Ok(Outputs::Primary),
            RawOutputs::Word(w) if w == "all" => Ok(Outputs::All),
            RawOutputs::Word(w) => Err(format!(
                "invalid outputs \"{w}\", expected \"primary\", \"all\" or a list of output names"
            )),
            RawOutputs::List(l) if l.is_empty() => Err("outputs list must not be empty".into()),
            RawOutputs::List(l) => Ok(Outputs::Named(l)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Magnify {
    pub enabled: bool,
    pub scale: Scale,
    /// How many neighbouring icons are affected.
    pub range: Bounded<1, 8>,
}

impl Default for Magnify {
    fn default() -> Self {
        Self {
            enabled: false,
            scale: Scale::new_unchecked(1.6),
            range: Bounded::new(3),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Panel {
    pub edge: Edge,
    /// Thickness in logical pixels.
    pub size: Bounded<16, 200>,
    pub length: Length,
    /// Position along the edge when `length` is shorter than the edge.
    pub align: Align,
    pub opacity: Opacity,
    pub outputs: Outputs,
    pub magnify: Magnify,
    /// Widget names in order.
    pub widgets: Vec<String>,
    pub widget: WidgetSettings,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            edge: Edge::Bottom,
            size: Bounded::new(40),
            length: Length::Percent(100.0),
            align: Align::Center,
            opacity: Opacity::new_unchecked(0.9),
            outputs: Outputs::Primary,
            magnify: Magnify::default(),
            widgets: ["launcher", "pinned", "tasklist", "spacer", "network", "clock"]
                .map(String::from)
                .to_vec(),
            widget: WidgetSettings::default(),
        }
    }
}

/// `[panel.widget.<name>]` settings of the built-in widgets.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WidgetSettings {
    pub clock: ClockSettings,
    pub pinned: PinnedSettings,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClockSettings {
    /// strftime format shown on the panel.
    pub format: TimeFormat,
    /// strftime format of the tooltip.
    pub tooltip: TimeFormat,
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            format: TimeFormat::new_unchecked("%H:%M"),
            tooltip: TimeFormat::new_unchecked("%A, %d %B %Y"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PinnedSettings {
    /// Desktop file IDs, e.g. `"firefox.desktop"`.
    pub apps: Vec<String>,
}

impl Default for PinnedSettings {
    fn default() -> Self {
        Self {
            apps: vec!["firefox.desktop".into(), "org.gnome.Nautilus.desktop".into()],
        }
    }
}
