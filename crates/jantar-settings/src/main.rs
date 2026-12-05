//! jantar-settings: the settings window of the Jantar desktop.
//!
//!   jantar-settings [--page wallpaper]
//!
//! Changes are written to `jantar.toml` immediately; the shell reloads it on its own.
//! Only one instance runs per Wayland display.

mod app;
mod doc;
mod heap;
mod portal;
mod thumbs;
mod tr;

use std::process::ExitCode;

use jantar_config::Lang;

use crate::app::App;
use crate::doc::ConfigDoc;

fn main() -> ExitCode {
    heap::fix_mmap_threshold();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            // Only the wallpaper page exists so far; other pages come with later stages.
            "--page" => match args.next().as_deref() {
                Some("wallpaper") => {}
                other => eprintln!("jantar-settings: unknown page {other:?}, showing \"wallpaper\""),
            },
            "--version" => {
                println!("jantar-settings {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("usage: jantar-settings [--page wallpaper] [--version]");
                return ExitCode::from(2);
            }
        }
    }

    let _lock = match single_instance() {
        Ok(lock) => lock,
        Err(msg) => {
            eprintln!("jantar-settings: {msg}");
            return ExitCode::SUCCESS;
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
        size: iced::Size::new(720.0, 620.0),
        min_size: Some(iced::Size::new(560.0, 420.0)),
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "jantar-settings".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = iced::application(
        move || App::boot(doc.clone(), config.clone(), lang),
        App::update,
        App::view,
    )
    .title(App::title)
    .theme(App::theme)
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

/// Hold an exclusive lock for this display; Err when another instance has it.
fn single_instance() -> Result<std::fs::File, String> {
    use rustix::fs::{FlockOperation, flock};
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) else {
        return Err("XDG_RUNTIME_DIR is not set".into());
    };
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let display = display.rsplit('/').next().unwrap_or("wayland-0").to_string();
    let path = std::path::Path::new(&dir).join(format!("jantar-settings.{display}.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(rustix::io::Errno::WOULDBLOCK) => Err("already running".into()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
