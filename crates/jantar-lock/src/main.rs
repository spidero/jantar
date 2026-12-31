//! jantar-lock: Jantar's screen locker.
//!
//!   jantar-lock          lock now; returns when unlocked (exit 0); 2 when the session
//!                        was never locked; 1 (or a signal) when it broke while locked
//!
//!   jantar-lock greeter  the login screen: the same look, users and sessions to choose from,
//!                        the password asked for by greetd. Started by jantar-greeter.
//!
//! jantar-shell starts it (Super+L, the menu, `jantar-shell msg lock`, idle time, before
//! sleep) and starts it again if it ends while the session is still locked.

mod app;
mod auth;
mod draw;
mod greetd;
mod greeter;
mod tr;

use std::process::ExitCode;

use jantar_config::{Config, WallpaperMode};

/// Exit status: the session was never locked (another locker, no protocol); jantar-shell
/// does not start the locker again for it.
const NOT_LOCKED: u8 = 2;

fn main() -> ExitCode {
    let greeter = match std::env::args().nth(1).as_deref() {
        Some("-h" | "--help") => {
            println!("usage: jantar-lock            lock the session until the user's password is given");
            println!("       jantar-lock greeter    the login screen, for greetd (see jantar-greeter)");
            return ExitCode::SUCCESS;
        }
        Some("greeter") => true,
        _ => false,
    };
    jantar_config::logger::init();
    if greeter {
        return login_screen();
    }
    let (config, dir) = load_config();
    let Some(user) = user_name() else {
        log::error!("cannot tell the user name (USER, LOGNAME)");
        return ExitCode::from(NOT_LOCKED);
    };
    let picture = wallpaper(&config, dir.as_deref());
    match app::run(config, picture, app::For::Session(user)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(app::Failure::NotLocked(e)) => {
            log::error!("{e}");
            ExitCode::from(NOT_LOCKED)
        }
        Err(app::Failure::Broken(e)) => {
            log::error!("{e} (the session stays locked)");
            ExitCode::FAILURE
        }
    }
}

/// The look of the login screen: [theme] and [wallpaper] as in jantar.toml. The users' own
/// settings are in their homes, which the login screen's account cannot read.
const GREETER_CONFIG: &str = "/etc/jantar/greeter.toml";

fn login_screen() -> ExitCode {
    let path = std::path::Path::new(GREETER_CONFIG);
    let loaded = path.exists().then(|| jantar_config::load(path));
    let config = match loaded {
        Some(Ok(loaded)) => loaded.config,
        other => {
            if let Some(Err(e)) = other {
                log::warn!("{GREETER_CONFIG}: {e}; the default look");
            }
            let mut config = Config::default();
            config.wallpaper.mode = WallpaperMode::Gradient;
            config
        }
    };
    let picture = wallpaper(&config, path.parent());
    match app::run(config, picture, app::For::Greeter(Box::new(app::Greeter::new()))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(app::Failure::NotLocked(e) | app::Failure::Broken(e)) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The settings (defaults when missing or wrong: the locker must lock anyway), and the
/// directory paths in them are relative to.
fn load_config() -> (Config, Option<std::path::PathBuf>) {
    let Some(path) = jantar_config::default_path() else {
        return (Config::default(), None);
    };
    let dir = path.parent().map(std::path::Path::to_path_buf);
    let config = match jantar_config::load(&path) {
        Ok(loaded) => loaded.config,
        Err(e) => {
            if path.exists() {
                log::warn!("{}: {e}; default settings", path.display());
            }
            Config::default()
        }
    };
    (config, dir)
}

fn user_name() -> Option<String> {
    ["USER", "LOGNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|u| !u.is_empty()))
}

/// The wallpaper's picture, when one image or the gradient is shown (a slideshow or a
/// plain colour: the colour only).
fn wallpaper(config: &Config, dir: Option<&std::path::Path>) -> Option<draw::Picture> {
    let w = &config.wallpaper;
    if w.mode == WallpaperMode::Gradient {
        // Small: the lock blurs and stretches it anyway.
        let (width, height) = (640, 360);
        let painter = jantar_config::GradientPainter::new(&w.gradient, width, height);
        let mut rgb = vec![0; width as usize * height as usize * 3];
        for (y, row) in (0..height).zip(rgb.chunks_exact_mut(width as usize * 3)) {
            painter.row(y, row, false);
        }
        return Some(draw::Picture { width, height, rgb });
    }
    if w.mode != WallpaperMode::Single || w.image.trim().is_empty() {
        return None;
    }
    let path = jantar_config::resolve_path(&w.image, dir?)?;
    match image::open(&path) {
        Ok(img) => {
            let rgb = img.to_rgb8();
            Some(draw::Picture {
                width: rgb.width(),
                height: rgb.height(),
                rgb: rgb.into_raw(),
            })
        }
        Err(e) => {
            log::warn!("{}: {e}", path.display());
            None
        }
    }
}
