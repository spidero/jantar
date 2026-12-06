//! The default output's volume, through `pactl` (PulseAudio or PipeWire's pulse server).
//!
//! A worker thread runs the commands one after another and reads the state after each;
//! another follows `pactl subscribe` and asks the worker to read the state again when a
//! sink or the server changes. Without `pactl` (or a sound server) the widget is hidden.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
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

/// Start the threads; None when they cannot start.
pub fn start(tx: Sender<VolState>) -> Option<Control> {
    let (cmds, rx) = mpsc::channel::<Cmd>();
    let worker = std::thread::Builder::new()
        .name("jantar-volume".into())
        .spawn(move || work(&tx, &rx));
    if let Err(e) = worker {
        log::error!("volume: cannot start a thread: {e}");
        return None;
    }
    let refresh = cmds.clone();
    let follower = std::thread::Builder::new()
        .name("jantar-volume-events".into())
        .spawn(move || follow(&refresh));
    if let Err(e) = follower {
        log::warn!("volume: changes made elsewhere will not show ({e})");
    }
    let control = Control(cmds);
    control.send(Cmd::Refresh);
    Some(control)
}

fn work(tx: &Sender<VolState>, rx: &mpsc::Receiver<Cmd>) {
    let mut last = None;
    while let Ok(first) = rx.recv() {
        // Several waiting commands run together; one read of the state after them.
        for cmd in std::iter::once(first).chain(rx.try_iter()) {
            match cmd {
                Cmd::Refresh => {}
                Cmd::Change(d) => change(d, last.and_then(|s: VolState| s.level)),
                Cmd::ToggleMute => {
                    pactl(&["set-sink-mute", SINK, "toggle"]);
                }
            }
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

fn change(delta: i32, level: Option<u32>) {
    let arg = if delta > 0 {
        // Up to 100 %, not beyond (pactl would go on to 150 % and more); a level already
        // above it (set in a mixer) is not lowered by a step up.
        let current = level.unwrap_or(0) as i32;
        let target = (current + delta).min(current.max(100));
        format!("{target}%")
    } else {
        format!("{delta}%")
    };
    pactl(&["set-sink-volume", SINK, &arg]);
}

fn read() -> VolState {
    let level = pactl(&["get-sink-volume", SINK]).and_then(|s| parse_level(&s));
    let muted = pactl(&["get-sink-mute", SINK]).is_some_and(|s| s.trim() == "Mute: yes");
    VolState { level, muted }
}

/// The first channel's percentage of `pactl get-sink-volume`
/// ("Volume: front-left: 26214 /  40% / -23.88 dB, ...").
fn parse_level(s: &str) -> Option<u32> {
    let pct = s.find('%')?;
    let start = s[..pct].rfind(|c: char| !c.is_ascii_digit())? + 1;
    s[start..pct].parse().ok()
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
/// ask for a new read. Started again when it ends (the sound server restarted).
fn follow(cmds: &mpsc::Sender<Cmd>) {
    if crate::spawn::find_own("pactl").is_none() {
        log::info!("volume: no pactl, the volume widget stays hidden");
        return;
    }
    // It runs as long as the shell: through setpriv it gets SIGTERM when the shell ends
    // (even killed), instead of waiting for the next sound event to notice.
    let setpriv = crate::spawn::find_own("setpriv");
    loop {
        let mut command = match &setpriv {
            Some(setpriv) => {
                let mut c = Command::new(setpriv);
                c.args(["--pdeathsig", "TERM", "--", "pactl", "subscribe"]);
                c
            }
            None => {
                let mut c = Command::new("pactl");
                c.arg("subscribe");
                c
            }
        };
        let child = command
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                log::warn!("volume: cannot follow the changes ({e})");
                return;
            }
        };
        if let Some(out) = child.stdout.take() {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if (line.contains(" on sink ") || line.contains(" on server"))
                    && cmds.send(Cmd::Refresh).is_err()
                {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
            }
        }
        let _ = child.wait();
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
    }
}
