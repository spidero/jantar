//! `jantar-shell kiosk`: the only program of the "Jantar Kiosk" session, `[kiosk] command` of
//! `jantar.toml`, started again whenever it ends.
//!
//! The session is labwc with the configuration in `dist/labwc-kiosk` (no shortcuts and
//! menus); this process takes the place of the shell and draws nothing itself. The program's
//! own output is thrown away: a kiosk runs for months, and browsers write a lot.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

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
    let program = Arc::new(Mutex::new(None));
    match connect() {
        Ok(compositor) => end_with(compositor, Arc::clone(&program)),
        Err(e) => {
            log::error!("no compositor: {e}");
            return ExitCode::FAILURE;
        }
    }
    let mut pause = FIRST_PAUSE;
    loop {
        let started = Instant::now();
        let mut running = program.lock().unwrap_or_else(PoisonError::into_inner);
        let child = Command::new(&words[0])
            .args(&words[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        *running = child.as_ref().ok().and_then(|c| Pid::from_raw(c.id() as i32));
        drop(running);
        match child {
            Ok(mut child) => {
                log::info!("started {} (pid {})", words[0], child.id());
                match child.wait() {
                    Ok(status) => log::info!("{} ended: {status}", words[0]),
                    Err(e) => log::warn!("{}: {e}", words[0]),
                }
            }
            Err(e) => log::error!("{}: {e}", words[0]),
        }
        *program.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let ran = started.elapsed();
        if ran >= RAN_WELL {
            pause = FIRST_PAUSE;
        }
        std::thread::sleep(pause);
        pause = next_pause(pause, ran);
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

/// A connection to the session's compositor that is only held open: it ends with the
/// compositor. Asking the socket again later is not enough, a new session answers on the same name.
fn connect() -> io::Result<UnixStream> {
    let name = std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
    // An absolute name replaces the directory.
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    UnixStream::connect(PathBuf::from(runtime).join(name))
}

/// Wait until the other side closes the connection.
fn wait_for_end(mut compositor: UnixStream) {
    let mut buffer = [0; 256];
    loop {
        match compositor.read(&mut buffer) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// End this process, and the program with it, when the compositor is gone: a program left over
/// would be in the way of the next session's (a browser's profile is locked).
fn end_with(compositor: UnixStream, program: Arc<Mutex<Option<Pid>>>) {
    std::thread::spawn(move || {
        wait_for_end(compositor);
        log::info!("the compositor is gone");
        // Held to the end: no program is started any more.
        let program = program.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pid) = *program {
            let _ = kill_process_group(pid, Signal::TERM);
        }
        std::process::exit(0);
    });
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

    #[test]
    fn the_connection_ends_with_the_compositor() -> io::Result<()> {
        let (ours, theirs) = UnixStream::pair()?;
        let waiting = std::thread::spawn(move || wait_for_end(ours));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waiting.is_finished());
        drop(theirs);
        assert!(waiting.join().is_ok());
        Ok(())
    }
}
