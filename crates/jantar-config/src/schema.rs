//! The `jantar.toml` schema. Every struct has `#[serde(default)]`, so any section or key
//! may be omitted, and `deny_unknown_fields`, so typos are reported.

use serde::Deserialize;

use crate::values::{
    Bounded, Color, CursorThemeName, DayTime, DesktopName, Fraction, Interval, KeyCombo, Latitude, Length,
    Longitude, Opacity, Scale, ScrollFactor, Speed, TimeFormat, XkbNames,
};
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
    pub notifications: Notifications,
    pub term: Term,
    pub power: Power,
    /// `[night_light]`: warmer colours in the evening.
    pub night_light: NightLight,
    /// `[screensaver]`: the dimmed, blurred wallpaper shown before the screens go off.
    pub screensaver: Screensaver,
    /// `[screenshot]`: what Shift+Print (`screenshot-area`) opens.
    pub screenshot: Screenshot,
    /// `[kiosk]`: the only program of the "Jantar Kiosk" session.
    pub kiosk: Kiosk,
    pub keyboard: Keyboard,
    /// `[input]`: mice and touchpads (written into labwc's configuration).
    pub input: Input,
    pub desktops: Desktops,
    pub windows: Windows,
    /// `[cursor]`: the mouse pointer's theme and size (labwc, GTK, programs started later).
    pub cursor: Cursor,
    /// `[accessibility]`: high contrast, larger text, the magnifier and speech.
    pub accessibility: Accessibility,
    /// `[amber]`: the file manager.
    pub amber: Amber,
    /// `[keys]`: the keyboard shortcuts of the session (written into labwc's configuration).
    pub keys: Keys,
    /// `[[display]]`: saved monitor layout, restored by the shell when no profile fits
    /// (older files; the settings now write profiles).
    #[serde(rename = "display")]
    pub displays: Vec<DisplayLayout>,
    /// `[[profile]]`: a layout for one set of connected monitors (laptop alone, laptop
    /// with the monitor at work…), chosen when exactly that set is connected.
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
    /// `[plugins.<name>]` sections, validated by each plugin.
    pub plugins: toml::Table,
}

/// One monitor of the saved layout. It is recognised by make, model and serial number
/// (so it keeps its place on another connector); `name` (connector) is used when the
/// monitor reports none of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DisplayLayout {
    pub make: String,
    pub model: String,
    pub serial: String,
    pub name: String,
    pub enabled: bool,
    /// Top-left corner in the global (logical) space.
    pub position: [i32; 2],
    /// `"1920x1080"` or `"1920x1080@60"` / `"@59.94"`; empty keeps the current mode.
    pub mode: String,
    /// 0 keeps the current scale.
    pub scale: f64,
    /// Clockwise degrees: 0, 90, 180 or 270.
    pub rotation: u16,
    /// The main monitor: the panel stands there (`panel.outputs = "primary"`).
    pub primary: bool,
}

impl Default for DisplayLayout {
    fn default() -> Self {
        Self {
            make: String::new(),
            model: String::new(),
            serial: String::new(),
            name: String::new(),
            enabled: true,
            position: [0, 0],
            mode: String::new(),
            scale: 0.0,
            rotation: 0,
            primary: false,
        }
    }
}

/// A saved layout for one set of monitors: `[[profile]]` with `[[profile.display]]`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    /// A label for people ("BenQ G2420HD + BenQ G2220HD"); not used for matching.
    pub name: String,
    #[serde(rename = "display")]
    pub displays: Vec<DisplayLayout>,
}

/// A monitor as connected now, to find its saved entry.
#[derive(Debug, Clone, Copy)]
pub struct Seen<'a> {
    pub name: &'a str,
    pub make: &'a str,
    pub model: &'a str,
    /// Known from wlr-output-management; `wl_output` has none (the description has it).
    pub serial: Option<&'a str>,
    pub description: &'a str,
}

impl DisplayLayout {
    /// Whether this entry describes the monitor `m`.
    pub fn sees(&self, m: &Seen) -> bool {
        match m.serial {
            Some(serial) => self.matches(m.name, m.make, m.model, serial),
            None => self.matches_output(m.name, m.make, m.model, m.description),
        }
    }
}

/// For each monitor in `seen`, the index of its entry in `entries`: each entry is used
/// for at most one monitor (so one loose entry cannot stand for two monitors), and as
/// many monitors as possible get one (augmenting paths; the sets are small).
pub fn assign(entries: &[DisplayLayout], seen: &[Seen]) -> Vec<Option<usize>> {
    fn try_monitor(
        m: usize,
        entries: &[DisplayLayout],
        seen: &[Seen],
        owner: &mut [Option<usize>],
        visited: &mut [bool],
    ) -> bool {
        for (e, entry) in entries.iter().enumerate() {
            if visited[e] || !entry.sees(&seen[m]) {
                continue;
            }
            visited[e] = true;
            if owner[e].is_none_or(|other| try_monitor(other, entries, seen, owner, visited)) {
                owner[e] = Some(m);
                return true;
            }
        }
        false
    }
    let mut owner: Vec<Option<usize>> = vec![None; entries.len()];
    for m in 0..seen.len() {
        let mut visited = vec![false; entries.len()];
        try_monitor(m, entries, seen, &mut owner, &mut visited);
    }
    let mut out = vec![None; seen.len()];
    for (e, m) in owner.iter().enumerate() {
        if let Some(m) = m {
            out[*m] = Some(e);
        }
    }
    out
}

impl Profile {
    /// Whether this profile is made for exactly the monitors `seen`: they and its entries
    /// pair up one to one.
    pub fn fits(&self, seen: &[Seen]) -> bool {
        !self.displays.is_empty()
            && self.displays.len() == seen.len()
            && assign(&self.displays, seen).iter().all(Option::is_some)
    }
}

/// The saved layout for the monitors `seen`: the profile made for exactly them, else the
/// loose `[[display]]` list (each monitor on its own).
pub fn layout_for<'a>(
    profiles: &'a [Profile],
    loose: &'a [DisplayLayout],
    seen: &[Seen],
) -> (Option<&'a Profile>, &'a [DisplayLayout]) {
    match profiles.iter().find(|p| p.fits(seen)) {
        Some(p) => (Some(p), &p.displays),
        None => (None, loose),
    }
}

impl Config {
    /// See [`layout_for`].
    pub fn layout_for(&self, seen: &[Seen]) -> (Option<&Profile>, &[DisplayLayout]) {
        layout_for(&self.profiles, &self.displays, seen)
    }

    /// Whether anything about monitors is saved.
    pub fn has_layouts(&self) -> bool {
        !self.displays.is_empty() || !self.profiles.is_empty()
    }
}

