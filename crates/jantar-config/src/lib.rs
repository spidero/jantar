//! Jantar configuration: the whole environment is configured by a single file,
//! `~/.config/jantar/jantar.toml`.
//!
//! - Every setting has a default, so an empty (or missing) file gives a working desktop.
//! - Values are validated while parsing, so errors point to a line and column.
//! - Unknown keys are errors (typos must not be silently ignored); unknown widget
//!   names are only warnings, because plugins may add widgets later.

pub mod edit;
mod error;
mod gradient;
mod kiosk;
mod locale;
pub mod plugin_manifest;
mod schema;
pub mod secrets;
mod term_schemes;
pub mod time;
mod values;
mod wallpapers;

use std::path::{Path, PathBuf};

#[cfg(feature = "runtime")]
pub mod logger;
#[cfg(feature = "runtime")]
pub mod watch;

pub use error::ConfigError;
pub use gradient::{
    GRADIENT_PRESETS, Gradient, GradientColors, GradientKind, GradientPainter, MAX_GRADIENT_COLORS,
};
pub use kiosk::{Browser, KioskError, installed_browsers};
pub use locale::{Lang, full_date, month_name};
pub use schema::*;
pub use term_schemes::{
    BUILTIN_TERM_SCHEMES, DEFAULT_TERM_SCHEME, TermScheme, builtin_term_scheme, luma, mix, shade,
};
pub use values::{
    Bounded, Color, CursorThemeName, DayTime, DesktopName, Fraction, Interval, KeyCombo, Latitude, Length,
    Longitude, Opacity, Scale, ScrollFactor, Speed, TimeFormat, XkbNames,
};
pub use wallpapers::{
    DEFAULT_SET, SLIDESHOW_SUBDIR, SlideshowSource, WallpaperSet, slideshow_source, slideshow_source_among,
    wallpaper_set_dirs, wallpaper_sets,
};

/// Schema version written by this build.
pub const SCHEMA_VERSION: u32 = 1;

/// Panels built into the screensaver. Other names are plugins (their tiles).
pub const SAVER_PANELS: &[&str] = &["clock", "date", "calendar", "battery"];

/// Widgets built into the shell. Other names are Lua plugins.
pub const BUILTIN_WIDGETS: &[&str] = &[
    "launcher",
    "pinned",
    "tasklist",
    "spacer",
    "desktops",
    "tray",
    "clipboard",
    "disks",
    "network",
    "volume",
    "bluetooth",
    "battery",
    "clock",
    "notifications",
    "screen-keyboard",
];

/// A plugin name: 1-64 ASCII letters, digits, `-` and `_` (`<name>.lua`).
pub fn is_plugin_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A new id for one more tile of a plugin with `multiple = true`: the time in
/// milliseconds, base 36 (unlikely ever to be given again, so a removed tile's data is
/// not picked up by a later one); also a valid plugin data file name.
pub fn new_tile_id(tiles: &[Tile]) -> String {
    let mut n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    loop {
        let id = base36(n);
        if !tiles.iter().any(|t| t.id.as_deref() == Some(id.as_str())) {
            return id;
        }
        n += 1;
    }
}

fn base36(mut n: u128) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A successfully loaded configuration together with non-fatal warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
}

/// Default location: `$XDG_CONFIG_HOME/jantar/jantar.toml`, falling back to `~/.config`.
pub fn default_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("jantar.toml"))
}

/// Directory holding `jantar.toml`; relative paths in the file are resolved against it.
pub fn config_dir() -> Option<PathBuf> {
    Some(xdg_config_home()?.join("jantar"))
}

fn xdg_config_home() -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(home_dir()?.join(".config")),
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// How a path is written to `jantar.toml`: `~/...` under the home directory (so the file
/// stays portable between machines), otherwise as is.
pub fn portable_path(path: &Path) -> String {
    portable_path_in(path, home_dir().as_deref())
}

