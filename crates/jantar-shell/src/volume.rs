//! The default output's volume, through `pactl` (PulseAudio or PipeWire's pulse server).
//!
//! A worker thread runs the commands and reads the state after them; another follows
//! `pactl subscribe` and asks the worker to read the state again when a sink or the
//! server changes. Without `pactl` (or a sound server) the widget is hidden. The shell
//! starts it only while a panel shows the volume widget.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use smithay_client_toolkit::reexports::calloop::channel::Sender;

/// What the widget shows; `None`: no sound server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolState {
    pub level: Option<u32>,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    /// Read the state again.
    Refresh,
    /// Change the volume by this many percent (capped at 100 % going up).
    Change(i32),
    /// Set the volume to this percent (all channels), unmuting (the popup's slider).
    Set(u32),
    ToggleMute,
}

/// The state as the widgets see it, and the way to change it (None: not started).
#[derive(Default)]
pub struct Mixer {
    pub state: VolState,
    pub control: Option<Control>,
}

/// Sends commands to the worker; cloned into each volume widget.
#[derive(Clone)]
pub struct Control(mpsc::Sender<Cmd>);

impl Control {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.0.send(cmd);
    }
}

const SINK: &str = "@DEFAULT_SINK@";
/// Waiting before following `pactl subscribe` again after it ended.
const RESTART: Duration = Duration::from_secs(5);

/// The running threads; dropping it stops them (the `pactl subscribe` child is killed).
pub struct Backend {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut child) = self.child.lock()
            && let Some(c) = child.as_mut()
        {
            let _ = c.kill();
        }
    }
}

/// Start the threads; None when they cannot start. The worker ends once the returned
/// [`Control`] (and its clones) and the [`Backend`] are gone.
pub fn start(tx: Sender<VolState>) -> Option<(Backend, Control)> {
    let (cmds, rx) = mpsc::channel::<Cmd>();
    let worker = std::thread::Builder::new()
        .name("jantar-volume".into())
        .spawn(move || work(&tx, &rx));
    if let Err(e) = worker {
        log::error!("volume: cannot start a thread: {e}");
        return None;
    }
    let backend = Backend {
        stop: Arc::new(AtomicBool::new(false)),
        child: Arc::new(Mutex::new(None)),
    };
    let (refresh, stop, child) = (cmds.clone(), backend.stop.clone(), backend.child.clone());
    let follower = std::thread::Builder::new()
        .name("jantar-volume-events".into())
        .spawn(move || follow(&refresh, &stop, &child));
    if let Err(e) = follower {
        log::warn!("volume: changes made elsewhere will not show ({e})");
    }
    let control = Control(cmds);
    control.send(Cmd::Refresh);
    Some((backend, control))
}

fn work(tx: &Sender<VolState>, rx: &mpsc::Receiver<Cmd>) {
    let mut last: Option<VolState> = None;
    while let Ok(first) = rx.recv() {
        // Several waiting commands run together (a fast wheel): their steps add up, the
        // mute toggles cancel out in pairs; one read of the state after them.
        let (mut delta, mut toggles, mut set) = (0, 0, None);
        for cmd in std::iter::once(first).chain(rx.try_iter()) {
            match cmd {
                Cmd::Refresh => {}
                Cmd::Change(d) => delta += d,
                // The last position of a dragged slider wins.
                Cmd::Set(level) => set = Some(level.min(100)),
                Cmd::ToggleMute => toggles += 1,
            }
        }
        if toggles % 2 == 1 {
            pactl(&["set-sink-mute", SINK, "toggle"]);
        }
        if let Some(level) = set {
            if last.is_some_and(|s| s.muted) && toggles % 2 == 0 {
                pactl(&["set-sink-mute", SINK, "0"]);
            }
            pactl(&["set-sink-volume", SINK, &format!("{level}%")]);
        }
        if let Some(arg) = step(delta, last.and_then(|s| s.level)) {
            pactl(&["set-sink-volume", SINK, &arg]);
        }
        let state = read();
        if last != Some(state) {
            log::debug!("volume: {state:?}");
            last = Some(state);
            if tx.send(state).is_err() {
                return;
            }
        }
    }
}