/// `"1920x1080@59.94"` -> (1920, 1080, 59940 mHz); without `@Hz` the refresh is 0 (any).
pub fn parse_mode(s: &str) -> Option<(i32, i32, i32)> {
    let (size, hz) = match s.split_once('@') {
        Some((size, hz)) => (size, Some(hz)),
        None => (s, None),
    };
    let (w, h) = size.split_once('x')?;
    let (w, h): (i32, i32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    let refresh = match hz {
        Some(hz) => (hz.trim().parse::<f64>().ok()? * 1000.0).round() as i32,
        None => 0,
    };
    (w > 0 && h > 0 && refresh >= 0).then_some((w, h, refresh))
}

impl DisplayLayout {
    /// Whether this entry describes a `wl_output` with these properties. `wl_output` has
    /// no serial number, but compositors put it in the description ("BNQ BenQ G2420HD
    /// LCA04627SL0 (DP-1)"), which tells apart two monitors of the same model.
    pub fn matches_output(&self, name: &str, make: &str, model: &str, description: &str) -> bool {
        if self.make.is_empty() && self.model.is_empty() && self.serial.is_empty() {
            !self.name.is_empty() && self.name == name
        } else {
            self.make == make
                && self.model == model
                && (self.serial.is_empty() || description.contains(&self.serial))
                && self.same_connector(name)
        }
    }

    /// A problem with this entry's values, if any (reported as a warning; such values are
    /// not applied).
    pub fn problem(&self) -> Option<String> {
        if !self.mode.is_empty() && parse_mode(&self.mode).is_none() {
            return Some(format!(
                "display.mode \"{}\" is not like \"1920x1080@60\"",
                self.mode
            ));
        }
        if self.scale != 0.0 && !(0.25..=8.0).contains(&self.scale) {
            return Some(format!("display.scale {} is outside 0.25..8", self.scale));
        }
        if ![0, 90, 180, 270].contains(&self.rotation) {
            return Some(format!(
                "display.rotation {} is not 0, 90, 180 or 270",
                self.rotation
            ));
        }
        None
    }

    /// Whether this entry describes the monitor with these properties.
    ///
    /// Without a serial number two monitors of one model look the same: then the entry
    /// keeps the connector name too and it must match.
    pub fn matches(&self, name: &str, make: &str, model: &str, serial: &str) -> bool {
        if self.make.is_empty() && self.model.is_empty() && self.serial.is_empty() {
            !self.name.is_empty() && self.name == name
        } else {
            self.make == make && self.model == model && self.serial == serial && self.same_connector(name)
        }
    }

    fn same_connector(&self, name: &str) -> bool {
        !self.serial.is_empty() || self.name.is_empty() || self.name == name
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
            notifications: Notifications::default(),
            term: Term::default(),
            power: Power::default(),
            night_light: NightLight::default(),
            screensaver: Screensaver::default(),
            screenshot: Screenshot::default(),
            kiosk: Kiosk::default(),
            keyboard: Keyboard::default(),
            input: Input::default(),
            desktops: Desktops::default(),
            windows: Windows::default(),
            cursor: Cursor::default(),
            accessibility: Accessibility::default(),
            amber: Amber::default(),
            keys: Keys::default(),
            displays: Vec::new(),
            profiles: Vec::new(),
            plugins: toml::Table::new(),
        }
    }
}

impl Config {
    /// Non-fatal problems worth logging.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let mut out: Vec<String> = self.displays.iter().filter_map(DisplayLayout::problem).collect();
        for p in &self.profiles {
            out.extend(
                p.displays
                    .iter()
                    .filter_map(DisplayLayout::problem)
                    .map(|m| format!("profile \"{}\": {m}", p.name)),
            );
        }
        // Other names are plugins (the shell reports a missing one); only names that
        // cannot be plugins are reported here.
        for name in &self.panel.widgets {
            if !BUILTIN_WIDGETS.contains(&name.as_str()) && !crate::is_plugin_name(name) {
                out.push(format!(
                    "panel.widgets: \"{name}\" is not a widget (built-in: {}; plugin names use \
                     letters, digits, - and _)",
                    BUILTIN_WIDGETS.join(", ")
                ));
            }
        }
        if self.screenshot.editor == ScreenshotEditor::Command && self.screenshot.command.trim().is_empty() {
            out.push("screenshot.command: empty, so Shift+Print uses the built-in editor".to_owned());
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
        self.term_warnings(&mut out);
        out
    }
}

// ---------------------------------------------------------------- theme

/// A ready-made set of colors; `accent`, `background` and `foreground` in `[theme]`
/// replace its colors one by one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    /// Warm amber on dark brown.
    Jantar,
    /// Dark text on light grey: the default (owner's decision 2026-12-11).
    #[default]
    Light,
    /// Neutral grey, dark.
    Dark,
    /// White on black, yellow accent.
    Contrast,
}

impl Scheme {
    pub const ALL: [Scheme; 4] = [Scheme::Light, Scheme::Jantar, Scheme::Dark, Scheme::Contrast];

    /// The name in `jantar.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Scheme::Jantar => "jantar",
            Scheme::Light => "light",
            Scheme::Dark => "dark",
            Scheme::Contrast => "contrast",
        }
    }

    /// Accent, background, foreground.
    pub fn colors(self) -> [Color; 3] {
        match self {
            Scheme::Jantar => [
                Color::rgb(0xe8, 0xa0, 0x30),
                Color::rgb(0x1c, 0x16, 0x10),
                Color::rgb(0xf0, 0xe1, 0xc8),
            ],
            Scheme::Light => [
                Color::rgb(0x1f, 0x6f, 0xc4),
                Color::rgb(0xf2, 0xf2, 0xf0),
                Color::rgb(0x22, 0x22, 0x22),
            ],
            Scheme::Dark => [
                Color::rgb(0x5b, 0x9b, 0xe0),
                Color::rgb(0x23, 0x25, 0x29),
                Color::rgb(0xe4, 0xe6, 0xea),
            ],
            Scheme::Contrast => [
                Color::rgb(0xff, 0xd8, 0x00),
                Color::rgb(0x00, 0x00, 0x00),
                Color::rgb(0xff, 0xff, 0xff),
            ],
        }
    }

    /// Light background (for programs that follow a light/dark preference).
    pub fn is_light(self) -> bool {
        self == Scheme::Light
    }
}

/// The colors in use: the scheme's, with the ones set in `[theme]` instead.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "RawTheme")]
pub struct Theme {
    pub scheme: Scheme,
    pub accent: Color,
    pub background: Color,
    pub foreground: Color,
    /// Font family name (fontconfig).
    pub font: String,
    /// Font size in logical pixels.
    pub font_size: Bounded<6, 72>,
    /// Qt programs take these colours.
    pub qt: bool,
}

/// `[theme]` as written.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawTheme {
    scheme: Scheme,
    accent: Option<Color>,
    background: Option<Color>,
    foreground: Option<Color>,
    font: Option<String>,
    font_size: Option<Bounded<6, 72>>,
    qt: Option<bool>,
}

impl From<RawTheme> for Theme {
    fn from(raw: RawTheme) -> Self {
        let [accent, background, foreground] = raw.scheme.colors();
        let default = Theme::default();
        Self {
            scheme: raw.scheme,
            accent: raw.accent.unwrap_or(accent),
            background: raw.background.unwrap_or(background),
            foreground: raw.foreground.unwrap_or(foreground),
            font: raw.font.unwrap_or(default.font),
            font_size: raw.font_size.unwrap_or(default.font_size),
            qt: raw.qt.unwrap_or(default.qt),
        }
    }
}

