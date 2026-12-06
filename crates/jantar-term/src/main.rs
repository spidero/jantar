//! jantar-term: the Jantar terminal.
//!
//! `jantar-term [-e COMMAND ARGS…]` opens a window with the user's shell (or COMMAND).
//! Settings come from `[term]` in `jantar.toml`.

mod app;
mod boxdraw;
mod clipboard;
mod font;
mod keys;
mod logger;
mod mouse;
mod palette;
mod render;
mod tab;

use std::process::ExitCode;

fn main() -> ExitCode {
    logger::init();
    let mut args = std::env::args().skip(1);
    let mut command = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-e" | "--" => {
                command.extend(args.by_ref());
            }
            "-h" | "--help" => {
                println!("usage: jantar-term [-e COMMAND [ARGS...]]");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("jantar-term {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("jantar-term: unknown argument {other} (try --help)");
                return ExitCode::FAILURE;
            }
        }
    }
    let config = match jantar_config::default_path() {
        Some(path) if path.exists() => match jantar_config::load(&path) {
            Ok(loaded) => {
                for w in &loaded.warnings {
                    log::warn!("{}: {w}", path.display());
                }
                loaded.config
            }
            Err(e) => {
                log::error!("{}: {e}; using defaults", path.display());
                jantar_config::Config::default()
            }
        },
        _ => jantar_config::Config::default(),
    };
    match app::run(config, command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-term: {e}");
            ExitCode::FAILURE
        }
    }
}
