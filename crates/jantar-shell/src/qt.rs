//! Qt programs in Jantar's colours (`[theme] qt`).
//!
//! Qt reads the colours of KDE from a `kdeglobals` file, with the theme built into it or with
//! Plasma's own where that is installed. The shell writes such a file of its own, in a folder
//! that jantar-session puts first in `XDG_CONFIG_DIRS`: nothing of the user's is changed, and
//! Plasma, the other session on the computer, does not see it. A program reads it when it
//! starts.
//!
//! A `~/.config/kdeglobals` left by Plasma comes before it. For KDE's library ours wins all
//! the same (groups marked `[$i]`, "immutable", cannot be replaced); the theme built into Qt
//! knows no such mark and takes Plasma's.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use jantar_config::{Color, Theme};

/// Where the file goes; jantar-session knows this place too.
fn path() -> Option<PathBuf> {
    Some(jantar_xdg::dirs::state_home()?.join("jantar/qt/kdeglobals"))
}

/// What jantar-session sets for Qt to read the file, besides `XDG_CONFIG_DIRS`.
pub const SESSION_VARS: [&str; 2] = ["QT_QPA_PLATFORMTHEME", "KDE_SESSION_VERSION"];

/// Whether jantar-session told Qt about our file (not where the user chose Qt's theme).
pub fn in_session() -> bool {
    let first = std::env::var_os("XDG_CONFIG_DIRS").and_then(|d| std::env::split_paths(&d).next());
    first.is_some() && first.as_deref() == path().as_deref().and_then(Path::parent)
}