impl Theme {
    /// Text on an accent fill (hovered menu row, today in the calendar): the background
    /// or the foreground, whichever reads better (a bright accent on a light scheme).
    pub fn on_accent(&self) -> Color {
        if self.background.contrast(self.accent) >= self.foreground.contrast(self.accent) {
            self.background
        } else {
            self.foreground
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        let [accent, background, foreground] = Scheme::default().colors();
        Self {
            scheme: Scheme::default(),
            accent,
            background,
            foreground,
            font: "sans-serif".into(),
            font_size: Bounded::new(14),
            qt: true,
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
    /// Drawn from the colors of `[wallpaper.gradient]`.
    Gradient,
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
            Self::Gradient => "gradient",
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
#[serde(from = "RawWallpaper")]
pub struct Wallpaper {
    pub mode: WallpaperMode,
    /// Color shown when there is no image (and behind letterboxed images).
    pub color: Color,
    /// Image path; empty = plain `color`.
    pub image: String,
    pub fit: Fit,
    pub slideshow: Slideshow,
    pub gradient: crate::Gradient,
    /// `[wallpaper.monitors.<output>]`: a monitor (by connector name) with its own
    /// picture; the others follow the settings above.
    pub monitors: std::collections::BTreeMap<String, MonitorWallpaper>,
}

/// One monitor's own wallpaper: what it sets replaces the common `[wallpaper]` value,
/// what it leaves out is taken from there.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MonitorWallpaper {
    /// None = a single image when `image` is set, else the same wallpaper as the other
    /// monitors (files from before 0.13 had only `image` and `fit`).
    pub mode: Option<WallpaperMode>,
    /// Image path for the single mode.
    pub image: String,
    /// How the picture fits; None = `wallpaper.fit`.
    pub fit: Option<Fit>,
    pub color: Option<Color>,
    pub slideshow: Option<Slideshow>,
    pub gradient: Option<crate::Gradient>,
}

impl MonitorWallpaper {
    /// The mode this monitor shows; None when it follows the other monitors.
    pub fn mode(&self) -> Option<WallpaperMode> {
        self.mode
            .or_else(|| (!self.image.trim().is_empty()).then_some(WallpaperMode::Single))
    }
}

impl Wallpaper {
    /// The monitor's own wallpaper, its missing values taken from the common one; None
    /// when it shows the same wallpaper as the others.
    pub fn own(&self, output: &str) -> Option<Self> {
        let m = self.monitors.get(output)?;
        let mode = m.mode()?;
        Some(Self {
            mode,
            color: m.color.unwrap_or(self.color),
            image: m.image.trim().to_string(),
            fit: m.fit.unwrap_or(self.fit),
            slideshow: m.slideshow.clone().unwrap_or_else(|| self.slideshow.clone()),
            gradient: m.gradient.clone().unwrap_or_else(|| self.gradient.clone()),
            monitors: Default::default(),
        })
    }

    /// The wallpaper `output` shows: its own, else the common one.
    pub fn for_output(&self, output: &str) -> std::borrow::Cow<'_, Self> {
        match self.own(output) {
            Some(own) => std::borrow::Cow::Owned(own),
            None => std::borrow::Cow::Borrowed(self),
        }
    }
}

/// `[wallpaper]` as written: without `mode`, a file that names an image keeps showing it
/// (the default was a single image before 0.4, and the settings wrote `mode` only when
/// it changed); otherwise the slideshow.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawWallpaper {
    mode: Option<WallpaperMode>,
    color: Color,
    image: String,
    fit: Fit,
    slideshow: Slideshow,
    gradient: crate::Gradient,
    monitors: std::collections::BTreeMap<String, MonitorWallpaper>,
}

impl Default for RawWallpaper {
    fn default() -> Self {
        let w = Wallpaper::default();
        Self {
            mode: None,
            color: w.color,
            image: w.image,
            fit: w.fit,
            slideshow: w.slideshow,
            gradient: w.gradient,
            monitors: w.monitors,
        }
    }
}

impl From<RawWallpaper> for Wallpaper {
    fn from(raw: RawWallpaper) -> Self {
        let mode = raw.mode.unwrap_or(if raw.image.trim().is_empty() {
            WallpaperMode::Slideshow
        } else {
            WallpaperMode::Single
        });
        Self {
            mode,
            color: raw.color,
            image: raw.image,
            fit: raw.fit,
            slideshow: raw.slideshow,
            gradient: raw.gradient,
            monitors: raw.monitors,
        }
    }
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            mode: WallpaperMode::Slideshow,
            color: Color::rgb(0x3a, 0x2c, 0x1e),
            image: String::new(),
            fit: Fit::Fill,
            slideshow: Slideshow::default(),
            gradient: crate::Gradient::default(),
            monitors: Default::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Slideshow {
    /// Directory with images; overrides `set` when not empty.
    pub dir: String,
    /// Installed wallpaper set (`jantar-wallpapers-<id>`); empty = automatic (see
    /// [`crate::slideshow_source`]).
    pub set: String,
    pub interval: Interval,
    pub transition: Transition,
    pub transition_ms: Bounded<0, 10_000>,
    pub shuffle: bool,
}

impl Default for Slideshow {
    fn default() -> Self {
        Self {
            dir: String::new(),
            set: String::new(),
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
    /// Plugins shown as tiles on the wallpaper of the main monitor (`[[desktop.tiles]]`).
    pub tiles: Vec<Tile>,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            icons: true,
            system_icons: vec![SystemIcon::Computer, SystemIcon::Trash],
            icon_size: Bounded::new(48),
            tiles: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TileSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl TileSize {
    pub const ALL: [TileSize; 3] = [TileSize::Small, TileSize::Medium, TileSize::Large];

    /// Width and height in logical px.
    pub fn size(self) -> (u32, u32) {
        match self {
            TileSize::Small => (170, 100),
            TileSize::Medium => (230, 140),
            TileSize::Large => (310, 190),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TileSize::Small => "small",
            TileSize::Medium => "medium",
            TileSize::Large => "large",
        }
    }
}

/// A plugin's tile on the desktop: its top-left corner (logical px from the monitor's
/// corner; kept inside the free area) and its size.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tile {
    pub plugin: String,
    /// Tells apart several tiles of one plugin (a plugin with `multiple = true`, e.g.
    /// notes); passed to the plugin with each call for this tile. None: the plugin's
    /// only tile.
    #[serde(default)]
    pub id: Option<String>,
    /// The monitor (connector name, e.g. "HDMI-A-1") the tile stands on; none or one
    /// not connected: the main monitor.
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub size: TileSize,
}

// ---------------------------------------------------------------- notifications

/// The corner of the main monitor where notifications appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

/// `[notifications]`: the shell shows notifications of programs
/// (`org.freedesktop.Notifications`) unless another notification daemon runs.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notifications {
    pub enabled: bool,
    pub corner: Corner,
    /// Seconds a notification stays when its program does not say.
    pub timeout: Bounded<1, 120>,
    /// Shown at once; older ones wait.
    pub max_visible: Bounded<1, 10>,
    /// Do not disturb: notifications go straight to the history (urgent ones still show).
    pub do_not_disturb: bool,
    /// Notifications kept for the panel's list (in memory only); 0 = none.
    pub history: Bounded<0, 200>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: true,
            corner: Corner::TopRight,
            timeout: Bounded::new(5),
            max_visible: Bounded::new(4),
            do_not_disturb: false,
            history: Bounded::new(50),
        }
    }
}

/// `[power]`: what happens when nobody uses the computer, and before it sleeps.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Power {
    /// Turn the screens off after this many idle minutes; 0 = never. A video playing
    /// (an idle inhibitor) holds it off.
    pub screen_off_after: Bounded<0, 240>,
    /// Lock the screen after this many idle minutes; 0 = never.
    pub lock_after: Bounded<0, 240>,
    /// Lock the screen before the computer sleeps (the lid closed, the menu).
    pub lock_before_sleep: bool,
}

