//! `jantar-shell kiosk`: the only program of the "Jantar Kiosk" session, `[kiosk] command` of
//! `jantar.toml`, started again whenever it ends.
//!
//! The session is labwc with the configuration in `dist/labwc-kiosk` (no shortcuts and
//! menus); this process takes the place of the shell and draws nothing itself. The program's
//! own output is thrown away: a kiosk runs for months, and browsers write a lot.

use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// The pause before the program is started again; doubled every time it ends at once.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A program that ran this long did not end at once.
const RAN_WELL: Duration = Duration::from_secs(10);

pub fn main(args: &[String]) -> ExitCode {
    let check = match args {
        [] => false,
        [arg] if arg == "--check" => true,
        _ => {
            eprintln!("usage: jantar-shell kiosk [--check]");
            return ExitCode::from(2);
        }
    };
    jantar_config::logger::init();
    let words = match command() {
        Ok(words) => words,
        Err(e) => {
            eprintln!("jantar-shell kiosk: {e}");
            return ExitCode::FAILURE;
        }
    };
    if check {
        return ExitCode::SUCCESS;
    }
    run(words)
}

/// The program and its arguments from `jantar.toml`.
fn command() -> Result<Vec<String>, String> {
    let path = jantar_config::default_path().ok_or("HOME not set")?;
    words(&crate::read_config(&path)?.kiosk.command)
}

fn words(command: &str) -> Result<Vec<String>, String> {
    match jantar_xdg::entry::split_args(command) {
        Some(words) if !words.is_empty() => Ok(words),
        Some(_) => Err("[kiosk] command is empty in jantar.toml".to_owned()),
        None => Err(format!("[kiosk] command: cannot split \"{command}\" into words")),
    }
}

/// Keep the program running until the compositor is gone.
fn run(mut words: Vec<String>) -> ExitCode {
    let mut pause = FIRST_PAUSE;
    loop {
        let started = Instant::now();
        match Command::new(&words[0])
            .args(&words[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
        {
            Ok(mut child) => {
                log::info!("started {} (pid {})", words[0], child.id());
                match child.wait() {
                    Ok(status) => log::info!("{} ended: {status}", words[0]),
                    Err(e) => log::warn!("{}: {e}", words[0]),
                }
            }
            Err(e) => log::error!("{}: {e}", words[0]),
        }
        let ran = started.elapsed();
        if ran >= RAN_WELL {
            pause = FIRST_PAUSE;
        }
        std::thread::sleep(pause);
        pause = next_pause(pause, ran);
        if !compositor_runs() {
            log::info!("the compositor is gone");
            return ExitCode::SUCCESS;
        }
        // A changed jantar.toml applies now; a broken one leaves the program as it was.
        match command() {
            Ok(new) => words = new,
            Err(e) => log::warn!("{e}; starting the same program again"),
        }
    }
}

/// The pause after the next end, when the program ran for `ran` this time.
fn next_pause(pause: Duration, ran: Duration) -> Duration {
    if ran >= RAN_WELL {
        FIRST_PAUSE
    } else {
        (pause * 2).min(LONGEST_PAUSE)
    }
}

/// Whether the compositor still answers on its socket.
fn compositor_runs() -> bool {
    let name = std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
    // An absolute name replaces the directory.
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    UnixStream::connect(PathBuf::from(runtime).join(name)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_split_into_words() {
        assert_eq!(
            words("firefox --kiosk \"https://example.org/a b\""),
            Ok(vec![
                "firefox".to_owned(),
                "--kiosk".to_owned(),
                "https://example.org/a b".to_owned()
            ])
        );
        assert!(words("").is_err());
        assert!(words("  ").is_err());
        assert!(words("firefox \"open").is_err());
    }

    #[test]
    fn a_program_that_ends_at_once_waits_longer() {
        let short = Duration::from_millis(10);
        let second = next_pause(FIRST_PAUSE, short);
        assert_eq!(second, Duration::from_secs(2));
        assert_eq!(next_pause(Duration::from_secs(20), short), LONGEST_PAUSE);
        assert_eq!(next_pause(LONGEST_PAUSE, RAN_WELL), FIRST_PAUSE);
    }
}
