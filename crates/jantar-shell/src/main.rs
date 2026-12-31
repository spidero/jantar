//! jantar-shell: wallpaper, panel and menus for Wayland (layer-shell client).

mod appmenu;
mod autostart;
mod battery;
mod bluetooth;
mod brightness;
mod bt_popup;
mod bubbles;
mod bus;
mod calc;
mod calendar;
mod cells;
mod clip_popup;
mod clipboard;
mod desktop;
mod disks;
mod disks_popup;
mod displays;
mod filesearch;
mod fit;
mod flash;
mod heap;
mod idle;
mod inhibit;
mod ipc;
mod kiosk;
mod labwc;
mod live;
mod loader;
mod menu;
mod network;
mod night;
mod notes_popup;
mod notifications;
mod osd;
mod osk;
mod panel;
mod panel_edit;
mod plugin_cli;
mod plugins;
mod qt;
mod render;
mod runner;
mod scale;
mod screensaver;
mod screenshot;
mod session;
mod shell;
mod sleep;
mod slideshow;
mod spawn;
mod speech;
mod timechange;
mod toplevels;
mod tr;
mod tray;
mod vm_screen;
mod volume;
mod volume_popup;
mod wallpaper;
mod widgets;
mod wifi;
mod wifi_popup;
mod wireguard;
mod workspaces;
mod x11icon;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--check-config") => check_config(args.get(1).map(PathBuf::from)),
        Some("msg") => msg(&args[1..]),
        Some("autostart") => autostart::main(&args[1..]),
        Some("qt-colors") => qt::main(),
        Some("labwc-config") => labwc::main(&args[1..]),
        Some("kiosk") => kiosk::main(&args[1..]),
        Some("plugin") => plugin_cli::main(&args[1..]),
        Some("--version") => {
            println!("jantar-shell {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        None => run(),
        Some(other) => {
            eprintln!(
                "unknown argument: {other}\nusage: jantar-shell [--check-config [PATH] | msg COMMAND | autostart [--list] | labwc-config | qt-colors | kiosk [--check | --off] | plugin ... | --version]"
            );
            ExitCode::from(2)
        }
    }
}

fn run() -> ExitCode {
    heap::fix_mmap_threshold();
    jantar_config::logger::init();
    log::info!("jantar-shell {}", env!("CARGO_PKG_VERSION"));
    let path = jantar_config::default_path();
    let config = match &path {
        Some(p) => read_config(p).unwrap_or_else(|_| {
            log::warn!("using default configuration");
            jantar_config::Config::default()
        }),
        None => {
            log::warn!("HOME not set, using default configuration");
            jantar_config::Config::default()
        }
    };
    match shell::run(config, path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Read the config, logging warnings; on error log it and return its message.
/// A missing file is not an error: it means "all defaults".
pub fn read_config(path: &Path) -> Result<jantar_config::Config, String> {
    match jantar_config::load(path) {
        Ok(loaded) => {
            for w in &loaded.warnings {
                log::warn!("{w}");
            }
            if path.exists() {
                log::info!("configuration: {}", path.display());
            } else {
                log::info!("no {} yet, using defaults", path.display());
            }
            Ok(loaded.config)
        }
        Err(e) => {
            log::error!("{e}");
            Err(e.to_string())
        }
    }
}

/// Send a command to the running jantar-shell and print the reply.
fn msg(args: &[String]) -> ExitCode {
    let command = match args {
        [command] => command.clone(),
        // A relative path is the caller's: made absolute here.
        [write, path] if write == "write-image" => match std::path::absolute(path) {
            Ok(p) => format!("write-image {}", p.display()),
            Err(e) => {
                eprintln!("{path}: {e}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!(
                "usage: jantar-shell msg COMMAND\ncommands: {}",
                ipc::Command::ALL.join(", ")
            );
            return ExitCode::from(2);
        }
    };
    if command.contains('\n') {
        eprintln!("a command is one line");
        return ExitCode::from(2);
    }
    match ipc::send(&command) {
        Ok(reply) => {
            println!("{reply}");
            if reply.starts_with("ok") {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Validate a configuration file and print errors/warnings; exit code 1 on error.
fn check_config(path: Option<PathBuf>) -> ExitCode {
    let Some(path) = path.or_else(jantar_config::default_path) else {
        eprintln!("cannot determine the config path (HOME not set)");
        return ExitCode::FAILURE;
    };
    match jantar_config::load(&path) {
        Ok(loaded) => {
            for w in &loaded.warnings {
                eprintln!("warning: {w}");
            }
            println!("{}: OK", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert!(!env!("CARGO_PKG_VERSION").is_empty());
    }
}