impl Default for Power {
    fn default() -> Self {
        Self {
            screen_off_after: Bounded::new(10),
            lock_after: Bounded::new(10),
            lock_before_sleep: true,
        }
    }
}

// ---------------------------------------------------------------- screenshot

/// What the screenshot of an area (`screenshot-area`, Shift+Print) opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenshotEditor {
    /// The shell's editor: the screens frozen, an area chosen, then drawn on (arrows,
    /// text, numbers, blur…) before it is saved or copied.
    #[default]
    Builtin,
    /// Only the area: the screens frozen, the area dragged (or a monitor clicked) is
    /// saved and copied at once, without the toolbars.
    None,
    /// Another program, `[screenshot] command` (e.g. `flameshot gui`).
    Command,
}

/// `[screenshot]`: the screenshot of an area.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Screenshot {
    pub editor: ScreenshotEditor,
    /// The command started for `editor = "command"` (split into words like a `.desktop`
    /// file's `Exec`, without a shell).
    pub command: String,
}

// ---------------------------------------------------------------- kiosk

/// `[kiosk]`: the "Jantar Kiosk" session, one program on the whole screen without the panel,
/// the desktop and the shortcuts. The normal session does not read it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Kiosk {
    /// The session starts only when this is on: there is no way out of it at the computer.
    pub enabled: bool,
    /// A page to show in a browser; comes before `command` (see `kiosk.rs`).
    pub url: String,
    /// The browser for it, by its program's name; empty: the first one installed.
    pub browser: String,
    /// A private window: nothing a visitor did is left for the next one.
    pub private: bool,
    /// The program, started again whenever it ends (split into words like a `.desktop`
    /// file's `Exec`, without a shell). With `url` empty too the session does not start.
    pub command: String,
    /// Minutes without use after which the program is started again; 0 = never.
    pub restart_after: Bounded<0, 1440>,
}

impl Default for Kiosk {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            browser: String::new(),
            private: true,
            command: String::new(),
            restart_after: Bounded::new(0),
        }
    }
}

// ---------------------------------------------------------------- screensaver

/// What moves on the screensaver.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(try_from = "String")]
pub enum ScreensaverAnimation {
    /// Nothing: the picture stays still (no work at all while it is shown).
    #[default]
    None,
    /// Soft lights drifting slowly over the picture.
    Drift,
    /// A plugin's board of cells (a plugin with "screensaver" in its `places`).
    Plugin(String),
}

impl ScreensaverAnimation {
    /// The name in `jantar.toml`.
    pub fn name(&self) -> &str {
        match self {
            Self::None => "none",
            Self::Drift => "drift",
            Self::Plugin(name) => name,
        }
    }
}

impl TryFrom<String> for ScreensaverAnimation {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        match s.as_str() {
            "none" => Ok(Self::None),
            "drift" => Ok(Self::Drift),
            _ if crate::is_plugin_name(&s) => Ok(Self::Plugin(s)),
            _ => Err(format!(
                "invalid animation \"{s}\", expected \"none\", \"drift\" or a plugin's name"
            )),
        }
    }
}

/// `[screensaver]`: after `after` idle minutes the wallpaper, blurred and dimmed, covers
/// the screens (with the time, if wanted) until the computer is used again; the screens
/// go off later, after `[power] screen_off_after`. A video playing holds it off.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Screensaver {
    /// Idle minutes until it shows; 0 = never.
    pub after: Bounded<0, 240>,
    /// How much darker the picture gets (0 = not at all, 1 = black).
    pub dim: Opacity,
    /// False hides the `clock` panel (the switch of version 0.9, kept for its files).
    pub clock: bool,
    pub animation: ScreensaverAnimation,
    /// What stands on the picture (`[[screensaver.panels]]`); `panels = []` for none.
    pub panels: Vec<SaverPanel>,
}

impl Screensaver {
    /// The panels to show: `panels`, without the clock when `clock = false`.
    pub fn shown_panels(&self) -> impl Iterator<Item = (usize, &SaverPanel)> {
        self.panels
            .iter()
            .enumerate()
            .filter(|(_, p)| self.clock || p.panel != "clock")
    }
}

impl Default for Screensaver {
    fn default() -> Self {
        Self {
            after: Bounded::new(5),
            dim: Opacity::new_unchecked(0.45),
            clock: true,
            animation: ScreensaverAnimation::None,
            panels: vec![
                SaverPanel {
                    panel: "clock".into(),
                    x: Fraction::new_unchecked(0.5),
                    y: Fraction::new_unchecked(0.45),
                    size: TileSize::Large,
                },
                // Shown only while the weather plugin is installed.
                SaverPanel {
                    panel: "weather".into(),
                    x: Fraction::new_unchecked(0.14),
                    y: Fraction::new_unchecked(0.84),
                    size: TileSize::Medium,
                },
            ],
        }
    }
}

/// A panel on the screensaver: a built-in one (`SAVER_PANELS`) or a plugin's tile (any
/// other name), with its middle at `x`, `y` (fractions of the monitor's width and height:
/// the same place on every monitor and resolution) and its size.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaverPanel {
    pub panel: String,
    #[serde(default = "Fraction::half")]
    pub x: Fraction,
    #[serde(default = "Fraction::half")]
    pub y: Fraction,
    #[serde(default)]
    pub size: TileSize,
}

// ---------------------------------------------------------------- night light

/// When the night light is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NightSchedule {
    /// From sunset to sunrise, at the place given by `latitude` and `longitude` or else
    /// the place of the time zone (its main city).
    #[default]
    Sunset,
    /// From `from` to `to`.
    Times,
    /// All the time.
    Always,
}

/// `[night_light]`: warmer screen colours in the evening and at night (the compositor's
/// gamma tables), fading in and out.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NightLight {
    pub enabled: bool,
    /// The colour temperature at night, in kelvin: lower is warmer (6500 = no change).
    pub temperature: Bounded<1500, 6500>,
    pub schedule: NightSchedule,
    /// Start and end for `schedule = "times"`.
    pub from: DayTime,
    pub to: DayTime,
    /// Where the sun is watched for `schedule = "sunset"`; without them, the place of
    /// the time zone.
    pub latitude: Option<Latitude>,
    pub longitude: Option<Longitude>,
    /// Minutes it takes to fade in (from the start) and out (until the end).
    pub fade: Bounded<0, 120>,
}

impl Default for NightLight {
    fn default() -> Self {
        Self {
            enabled: false,
            temperature: Bounded::new(4000),
            schedule: NightSchedule::Sunset,
            from: DayTime::new(21, 0),
            to: DayTime::new(7, 0),
            latitude: None,
            longitude: None,
            fade: Bounded::new(30),
        }
    }
}

// ---------------------------------------------------------------- accessibility

/// `[accessibility]`: help for people who see poorly or not at all. High contrast and the
/// text's size are laid over `[theme]` when the file is read ([`Config::apply_accessibility`]),
/// so turning them off brings the chosen look back.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Accessibility {
    /// The colors of the "contrast" scheme and thicker window borders; GTK too.
    pub high_contrast: bool,
    /// The size of text in Jantar and GTK programs, in percent.
    pub text_scale: Bounded<100, 200>,
    /// The shell says what it shows (through Speech Dispatcher).
    pub speech: bool,
    /// How fast: 0 (slowest) to 100, 50 the voice's own speed.
    pub speech_rate: Bounded<0, 100>,
    /// Orca runs with the session and reads the programs' windows.
    pub screen_reader: bool,
    pub magnifier: Magnifier,
}