fn portable_path_in(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A per-display file in `$XDG_RUNTIME_DIR`: `<prefix>.<display>.<ext>`, so shells on
/// different Wayland displays of one user do not collide.
pub fn runtime_file(prefix: &str, ext: &str) -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    // A display may be given as an absolute path; keep only its file name.
    let display = display.rsplit('/').next().unwrap_or("wayland-0");
    Some(PathBuf::from(runtime).join(format!("{prefix}.{display}.{ext}")))
}

/// Load the configuration from `path`. A missing file is not an error: defaults are used.
pub fn load(path: &Path) -> Result<Loaded, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(|e| e.with_path(path)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Loaded {
            config: Config::default(),
            warnings: Vec::new(),
        }),
        Err(e) => Err(ConfigError::io(path, &e)),
    }
}

/// Parse configuration text.
pub fn parse(text: &str) -> Result<Loaded, ConfigError> {
    let mut config: Config = toml::from_str(text).map_err(|e| ConfigError::from_toml(&e, text))?;
    if config.version != SCHEMA_VERSION {
        return Err(ConfigError::message(format!(
            "unsupported schema version {} (this build understands version {SCHEMA_VERSION})",
            config.version
        )));
    }
    config.apply_accessibility();
    let warnings = config.warnings();
    Ok(Loaded { config, warnings })
}

/// Resolve a path written in the config file: `~/...` is relative to the home directory,
/// other relative paths to the config directory. Empty means "not set".
pub fn resolve_path(value: &str, config_dir: &Path) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if value == "~" {
        return home_dir();
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return home_dir().map(|h| h.join(rest));
    }
    Some(config_dir.join(value))
}

/// File extensions of wallpaper images (decoded by the shell: JPEG, PNG, WebP).
pub const IMAGE_EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// Image files directly in `dir` (no subdirectories), sorted: the slideshow's images and
/// the thumbnails shown by jantar-settings.
pub fn wallpaper_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| match e.file_type() {
            Ok(t) if t.is_file() => true,
            // A link counts only when it leads to a file (not a directory or nowhere).
            Ok(t) if t.is_symlink() => std::fs::metadata(e.path()).is_ok_and(|m| m.is_file()),
            _ => false,
        })
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        })
        .collect();
    files.sort();
    files
}

/// `XDG_PICTURES_DIR` from the environment or `user-dirs.dirs`, else `~/Pictures`.
pub fn pictures_dir() -> Option<PathBuf> {
    xdg_user_dir("XDG_PICTURES_DIR", "Pictures")
}

/// `XDG_DESKTOP_DIR` from the environment or `user-dirs.dirs`, else `~/Desktop`.
pub fn desktop_dir() -> Option<PathBuf> {
    xdg_user_dir("XDG_DESKTOP_DIR", "Desktop")
}

/// `XDG_DOWNLOAD_DIR` from the environment or `user-dirs.dirs`, else `~/Downloads`.
pub fn download_dir() -> Option<PathBuf> {
    xdg_user_dir("XDG_DOWNLOAD_DIR", "Downloads")
}

/// A folder of `user-dirs.dirs` by its key (`XDG_MUSIC_DIR`, …), from the environment
/// or that file, else `~/<fallback>`.
pub fn xdg_user_dir(key: &str, fallback: &str) -> Option<PathBuf> {
    let home = home_dir()?;
    if let Some(dir) = std::env::var_os(key).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::fs::read_to_string(xdg_config_home()?.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| user_dir(&text, key, &home))
        .or_else(|| Some(home.join(fallback)))
}

/// Read one entry of `user-dirs.dirs` (lines like `XDG_PICTURES_DIR="$HOME/Pictures"`).
fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    text.lines().find_map(|line| {
        let value = line
            .trim()
            .strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')?
            .trim();
        let value = value.strip_prefix('"')?.strip_suffix('"')?;
        if let Some(rest) = value.strip_prefix("$HOME") {
            let rest = rest.trim_start_matches('/');
            // "$HOME/" alone means the directory is disabled (it points at home).
            return (!rest.is_empty()).then(|| home.join(rest));
        }
        value.starts_with('/').then(|| PathBuf::from(value))
    })
}

#[cfg(test)]
mod tests;