/// The pactl argument for a change of `delta` percent from `level` (the loudest
/// channel), relative so the balance stays: up to 100 %, not beyond (pactl would go on
/// to 150 % and more); a level already above it (set in a mixer) is not raised further.
fn step(delta: i32, level: Option<u32>) -> Option<String> {
    match delta {
        0 => None,
        d if d < 0 => Some(format!("{d}%")),
        d => {
            let room = 100 - level.unwrap_or(0).min(100) as i32;
            let d = d.min(room);
            (d > 0).then(|| format!("+{d}%"))
        }
    }
}

fn read() -> VolState {
    let level = pactl(&["get-sink-volume", SINK]).and_then(|s| parse_level(&s));
    let muted = pactl(&["get-sink-mute", SINK]).is_some_and(|s| s.trim() == "Mute: yes");
    VolState { level, muted }
}

/// The loudest channel's percentage of `pactl get-sink-volume`
/// ("Volume: front-left: 26214 /  40% / -23.88 dB, ...").
fn parse_level(s: &str) -> Option<u32> {
    let first = s.lines().next()?;
    first
        .split('%')
        .filter_map(|part| {
            let digits = part.rsplit(|c: char| !c.is_ascii_digit()).next()?;
            digits.parse().ok()
        })
        .max()
}

/// Run `pactl args`; its output when it succeeded.
fn pactl(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Follow `pactl subscribe`: sink and server changes (default output, volume, mute)
/// ask for a new read. Started again when it ends (the sound server restarted), until
/// the backend is dropped.
fn follow(cmds: &mpsc::Sender<Cmd>, stop: &AtomicBool, slot: &Mutex<Option<Child>>) {
    if crate::spawn::find_own("pactl").is_none() {
        log::info!("volume: no pactl, the volume widget stays hidden");
        return;
    }
    // It runs as long as the shell: through setpriv it gets SIGTERM when the shell ends
    // (even killed), instead of waiting for the next sound event to notice.
    let setpriv = crate::spawn::find_own("setpriv");
    while !stop.load(Ordering::Relaxed) {
        let mut command = Command::new(setpriv.as_deref().unwrap_or(Path::new("pactl")));
        if setpriv.is_some() {
            command.args(["--pdeathsig", "TERM", "--", "pactl"]);
        }
        command.arg("subscribe");
        let out = {
            let Ok(mut guard) = slot.lock() else { return };
            // Checked under the lock: a drop in between has nothing to kill yet.
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let spawned = command
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            match spawned {
                Ok(mut child) => {
                    let out = child.stdout.take();
                    *guard = Some(child);
                    out
                }
                Err(e) => {
                    log::warn!("volume: cannot follow the changes ({e})");
                    return;
                }
            }
        };
        if let Some(out) = out {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if (line.contains(" on sink ") || line.contains(" on server"))
                    && cmds.send(Cmd::Refresh).is_err()
                {
                    break;
                }
            }
        }
        if let Some(mut child) = slot.lock().ok().and_then(|mut g| g.take()) {
            let _ = child.kill();
            let _ = child.wait();
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // The server went away (or restarted): show what is there now.
        if cmds.send(Cmd::Refresh).is_err() {
            return;
        }
        std::thread::sleep(RESTART);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pactl_volume_is_read() {
        let s = "Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: 26214 /  40% / -23.88 dB\n        balance 0.00\n";
        assert_eq!(parse_level(s), Some(40));
        assert_eq!(parse_level("Volume: mono: 65536 / 100% / 0.00 dB"), Some(100));
        assert_eq!(parse_level("nothing"), None);
        // The loudest channel.
        assert_eq!(
            parse_level("Volume: front-left: 0 /  40% / -1 dB,   front-right: 0 /  60% / -1 dB"),
            Some(60)
        );
    }

    #[test]
    fn steps_are_relative_and_stop_at_100() {
        assert_eq!(step(0, Some(40)), None);
        assert_eq!(step(-10, Some(40)).as_deref(), Some("-10%"));
        assert_eq!(step(15, Some(40)).as_deref(), Some("+15%"));
        assert_eq!(step(15, Some(95)).as_deref(), Some("+5%"));
        assert_eq!(step(5, Some(100)), None);
        assert_eq!(step(5, Some(130)), None);
    }
}