impl Default for Accessibility {
    fn default() -> Self {
        Self {
            high_contrast: false,
            text_scale: Bounded::new(100),
            speech: false,
            speech_rate: Bounded::new(50),
            screen_reader: false,
            magnifier: Magnifier::default(),
        }
    }
}

/// `[accessibility.magnifier]`: labwc's magnifier, turned on and off with the shortcuts
/// `magnifier`, `zoom-in` and `zoom-out` of `[keys]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Magnifier {
    /// How much larger at first, in percent.
    pub zoom: Bounded<150, 800>,
    /// The whole screen instead of a square around the pointer.
    pub full_screen: bool,
    /// The square's side in pixels.
    pub size: Bounded<100, 2000>,
}

impl Default for Magnifier {
    fn default() -> Self {
        Self {
            zoom: Bounded::new(200),
            full_screen: false,
            size: Bounded::new(400),
        }
    }
}

impl Config {
    /// Lay `[accessibility]` over `[theme]`.
    pub(crate) fn apply_accessibility(&mut self) {
        let a = &self.accessibility;
        if a.high_contrast {
            self.theme.scheme = Scheme::Contrast;
            [self.theme.accent, self.theme.background, self.theme.foreground] = Scheme::Contrast.colors();
        }
        if let Ok(size) = Bounded::try_from(i64::from(self.larger(self.theme.font_size.get()))) {
            self.theme.font_size = size;
        }
    }

    /// A program's own font size (`[term]`, `[amber]`) with `text_scale`. Not laid over the
    /// setting itself: the settings window shows and writes the unscaled one.
    pub fn larger(&self, size: u32) -> u32 {
        (size * self.accessibility.text_scale.get() / 100).min(72)
    }
}

// ---------------------------------------------------------------- keyboard

/// `[keyboard]`: layout and behaviour of the keyboard, applied by the compositor (labwc).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keyboard {
    /// xkb layout(s), e.g. "pl" or "pl,us"; empty = the system's layout.
    pub layout: XkbNames,
    /// xkb variant(s) of `layout`, e.g. "dvorak"; used only with `layout`.
    pub variant: XkbNames,
    /// xkb options, e.g. "grp:alt_shift_toggle" (Alt+Shift switches layouts); empty = the
    /// system's options.
    pub options: XkbNames,
    /// Num Lock on when a keyboard appears (at login, when plugged in).
    pub numlock: bool,
    /// A held key starts repeating after this many milliseconds…
    pub repeat_delay: Bounded<100, 2000>,
    /// …this many times a second.
    pub repeat_rate: Bounded<1, 100>,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layout: XkbNames::default(),
            variant: XkbNames::default(),
            options: XkbNames::default(),
            numlock: true,
            repeat_delay: Bounded::new(600),
            repeat_rate: Bounded::new(25),
        }
    }
}

// ---------------------------------------------------------------- input

/// `[input]`: mice and touchpads, applied by the compositor (labwc, libinput).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    /// Swap the left and right buttons (mice and touchpads).
    pub left_handed: bool,
    /// `[input.mouse]`: mice, trackballs and the like.
    pub mouse: Mouse,
    /// `[input.touchpad]`: a laptop's touchpad.
    pub touchpad: Touchpad,
}

/// `[input.mouse]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mouse {
    /// Pointer speed, -1.0 to 1.0 (0.0: the default).
    pub speed: Speed,
    /// Faster movements take the pointer further (libinput's "adaptive" profile);
    /// off: the pointer moves as far as the hand ("flat").
    pub acceleration: bool,
    /// The content follows the wheel, as on a phone.
    pub natural_scroll: bool,
    /// How far one step of the wheel scrolls (1.0 the usual).
    pub scroll_speed: ScrollFactor,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            speed: Speed::new_unchecked(0.0),
            acceleration: true,
            natural_scroll: false,
            scroll_speed: ScrollFactor::new_unchecked(1.0),
        }
    }
}

/// `[input.touchpad]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Touchpad {
    /// Pointer speed, -1.0 to 1.0 (0.0: the default).
    pub speed: Speed,
    /// Faster movements take the pointer further.
    pub acceleration: bool,
    /// A tap is a click (two fingers: the right button, three: the middle one).
    pub tap: bool,
    /// The content follows the fingers, as on a phone.
    pub natural_scroll: bool,
    /// The touchpad ignores the fingers for a moment while you type.
    pub disable_while_typing: bool,
    /// How far the fingers scroll (1.0 the usual).
    pub scroll_speed: ScrollFactor,
}

impl Default for Touchpad {
    fn default() -> Self {
        Self {
            speed: Speed::new_unchecked(0.0),
            acceleration: true,
            tap: true,
            natural_scroll: false,
            disable_while_typing: true,
            scroll_speed: ScrollFactor::new_unchecked(1.0),
        }
    }
}

// ---------------------------------------------------------------- windows

/// `[windows]`: how the compositor (labwc) draws windows: title bars, borders, its menus
/// and the window switcher.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Windows {
    /// `"jantar"`: made from `[theme]` (scheme and accent, it follows their changes);
    /// `"labwc"`: labwc's built-in look; any other: an installed labwc or Openbox theme of
    /// that name (`/usr/share/themes/<name>/labwc`, `~/.local/share/themes/…`).
    pub theme: String,
    /// Radius of the title bar's top corners, in pixels.
    pub corner_radius: Bounded<0, 16>,
    /// A soft shadow behind windows.
    pub shadows: bool,
    /// Where the title sits in the title bar.
    pub title_align: TitleAlign,
    /// Zones of the screen a window can be dropped on, and which the shortcuts use.
    pub zones: Vec<ZoneSet>,
}

/// The theme of `[windows]` made from Jantar's colors.
pub const WINDOWS_THEME_JANTAR: &str = "jantar";
/// labwc's built-in look.
pub const WINDOWS_THEME_LABWC: &str = "labwc";

impl Default for Windows {
    fn default() -> Self {
        Self {
            theme: WINDOWS_THEME_JANTAR.into(),
            corner_radius: Bounded::new(8),
            shadows: true,
            title_align: TitleAlign::Center,
            zones: ZoneSet::ALL.to_vec(),
        }
    }
}

impl Windows {
    /// The look is made from `[theme]`.
    pub fn follows_theme(&self) -> bool {
        self.theme == WINDOWS_THEME_JANTAR || self.theme.is_empty()
    }
}

/// `[cursor]`: one pointer for labwc (its own and the shapes it draws for programs), GTK
/// (gsettings) and the programs started afterwards (`XCURSOR_THEME`, `XCURSOR_SIZE`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cursor {
    /// An installed cursor theme (`/usr/share/icons/<name>/cursors`); empty or not installed:
    /// labwc's and the programs' own default.
    pub theme: CursorThemeName,
    /// Size in logical pixels.
    pub size: Bounded<16, 128>,
}

/// The default cursor theme: Breeze's, white, as KDE's and Qt's programs show it.
pub const CURSOR_THEME_DEFAULT: &str = "breeze_cursors";

impl Default for Cursor {
    fn default() -> Self {
        Self {
            theme: CursorThemeName::try_from(CURSOR_THEME_DEFAULT.to_owned()).unwrap_or_default(),
            size: Bounded::new(24),
        }
    }
}

