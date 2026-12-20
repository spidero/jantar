//! jantar-term: the Jantar terminal.
//!
//! `jantar-term [-e COMMAND ARGS…]` opens a window with the user's shell (or COMMAND).
//! All windows run in one process: a second `jantar-term` asks the first for a window.
//! Settings come from `[term]` in `jantar.toml`.

mod app;
mod boxdraw;
mod clipboard;
mod font;
mod keys;
mod menu;
mod mouse;
mod palette;
mod render;
mod server;
mod tab;
mod tabbar;
mod tr;

use std::process::ExitCode;

use server::{Kind, Request};

const USAGE: &str = "usage: jantar-term [--tab | --toggle] [--standalone] [-e COMMAND [ARGS...]]

  -e COMMAND     run COMMAND instead of the shell
  --tab          open a tab in the focused terminal window instead of a new window
  --toggle       show or hide the terminal at the top of the screen (F12, [term.quake] key)
  --standalone   a process of its own (not shared with other terminal windows)
  --autostart    start minimized, if not running yet (used by the session)";

fn main() -> ExitCode {
    jantar_config::logger::init();
    let mut args = std::env::args().skip(1);
    let mut command = Vec::new();
    let mut kind = Kind::Window;
    let mut standalone = false;
    let mut autostart = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-e" | "--" => {
                command.extend(args.by_ref());
            }
            "--tab" => kind = Kind::Tab,
            "--toggle" => kind = Kind::Toggle,
            "--standalone" => standalone = true,
            "--autostart" => autostart = true,
            "-h" | "--help" => {
                println!("{USAGE}");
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
    let request = Request {
        kind,
        cwd: std::env::current_dir().ok(),
        command,
    };
    // With the session: a minimized window, unless the terminal runs already (the shell
    // restarted).
    if autostart && server::running() {
        return ExitCode::SUCCESS;
    }
    // One process for all windows: hand the request to a running terminal if there is one.
    let mut listening = None;
    if !standalone {
        if server::send(&request).is_ok() {
            return ExitCode::SUCCESS;
        }
        listening = server::listen();
        // Another terminal started meanwhile and won the socket.
        if listening.is_none() && server::send(&request).is_ok() {
            return ExitCode::SUCCESS;
        }
    }
    let (listener, _server) = listening.unzip();
    let path = jantar_config::default_path();
    let config = match &path {
        Some(path) if path.exists() => match jantar_config::load(path) {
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
    match app::run(config, request, listener, autostart, path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-term: {e}");
            ExitCode::FAILURE
        }
    }
}
