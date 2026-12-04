//! jantar-shell: wallpaper, panel and menus for Wayland (layer-shell client).

mod logger;
mod panel;
mod render;
mod shell;
mod wallpaper;
mod watch;
mod widgets;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--check-config") => check_config(args.get(1).map(PathBuf::from)),
        Some("--version") => {
            println!("jantar-shell {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        None => run(),
        Some(other) => {
            eprintln!("unknown argument: {other}\nusage: jantar-shell [--check-config [PATH] | --version]");
            ExitCode::from(2)
        }
    }
}

fn run() -> ExitCode {
    logger::init();
    log::info!("jantar-shell {}", env!("CARGO_PKG_VERSION"));
    let path = jantar_config::default_path();
    let config = match &path {
        Some(p) => read_config(p).unwrap_or_else(|| {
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

/// Read the config, logging warnings; on error log it and return `None`.
/// A missing file is not an error: it means "all defaults".
pub fn read_config(path: &Path) -> Option<jantar_config::Config> {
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
            Some(loaded.config)
        }
        Err(e) => {
            log::error!("{e}");
            None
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