/// Parts of the screen for windows (labwc's regions): dragging a window with a modifier
/// key held shows the one whose middle is nearest to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZoneSet {
    /// Three columns.
    Thirds,
    /// Two thirds at the left or at the right.
    TwoThirds,
    /// The four corners.
    Quarters,
}

/// A zone: its name (that of the action of [`KEY_ACTIONS`] which moves a window there, if
/// there is one), then x, y, width and height in percent (labwc reads whole numbers).
pub type Zone = (&'static str, [u8; 4]);

impl ZoneSet {
    pub const ALL: [ZoneSet; 3] = [ZoneSet::Thirds, ZoneSet::TwoThirds, ZoneSet::Quarters];

    /// The name in `jantar.toml`.
    pub fn name(self) -> &'static str {
        match self {
            ZoneSet::Thirds => "thirds",
            ZoneSet::TwoThirds => "two-thirds",
            ZoneSet::Quarters => "quarters",
        }
    }

    pub fn zones(self) -> &'static [Zone] {
        match self {
            ZoneSet::Thirds => &[
                ("third-left", [0, 0, 33, 100]),
                ("third-center", [33, 0, 34, 100]),
                ("third-right", [67, 0, 33, 100]),
            ],
            ZoneSet::TwoThirds => &[
                ("two-thirds-left", [0, 0, 67, 100]),
                ("two-thirds-right", [33, 0, 67, 100]),
            ],
            ZoneSet::Quarters => &[
                ("quarter-top-left", [0, 0, 50, 50]),
                ("quarter-top-right", [50, 0, 50, 50]),
                ("quarter-bottom-left", [0, 50, 50, 50]),
                ("quarter-bottom-right", [50, 50, 50, 50]),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleAlign {
    Left,
    #[default]
    Center,
    Right,
}

impl TitleAlign {
    pub const ALL: [TitleAlign; 3] = [TitleAlign::Left, TitleAlign::Center, TitleAlign::Right];

    /// The name in `jantar.toml`.
    pub fn name(self) -> &'static str {
        match self {
            TitleAlign::Left => "left",
            TitleAlign::Center => "center",
            TitleAlign::Right => "right",
        }
    }
}

// ---------------------------------------------------------------- amber (file manager)

/// The column amber's panels are sorted by when they open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AmberSort {
    #[default]
    Name,
    /// The extension (then the name).
    Ext,
    Size,
    /// The modification time.
    Date,
}

impl AmberSort {
    pub const ALL: [AmberSort; 4] = [AmberSort::Name, AmberSort::Ext, AmberSort::Size, AmberSort::Date];

    /// The name in `jantar.toml`.
    pub fn name(self) -> &'static str {
        match self {
            AmberSort::Name => "name",
            AmberSort::Ext => "ext",
            AmberSort::Size => "size",
            AmberSort::Date => "date",
        }
    }
}

/// `[amber]`: the file manager (`jantar-amber`); it follows changes of the file while open.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Amber {
    /// One panel instead of two when it starts (Ctrl+P switches).
    pub single: bool,
    /// Show hidden files (names starting with a dot; Ctrl+H switches).
    pub hidden: bool,
    pub sort: AmberSort,
    /// Sort from the largest/newest/last name down.
    pub sort_reverse: bool,
    /// The size of the text in points; 0 = the theme's `font_size`.
    pub font_size: Bounded<0, 72>,
    /// Ask before moving files to the Trash (F8, Delete).
    pub confirm_trash: bool,
    /// Ask before quitting (Ctrl+Q); the question's "Do not ask again" turns it off.
    pub confirm_quit: bool,
    /// Open the tabs and folders of the last session (kept in `~/.local/state/jantar/`).
    pub remember: bool,
    /// Favourite folders (Ctrl+D), in order: `~/...` or absolute paths.
    pub favourites: Vec<String>,
    /// The programs for 7z and RAR archives (ZIP and tar need none).
    pub archivers: AmberArchivers,
    /// Plugins' columns shown in the panels, in order: `"<plugin>.<column>"`.
    pub columns: Vec<String>,
    /// The Size column.
    pub size_column: bool,
    /// The Modified column (left out anyway when a panel is too narrow for it).
    pub date_column: bool,
    /// Column widths in characters, as dragged at their heads: `size`, `date` or a
    /// plugin's `"<plugin>.<column>"`; a column not here has its usual width.
    pub widths: std::collections::BTreeMap<String, u32>,
    /// The sidebar on the left: places, drives and what the file under the cursor is
    /// (Ctrl+B switches).
    pub sidebar: bool,
    /// Servers connected to lately, newest first (`sftp://user@host/path`, …); amber
    /// keeps them (never passwords), at most [`AMBER_SERVERS`].
    pub servers: Vec<String>,
    /// How the panels show a folder when amber starts (Alt+I switches the active one).
    pub view: AmberView,
    /// The size of the icons and thumbnails in the icon view, in logical pixels.
    pub icon_size: Bounded<48, 256>,
    /// Small pictures of images instead of icons in the icon view.
    pub thumbnails: bool,
    /// Own shortcuts, by the command's name: `rename = "F2"`, several separated by
    /// spaces, `""` for none. They replace all the usual ones of that command.
    pub keys: std::collections::BTreeMap<String, String>,
}

/// `[amber] view`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AmberView {
    #[default]
    List,
    Icons,
}

/// How many servers `[amber] servers` keeps.
pub const AMBER_SERVERS: usize = 10;

/// The narrowest and widest a column of `[amber] widths` is drawn, in characters.
pub const AMBER_WIDTH_MIN: u32 = 3;
pub const AMBER_WIDTH_MAX: u32 = 60;

/// `[amber.archivers]`: a program name looked up in PATH, or a path (`~/...` allowed).
/// Empty = the usual names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AmberArchivers {
    /// 7-Zip: reads and makes .7z, also reads .rar without unrar.
    pub sevenzip: String,
    /// Reads .rar.
    pub unrar: String,
    /// Makes .rar.
    pub rar: String,
}

impl Default for AmberArchivers {
    fn default() -> Self {
        Self {
            sevenzip: "7z".into(),
            unrar: "unrar".into(),
            rar: "rar".into(),
        }
    }
}

impl AmberArchivers {
    /// 7-Zip as set, else the first of its usual names found.
    pub fn sevenzip_path(&self) -> Option<std::path::PathBuf> {
        find_program(&self.sevenzip, &["7z", "7zz", "7za"])
    }

    pub fn unrar_path(&self) -> Option<std::path::PathBuf> {
        find_program(&self.unrar, &["unrar"])
    }

    pub fn rar_path(&self) -> Option<std::path::PathBuf> {
        find_program(&self.rar, &["rar"])
    }
}

/// A program: `setting` as a path (`~/` allowed) or a name looked up in PATH. An empty
/// setting, or the first usual name, tries all of `names` in turn.
pub fn find_program(setting: &str, names: &[&str]) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    let setting = setting.trim();
    let runnable = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if setting.contains('/') {
        let path = match setting.strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(PathBuf::from)?.join(rest),
            None => PathBuf::from(setting),
        };
        return runnable(&path).then_some(path);
    }
    let path = std::env::var_os("PATH")?;
    let tried: Vec<&str> = if setting.is_empty() || names.first() == Some(&setting) {
        names.to_vec()
    } else {
        vec![setting]
    };
    tried.iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|p| runnable(p))
    })
}