/// `jantar-shell qt-colors`: jantar-session runs it before anything else starts, and tells Qt
/// about the file when it is there afterwards. Only here it goes away: programs of a session
/// that was told would be left without any colours.
pub fn main() -> std::process::ExitCode {
    let config = jantar_config::default_path()
        .and_then(|p| crate::read_config(&p).ok())
        .unwrap_or_default();
    let done = path().map_or(Ok(()), |path| {
        if config.theme.qt {
            write(&config.theme, &path)
        } else {
            remove(&path)
        }
    });
    if let Err(e) = done {
        eprintln!("jantar-shell qt-colors: {e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

/// The theme changed: the file too, also when Qt is not to follow any more from the next
/// login, as long as this session's programs read it.
pub fn follow(theme: &Theme) {
    let Some(path) = path() else { return };
    if (theme.qt || path.exists())
        && let Err(e) = write(theme, &path)
    {
        log::warn!("{}: {e}", path.display());
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn write(theme: &Theme, path: &Path) -> io::Result<()> {
    let text = kdeglobals(theme, icons(theme));
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// Icons that can be seen on the background; Qt itself takes breeze, made for a light one.
fn icons(theme: &Theme) -> Option<&'static str> {
    let name = if dark(theme) { "breeze-dark" } else { "breeze" };
    let installed = |d: &PathBuf| d.join("icons").join(name).join("index.theme").is_file();
    jantar_xdg::dirs::data_dirs()
        .iter()
        .any(installed)
        .then_some(name)
}

/// A dark look, also with colours of one's own.
fn dark(theme: &Theme) -> bool {
    let (black, white) = (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255));
    theme.background.contrast(white) > theme.background.contrast(black)
}

fn mix(a: Color, b: Color, part: f32) -> Color {
    let one = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
    Color::rgb(one(a.r, b.r), one(a.g, b.g), one(a.b, b.b))
}

/// `color`, moved towards the text's until it can be read on `ground`.
fn readable(color: Color, ground: Color, text: Color) -> Color {
    (0..=10)
        .map(|i| mix(color, text, i as f32 / 10.0))
        .find(|c| c.contrast(ground) >= 4.5)
        .unwrap_or(text)
}

fn kdeglobals(theme: &Theme, icons: Option<&str>) -> String {
    let dark = dark(theme);
    let flat = |c: Color| Color::rgb(c.r, c.g, c.b);
    let (window, text) = (flat(theme.background), flat(theme.foreground));
    let accent = flat(theme.accent);
    // Lists and text fields: a step away from the window.
    let far = if dark {
        Color::rgb(0, 0, 0)
    } else {
        Color::rgb(255, 255, 255)
    };
    let view = mix(window, far, if dark { 0.25 } else { 0.6 });
    let raised = mix(window, text, if dark { 0.1 } else { 0.05 });
    let groups = [
        ("Window", window, text),
        ("View", view, text),
        ("Button", raised, text),
        ("Selection", accent, flat(theme.on_accent())),
        ("Tooltip", raised, text),
        ("Header", window, text),
        ("Header][Inactive", window, text),
        ("Complementary", window, text),
    ];
    let mut out = String::from(
        "# Written by jantar-shell from [theme] of jantar.toml, for Qt programs; changes are lost.\n",
    );
    if let Some(icons) = icons {
        let _ = write!(out, "[Icons]\nTheme={icons}\n");
    }
    out.push_str("[General]\nColorScheme=Jantar\nColorScheme[$i]=Jantar\n");
    // Once for the theme built into Qt, which reads no marks, and once for KDE's library.
    for mark in ["", "[$i]"] {
        for (name, ground, text) in groups {
            let _ = writeln!(out, "[Colors:{name}]{mark}");
            let mut line = |key: &str, c: Color| {
                let _ = writeln!(out, "{key}={},{},{}", c.r, c.g, c.b);
            };
            let read = |c: Color| readable(c, ground, text);
            line("BackgroundNormal", ground);
            line("BackgroundAlternate", mix(ground, text, 0.05));
            line("ForegroundNormal", text);
            line("ForegroundInactive", read(mix(text, ground, 0.35)));
            line("ForegroundActive", read(accent));
            line("ForegroundLink", read(accent));
            line("ForegroundVisited", read(Color::rgb(155, 89, 182)));
            line("ForegroundNegative", read(Color::rgb(218, 68, 83)));
            line("ForegroundNeutral", read(Color::rgb(246, 116, 0)));
            line("ForegroundPositive", read(Color::rgb(39, 174, 96)));
            line("DecorationFocus", accent);
            line("DecorationHover", accent);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_config::Scheme;

    fn theme(scheme: Scheme) -> Theme {
        let [accent, background, foreground] = scheme.colors();
        Theme {
            scheme,
            accent,
            background,
            foreground,
            ..Theme::default()
        }
    }

    #[test]
    fn every_scheme_can_be_read() {
        for scheme in Scheme::ALL {
            let text = kdeglobals(&theme(scheme), None);
            let mut ground = None;
            for line in text.lines() {
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let Ok(rgb) = value.split(',').map(str::parse).collect::<Result<Vec<u8>, _>>() else {
                    continue;
                };
                let c = Color::rgb(rgb[0], rgb[1], rgb[2]);
                match key {
                    "BackgroundNormal" => ground = Some(c),
                    k if k.starts_with("Foreground") => {
                        let contrast = c.contrast(ground.expect("the ground comes first"));
                        assert!(contrast >= 3.0, "{scheme:?} {key}: {contrast}");
                    }
                    _ => {}
                }
            }
        }
        assert!(dark(&theme(Scheme::Dark)) && !dark(&theme(Scheme::Light)));
    }

    #[test]
    fn the_file_comes_and_goes() {
        let dir = std::env::temp_dir().join(format!("jantar-qt-{}", std::process::id()));
        let path = dir.join("qt/kdeglobals");
        let theme = theme(Scheme::Dark);
        write(&theme, &path).expect("written");
        let text = std::fs::read_to_string(&path).expect("there");
        assert_eq!(text.matches("[Colors:Window]\n").count(), 1);
        assert_eq!(text.matches("[Colors:Window][$i]\n").count(), 1);
        remove(&path).expect("removed");
        assert!(!path.exists());
        remove(&path).expect("nothing to remove");
        let _ = std::fs::remove_dir_all(dir);
    }
}
