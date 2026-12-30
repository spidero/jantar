//! jantar-settings: the settings window of the Jantar desktop.
//!
//!   jantar-settings [--page wallpaper|displays|panel|desktops|clock|appearance|terminal|
//!                    keyboard|mouse|keys|power|autostart|sets|plugins|kiosk|accessibility|backup]
//!   jantar-settings --export DIR    write a copy of the desktop (one file) there
//!   jantar-settings --import FILE   bring such a copy back
//!   jantar-settings --file PATH     a file's properties and the program that opens its type
//!
//! Changes are written to `jantar.toml` immediately; the shell reloads it on its own.
//! Only one instance runs per Wayland display.

mod about_page;
mod accent;
mod accessibility_page;
mod amber_page;
mod app;
mod autostart_page;
mod backup;
mod backup_page;
mod cursor_page;
mod datetime_page;
mod defaults_page;
mod desktops_page;
mod displays_page;
mod file_info;
mod gradient_page;
mod heap;
mod keyboard_page;
mod keys_page;
mod kiosk_page;
mod mouse_page;
mod night_page;
mod notes_page;
mod panel_page;
mod plugins_page;
mod power_page;
mod printers_page;
mod remote_login;
mod sets_page;
mod term_page;
mod thumbcache;
mod thumbs;
mod time_server;
mod tr;
mod windows_page;

use std::process::ExitCode;

use jantar_config::Lang;

use crate::app::{App, Page};
use jantar_config::edit::ConfigDoc;

fn main() -> ExitCode {
    heap::fix_mmap_threshold();
    let mut args = std::env::args().skip(1);
    let mut page = Page::Wallpaper;
    let mut monitor = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--page" => match args.next().as_deref() {
                Some("wallpaper") => page = Page::Wallpaper,
                Some("displays") => page = Page::Displays,
                Some("clock" | "date-time") => page = Page::Clock,
                Some("panel") => page = Page::Panel,
                Some("desktops") => page = Page::Desktops,
                Some("appearance") => page = Page::Appearance,
                Some("terminal") => page = Page::Terminal,
                Some("power") => page = Page::Power,
                Some("night-light") => page = Page::NightLight,
                Some("notifications") => page = Page::Notifications,
                Some("default-apps") => page = Page::DefaultApps,
                Some("keyboard") => page = Page::Keyboard,
                Some("mouse") => page = Page::Mouse,
                Some("keys") => page = Page::Keys,
                Some("autostart") => page = Page::Autostart,
                Some("amber") => page = Page::Amber,
                Some("plugins") => page = Page::Plugins,
                Some("accessibility") => page = Page::Accessibility,
                Some("kiosk") => page = Page::Kiosk,
                Some("sets") => page = Page::Sets,
                Some("printers") => page = Page::Printers,
                Some("backup") => page = Page::Backup,
                Some("about") => page = Page::About,
                other => eprintln!("jantar-settings: unknown page {other:?}, showing \"wallpaper\""),
            },
            "--monitor" => monitor = args.next().filter(|m| !m.is_empty()),
            // A file's properties: a window of its own, beside the settings window.
            "--file" => match args.next() {
                Some(path) => return file_info::run(path.into(), Lang::detect()),
                None => {
                    eprintln!("jantar-settings: --file needs a path");
                    return ExitCode::from(2);
                }
            },
            "--export" | "--import" => {
                let Some(path) = args.next().filter(|p| !p.is_empty()) else {
                    eprintln!("jantar-settings: {arg} needs a path");
                    return ExitCode::from(2);
                };
                let done = if arg == "--export" {
                    export(path.as_ref())
                } else {
                    import(path.as_ref())
                };
                return match done {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("jantar-settings: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            "--version" => {
                println!("jantar-settings {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!(
                    "usage: jantar-settings [--page wallpaper|displays|panel|clock|appearance|terminal|keyboard|mouse|keys|power|night-light|notifications|default-apps|autostart|sets|amber|plugins|kiosk|accessibility|backup|about] [--monitor OUTPUT] [--file PATH] [--export DIR] [--import FILE] [--version]"
                );
                return ExitCode::from(2);
            }
        }
    }

    let _lock = match single_instance() {
        Ok(lock) => lock,
        Err(Lock::Taken) => {
            eprintln!("jantar-settings: already running");
            return ExitCode::SUCCESS;
        }
        // Without a lock a second window is possible, which is better than none.
        Err(Lock::Unavailable(msg)) => {
            eprintln!("jantar-settings: no single-instance lock ({msg}), continuing");
            None
        }
    };

    let Some(path) = jantar_config::default_path() else {
        eprintln!("jantar-settings: HOME is not set, no configuration path");
        return ExitCode::FAILURE;
    };
    let doc = match ConfigDoc::load(&path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("jantar-settings: {e}");
            return ExitCode::FAILURE;
        }
    };
    // A file the shell rejects is not edited: fixing it by hand keeps the user's text intact.
    let config = match doc.config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "jantar-settings: {} is not valid, fix it first:\n{e}",
                path.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let lang = Lang::detect();

    let window = iced::window::Settings {
        size: window_size(),
        min_size: Some(iced::Size::new(560.0, 420.0)),
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "jantar-settings".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = iced::application(
        move || App::boot(doc.clone(), config.clone(), lang, page, monitor.clone()),
        App::update,
        App::view,
    )
    .title(App::title)
    .subscription(App::subscription)
    .theme(App::theme)
    .scale_factor(App::scale_factor)
    .window(window)
    .run();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-settings: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--export DIR`: the page's "Save a copy…" without a window.
fn export(dir: &std::path::Path) -> Result<(), String> {
    let saved = backup_page::save(dir)?;
    println!("{}", saved.file.display());
    for s in &saved.secrets {
        println!("left out (password or key): {s}");
    }
    for s in &saved.skipped {
        println!("too large, left out: {s}");
    }
    Ok(())
}

/// `--import FILE`: bring a copy back.
fn import(file: &std::path::Path) -> Result<(), String> {
    let contents = backup_page::look(file)?;
    let done = backup_page::restore(&contents)?;
    println!("restored; what was here before: {}", done.before.display());
    if contents.kiosk && !done.config.kiosk.enabled {
        println!("the kiosk mode stays off");
    }
    for p in &contents.missing {
        println!("not installed here: {}", p.name);
    }
    for c in backup::install_commands(&contents.missing, backup::system_source()) {
        println!("  {c}");
    }
    Ok(())
}

enum Lock {
    /// Another instance holds it.
    Taken,
    Unavailable(String),
}

/// Hold an exclusive lock for this display (kept open for the life of the process).
fn single_instance() -> Result<Option<std::fs::File>, Lock> {
    use rustix::fs::{FlockOperation, flock};
    let Some(path) = jantar_config::runtime_file("jantar-settings", "lock") else {
        return Err(Lock::Unavailable("XDG_RUNTIME_DIR is not set".into()));
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| Lock::Unavailable(format!("{}: {e}", path.display())))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(rustix::io::Errno::WOULDBLOCK) => Err(Lock::Taken),
        Err(e) => Err(Lock::Unavailable(format!("{}: {e}", path.display()))),
    }
}

/// The window's first size: roomy enough for the widest pages; the scenarios keep the
/// old, smaller one (`JANTAR_SETTINGS_SIZE=WxH`) so their clicks land where they did.
fn window_size() -> iced::Size {
    std::env::var("JANTAR_SETTINGS_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some(iced::Size::new(w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(iced::Size::new(940.0, 680.0))
}