impl Default for Amber {
    fn default() -> Self {
        Self {
            single: false,
            hidden: false,
            sort: AmberSort::Name,
            sort_reverse: false,
            font_size: Bounded::new(0),
            confirm_trash: true,
            confirm_quit: true,
            remember: true,
            favourites: Vec::new(),
            archivers: AmberArchivers::default(),
            columns: Vec::new(),
            size_column: true,
            date_column: true,
            widths: std::collections::BTreeMap::new(),
            sidebar: true,
            servers: Vec::new(),
            view: AmberView::List,
            icon_size: Bounded::new(96),
            thumbnails: true,
            keys: std::collections::BTreeMap::new(),
        }
    }
}

// ---------------------------------------------------------------- virtual desktops

/// `[desktops]`: the virtual desktops (workspaces) of the compositor (labwc).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Desktops {
    /// How many desktops.
    pub count: Bounded<1, 12>,
    /// Their names, in order; a missing or empty one is the desktop's number.
    pub names: Vec<DesktopName>,
    /// The compositor shows the desktop's name for a moment when it changes.
    pub popup: bool,
    /// The keys that switch desktops.
    pub keys: DesktopKeys,
    /// Scrolling over the wallpaper switches to the previous / next desktop.
    pub wheel: bool,
    /// The wheel (over the wallpaper or the desktops widget) goes from the last desktop to the
    /// first and back; off, it stops at either end.
    pub wheel_wrap: bool,
}

impl Default for Desktops {
    fn default() -> Self {
        Self {
            count: Bounded::new(4),
            names: Vec::new(),
            popup: true,
            keys: DesktopKeys::Ctrl,
            wheel: true,
            wheel_wrap: true,
        }
    }
}

impl Desktops {
    /// The name of desktop `index` (from 0): its own one, or `None` for its number.
    pub fn name(&self, index: usize) -> Option<&str> {
        self.names
            .get(index)
            .map(DesktopName::as_str)
            .filter(|n| !n.is_empty())
    }
}

/// Keys that switch desktops (with Shift: send the focused window there).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DesktopKeys {
    /// Ctrl+F1…F12 (owner's choice, 2026-12-12).
    #[default]
    Ctrl,
    /// Super+1…9 (and 0 for the tenth).
    Super,
    /// No keys.
    Off,
}

// ---------------------------------------------------------------- keys

/// The actions `[keys]` gives a key, with their default keys (labwc syntax). The quake
/// terminal's key is `[term.quake] key`, the desktops' ones `[desktops] keys`.
pub const KEY_ACTIONS: &[(&str, &str)] = &[
    ("terminal", "W-Return"),
    ("menu", "W-space"),
    ("run", "A-F2"),
    ("files", "W-e"),
    ("lock", "W-l"),
    ("reload", "W-S-r"),
    ("screenshot", "Print"),
    ("screenshot-area", "S-Print"),
    ("next-window", "A-Tab"),
    ("previous-window", "A-S-Tab"),
    ("close", "A-F4"),
    ("maximize", "W-a"),
    ("window-menu", "A-space"),
    ("snap-left", "W-Left"),
    ("snap-right", "W-Right"),
    ("snap-up", "W-Up"),
    ("snap-down", "W-Down"),
    ("third-left", "W-C-Left"),
    ("third-center", "W-C-Down"),
    ("third-right", "W-C-Right"),
    ("two-thirds-left", "W-S-Left"),
    ("two-thirds-right", "W-S-Right"),
    ("magnifier", "W-m"),
    ("zoom-in", "W-equal"),
    ("zoom-out", "W-minus"),
    // As in GNOME, so someone who cannot see the screen may know it already.
    ("speech", "W-A-s"),
    ("speak-status", "W-A-w"),
];

/// `[keys]`: `<action> = "<key>"` for the actions of [`KEY_ACTIONS`] (`""` = no key; a
/// missing one keeps its default) and `[[keys.custom]]`, keys that run a command.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "RawKeys")]
pub struct Keys {
    /// The key of every action of `KEY_ACTIONS`, in its order.
    bound: Vec<Option<KeyCombo>>,
    pub custom: Vec<CustomKey>,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            bound: KEY_ACTIONS
                .iter()
                .map(|(_, key)| Some(KeyCombo::new_unchecked(key)))
                .collect(),
            custom: Vec::new(),
        }
    }
}

impl Keys {
    /// The key of action `id`, if it has one.
    pub fn get(&self, id: &str) -> Option<&KeyCombo> {
        let index = KEY_ACTIONS.iter().position(|(a, _)| *a == id)?;
        self.bound.get(index)?.as_ref()
    }

    /// Every action with its key.
    pub fn actions(&self) -> impl Iterator<Item = (&'static str, Option<&KeyCombo>)> {
        KEY_ACTIONS
            .iter()
            .zip(&self.bound)
            .map(|((id, _), key)| (*id, key.as_ref()))
    }
}

/// The default key of action `id` of [`KEY_ACTIONS`].
pub fn default_key(id: &str) -> Option<&'static str> {
    KEY_ACTIONS.iter().find(|(a, _)| *a == id).map(|(_, key)| *key)
}

#[derive(Deserialize)]
struct RawKeys {
    #[serde(default)]
    custom: Vec<CustomKey>,
    #[serde(flatten)]
    actions: std::collections::BTreeMap<String, String>,
}

impl TryFrom<RawKeys> for Keys {
    type Error = String;

    fn try_from(raw: RawKeys) -> Result<Self, String> {
        let mut keys = Keys::default();
        let mut given = vec![false; KEY_ACTIONS.len()];
        for (id, key) in raw.actions {
            let Some(index) = KEY_ACTIONS.iter().position(|(a, _)| *a == id) else {
                let known: Vec<&str> = KEY_ACTIONS.iter().map(|(a, _)| *a).collect();
                return Err(format!(
                    "unknown action \"{id}\" in [keys] (known: {}, custom)",
                    known.join(", ")
                ));
            };
            keys.bound[index] = if key.is_empty() {
                None
            } else {
                Some(KeyCombo::try_from(key).map_err(|e| format!("[keys] {id}: {e}"))?)
            };
            given[index] = true;
        }
        // A key someone chose is not taken away by another action's default, such as that of
        // an action new in this version.
        let chosen: Vec<String> = keys
            .bound
            .iter()
            .zip(&given)
            .filter(|(_, given)| **given)
            .filter_map(|(key, _)| key.as_ref())
            .chain(raw.custom.iter().map(|c| &c.key))
            .map(KeyCombo::normalized)
            .collect();
        for (key, given) in keys.bound.iter_mut().zip(given) {
            if !given && key.as_ref().is_some_and(|k| chosen.contains(&k.normalized())) {
                *key = None;
            }
        }
        for c in &raw.custom {
            if c.command.trim().is_empty() {
                return Err(format!(
                    "[[keys.custom]] {}: the command is empty",
                    c.key.as_str()
                ));
            }
        }
        keys.custom = raw.custom;
        Ok(keys)
    }
}

/// `[[keys.custom]]`: a key that runs a command (labwc runs it without a shell).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomKey {
    pub key: KeyCombo,
    pub command: String,
    /// Shown in the settings; empty = the command.
    #[serde(default)]
    pub name: String,
}

// ---------------------------------------------------------------- terminal

/// Shape of the text cursor in jantar-term (programs may change it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    #[default]
    Block,
    Beam,
    Underline,
}

