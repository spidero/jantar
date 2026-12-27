//! `jantar-shell kiosk`: the only program of the "Jantar Kiosk" session, `[kiosk] command` of
//! `jantar.toml`, started again whenever it ends.
//!
//! The session is labwc with the configuration in `dist/labwc-kiosk` (no shortcuts and
//! menus); this process takes the place of the shell and draws nothing itself. The program's
//! own output is thrown away: a kiosk runs for months, and browsers write a lot.
//!
//! With `[kiosk] restart_after` the program is started again when nobody has used it for so
//! long after somebody did: the next visitor finds the first page.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jantar_config::edit::ConfigDoc;
use rustix::process::{Pid, Signal, kill_process, kill_process_group};

/// The pause before the program is started again; doubled every time it ends at once.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// A program that ran this long did not end at once.
const RAN_WELL: Duration = Duration::from_secs(10);
/// What a program asked to end gets for it.
const TIME_TO_END: Duration = Duration::from_secs(5);

pub fn main(args: &[String]) -> ExitCode {
    let check = match args {
        [] => false,
        [arg] if arg == "--check" => true,
        [arg] if arg == "--off" => return turn_off(),
        _ => {
            eprintln!("usage: jantar-shell kiosk [--check | --off]");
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
    // Turned off later, while it runs, it stays: the next start of the session is refused.
    if !settings().is_ok_and(|k| k.enabled) {
        eprintln!("jantar-shell kiosk: the kiosk is off ([kiosk] enabled in jantar.toml)");
        return ExitCode::FAILURE;
    }
    if check {
        return ExitCode::SUCCESS;
    }
    run(words)
}

/// `--off`, from another computer through SSH: the kiosk does not start any more, and the
/// session that runs ends.
fn turn_off() -> ExitCode {
    let off = jantar_config::default_path()
        .ok_or_else(|| "HOME not set".to_owned())
        .and_then(|path| ConfigDoc::load(&path))
        .and_then(|mut doc| doc.change(|d| d.set(&["kiosk", "enabled"], false)));
    if let Err(e) = off {
        eprintln!("jantar-shell kiosk: {e}");
        return ExitCode::FAILURE;
    }
    println!("The kiosk is off.");
    let sessions = kiosk_compositors();
    for &pid in &sessions {
        if let Err(e) = kill_process(pid, Signal::TERM) {
            eprintln!("jantar-shell kiosk: cannot end its session: {e}");
            return ExitCode::FAILURE;
        }
    }
    if !sessions.is_empty() {
        println!("Its session was ended.");
    }
    ExitCode::SUCCESS
}

/// The compositors of this user's kiosk sessions; the normal session's is left alone.
fn kiosk_compositors() -> Vec<Pid> {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    processes
        .flatten()
        .filter_map(|p| {
            let pid = Pid::from_raw(p.file_name().to_str()?.parse().ok()?)?;
            let name = std::fs::read(p.path().join("comm")).ok()?;
            // Only this user's can be read.
            let environ = std::fs::read(p.path().join("environ")).ok()?;
            (name == b"labwc\n" && of_kiosk(&environ)).then_some(pid)
        })
        .collect()
}

/// Whether a process's environment is that of a kiosk session.
fn of_kiosk(environ: &[u8]) -> bool {
    environ.split(|&b| b == 0).any(|v| v == b"JANTAR_KIOSK=1")
}

fn settings() -> Result<jantar_config::Kiosk, String> {
    let path = jantar_config::default_path().ok_or("HOME not set")?;
    Ok(crate::read_config(&path)?.kiosk)
}

/// The program and its arguments from `jantar.toml`.
fn command() -> Result<Vec<String>, String> {
    let kiosk = settings()?;
    match kiosk.page() {
        Some(page) => page.map_err(|e| e.to_string()),
        None => words(&kiosk.command),
    }
}

fn words(command: &str) -> Result<Vec<String>, String> {
    match jantar_xdg::entry::split_args(command) {
        Some(words) if !words.is_empty() => Ok(words),
        Some(_) => Err("[kiosk] url and command are empty in jantar.toml".to_owned()),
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
    let after = settings().map_or(0, |k| k.restart_after.get());
    if after > 0 {
        let program = Arc::clone(&program);
        std::thread::spawn(move || {
            if let Err(e) = visitors::watch(after, || start_over(&program)) {
                log::warn!("cannot tell when nobody uses it: {e}");
            }
        });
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

/// End the program; `run` starts it again.
fn start_over(program: &Mutex<Option<Pid>>) {
    let running = || *program.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(pid) = running() else { return };
    log::info!("nobody uses it: starting again");
    let _ = kill_process_group(pid, Signal::TERM);
    std::thread::sleep(TIME_TO_END);
    if running() == Some(pid) {
        log::warn!("the program did not end in time: killed");
        let _ = kill_process_group(pid, Signal::KILL);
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

/// Whether somebody uses the kiosk, from the compositor's idle notifications.
mod visitors {
    use smithay_client_toolkit::reexports::client::{
        Connection, Dispatch, QueueHandle,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
    };
    use smithay_client_toolkit::reexports::protocols::ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{Event, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    };

    /// The first use after this long shows that somebody came.
    const CAME: u32 = 1000;

    /// What a notification is for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kind {
        Came,
        Left,
    }

    #[derive(Default)]
    pub struct State {
        /// Somebody has used the program since it was started.
        used: bool,
        left: bool,
    }

    impl State {
        pub fn event(&mut self, kind: Kind, idle: bool) {
            match (kind, idle) {
                (Kind::Came, false) => self.used = true,
                // Nobody touched it since it was started: it is as it should be.
                (Kind::Left, true) => self.left |= std::mem::take(&mut self.used),
                _ => {}
            }
        }

        /// True once for each visitor who left.
        pub fn take_left(&mut self) -> bool {
            std::mem::take(&mut self.left)
        }
    }

    impl Dispatch<ExtIdleNotificationV1, Kind> for State {
        fn event(
            state: &mut Self,
            _: &ExtIdleNotificationV1,
            event: Event,
            kind: &Kind,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                Event::Idled => state.event(*kind, true),
                Event::Resumed => state.event(*kind, false),
                _ => {}
            }
        }
    }

    macro_rules! ignore {
        ($($proxy:ty, $data:ty);*) => {$(
            impl Dispatch<$proxy, $data> for State {
                fn event(
                    _: &mut Self,
                    _: &$proxy,
                    _: <$proxy as smithay_client_toolkit::reexports::client::Proxy>::Event,
                    _: &$data,
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                }
            }
        )*};
    }
    ignore!(WlRegistry, GlobalListContents; WlSeat, (); ExtIdleNotifierV1, ());

    /// Call `left` whenever nobody has used the kiosk for `minutes` after somebody did.
    /// Returns only with an error (the compositor is gone).
    pub fn watch(minutes: u32, left: impl Fn()) -> Result<(), String> {
        let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
        let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=2, ()).map_err(|e| e.to_string())?;
        let after = minutes.saturating_mul(crate::idle::minute_ms());
        for (kind, ms) in [(Kind::Came, CAME.min(after / 2)), (Kind::Left, after)] {
            if smithay_client_toolkit::reexports::client::Proxy::version(&notifier) >= 2 {
                // Only what people do: a film somebody left playing does not hold it back.
                notifier.get_input_idle_notification(ms, &seat, &qh, kind);
            } else {
                notifier.get_idle_notification(ms, &seat, &qh, kind);
            }
        }
        log::info!("starting again after {minutes} min without use");
        let mut state = State::default();
        loop {
            queue.blocking_dispatch(&mut state).map_err(|e| e.to_string())?;
            if state.take_left() {
                left();
            }
        }
    }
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

    #[test]
    fn knows_a_kiosk_session() {
        assert!(of_kiosk(b"HOME=/home/a\0JANTAR_KIOSK=1\0"));
        assert!(!of_kiosk(b"HOME=/home/a\0XJANTAR_KIOSK=1\0JANTAR_KIOSK=\0"));
    }

    #[test]
    fn started_again_once_after_each_visitor() {
        use visitors::{Kind, State};
        let mut s = State::default();
        // Nobody came yet.
        s.event(Kind::Came, true);
        s.event(Kind::Left, true);
        assert!(!s.take_left());
        s.event(Kind::Came, false);
        s.event(Kind::Left, false);
        assert!(!s.take_left());
        s.event(Kind::Came, true);
        s.event(Kind::Left, true);
        assert!(s.take_left());
        assert!(!s.take_left());
    }
}