/// `[term]`: jantar-term, the terminal.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Term {
    /// Font family (fontconfig); "monospace" is the system's monospace font.
    pub font: String,
    /// Font size in logical pixels.
    pub font_size: Bounded<6, 72>,
    /// Opacity of the background (text stays opaque).
    pub opacity: Opacity,
    /// Lines kept above the screen.
    pub scrollback: Bounded<0, 100_000>,
    /// Program started in a new tab; empty = the user's login shell.
    pub shell: String,
    /// Space around the text, logical pixels.
    pub padding: Bounded<0, 64>,
    /// The color scheme: a built-in one (`BUILTIN_TERM_SCHEMES`) or one of `schemes`.
    pub colors: String,
    /// The user's own color schemes, by id: `[term.schemes.<id>]`.
    pub schemes: std::collections::BTreeMap<String, crate::TermScheme>,
    pub cursor: CursorShape,
    /// A blinking cursor wakes the terminal twice a second while it has focus.
    pub cursor_blink: bool,
    /// The window flashes when a program rings the bell.
    pub visual_bell: bool,
    /// Start with the session, as a minimized window (F12 and new windows are then instant).
    pub autostart: bool,
    /// A window shows its tab bar (with "+") with one tab too; false = from two tabs on.
    /// The quake terminal always shows it.
    pub tab_bar_always: bool,
    /// What is selected with the mouse also goes to the clipboard (not only to the
    /// primary selection pasted with the middle button).
    pub copy_on_select: bool,
    /// Ask before pasting text of several lines into a program that would run each line
    /// at once (one without bracketed paste).
    pub confirm_multiline_paste: bool,
    /// Size of a new window, in characters.
    pub columns: Bounded<20, 500>,
    pub rows: Bounded<5, 200>,
    pub quake: Quake,
}

/// `[term.quake]`: the terminal that slides down from the top of the screen (F12).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Quake {
    /// The key that shows and hides it (labwc syntax, e.g. "F12" or "W-grave").
    pub key: KeyCombo,
    /// Height and width in percent of the monitor.
    pub height: Bounded<10, 100>,
    pub width: Bounded<20, 100>,
    /// Monitor by name (e.g. "DP-1"); empty = where the focus is (the compositor's choice).
    pub output: String,
    /// Slide in and out this long; 0 = appear at once.
    pub animation_ms: Bounded<0, 1000>,
    /// Hide when another window takes the keyboard.
    pub hide_on_focus_loss: bool,
}

impl Default for Quake {
    fn default() -> Self {
        Self {
            key: KeyCombo::new_unchecked("F12"),
            height: Bounded::new(45),
            width: Bounded::new(100),
            output: String::new(),
            animation_ms: Bounded::new(160),
            hide_on_focus_loss: false,
        }
    }
}

impl Default for Term {
    fn default() -> Self {
        Self {
            font: "monospace".into(),
            font_size: Bounded::new(14),
            opacity: Opacity::new_unchecked(0.9),
            scrollback: Bounded::new(3000),
            shell: String::new(),
            padding: Bounded::new(8),
            colors: crate::DEFAULT_TERM_SCHEME.into(),
            schemes: Default::default(),
            cursor: CursorShape::Block,
            cursor_blink: false,
            visual_bell: true,
            autostart: true,
            tab_bar_always: true,
            copy_on_select: false,
            confirm_multiline_paste: true,
            columns: Bounded::new(90),
            rows: Bounded::new(26),
            quake: Quake::default(),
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
            enabled: true,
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
    /// Rounded corners of the bar (logical px; 0 = square).
    pub radius: Bounded<0, 48>,
    /// The wallpaper behind the bar, blurred (radius in logical px; 0 = off). The
    /// compositor cannot blur, so it is the shell's own wallpaper: windows under a hidden
    /// panel are not blurred.
    pub blur: Bounded<0, 40>,
    /// The accent line on the bar's side facing the screen.
    pub line: bool,
    /// The panel fades out when the pointer leaves it (windows get its room) and comes
    /// back when the pointer reaches the screen edge.
    pub autohide: bool,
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
            // A floating look by default (owner's decision 2026-12-11).
            length: Length::Percent(95.0),
            align: Align::Center,
            opacity: Opacity::new_unchecked(0.7),
            radius: Bounded::new(5),
            blur: Bounded::new(0),
            line: false,
            autohide: false,
            outputs: Outputs::Primary,
            magnify: Magnify::default(),
            widgets: [
                "launcher",
                "pinned",
                "tasklist",
                "spacer",
                "desktops",
                "tray",
                "clipboard",
                "disks",
                "volume",
                "bluetooth",
                "network",
                "battery",
                "clock",
                "notifications",
            ]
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
    pub launcher: LauncherSettings,
    pub clock: ClockSettings,
    pub pinned: PinnedSettings,
    pub tasklist: TasklistSettings,
    pub battery: BatterySettings,
    pub clipboard: ClipboardSettings,
}

/// `[panel.widget.clipboard]`: pictures in the clipboard history (kept in memory only).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipboardSettings {
    /// Copied pictures are kept, not only texts.
    pub images: bool,
    /// At most this many; the oldest go first.
    pub max_images: Bounded<1, 10>,
    /// All of them together, in megabytes of memory; a larger one is not kept.
    pub max_mb: Bounded<1, 200>,
}

impl ClipboardSettings {
    pub fn max_bytes(&self) -> usize {
        self.max_mb.get() as usize * 1_000_000
    }
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            images: true,
            max_images: Bounded::new(5),
            max_mb: Bounded::new(20),
        }
    }
}

/// `[panel.widget.launcher]`: the application menu button.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LauncherSettings {
    /// The logo's size (logical px). Bigger than the panel's thickness, it sticks out
    /// towards the screen.
    pub size: Bounded<16, 128>,
    /// "Jantar" next to the logo (horizontal panels).
    pub label: bool,
    /// The menu's search also finds files in the home folder, by name.
    pub files: bool,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            size: Bounded::new(52),
            label: false,
            files: true,
        }
    }
}

/// `[panel.widget.battery]`: the battery (hidden on computers without one).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BatterySettings {
    /// The percentage next to the icon.
    pub percent: bool,
    /// Below this charge (percent) the icon turns to the accent colour and a notification
    /// warns; another, urgent one at `critical`.
    pub low: Bounded<1, 50>,
    pub critical: Bounded<1, 50>,
}

impl Default for BatterySettings {
    fn default() -> Self {
        Self {
            percent: true,
            low: Bounded::new(10),
            critical: Bounded::new(5),
        }
    }
}

/// `[panel.widget.tasklist]`: the window list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TasklistSettings {
    /// Window titles next to the icons (only icons when false or when space is short).
    pub titles: bool,
    /// Which windows a panel lists.
    pub outputs: TaskOutputs,
    /// Widest button, logical px.
    pub max_width: Bounded<48, 600>,
    /// Windows of pinned programs only at their pinned icon, not in the list ("dock").
    pub hide_pinned: bool,
    /// Which virtual desktops' windows a panel lists.
    pub desktop: TaskDesktops,
}

impl Default for TasklistSettings {
    fn default() -> Self {
        Self {
            titles: true,
            outputs: TaskOutputs::All,
            max_width: Bounded::new(200),
            hide_pinned: false,
            desktop: TaskDesktops::Current,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskOutputs {
    /// Every window, on every panel (owner's choice, 2026-12-05).
    #[default]
    All,
    /// The windows on the panel's own monitor.
    Current,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskDesktops {
    /// The windows of the current desktop (owner's choice, 2026-12-12).
    #[default]
    Current,
    /// The windows of every desktop.
    All,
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
