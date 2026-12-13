//! The screen's backlight (a laptop's): read from sysfs, set through logind's
//! `Session.SetBrightness` (no root, no udev rule; the session's seat owns the device),
//! or by writing sysfs when logind is not there and the file is writable.
//!
//! A worker thread does the setting, so a slow D-Bus call never stalls the shell; the
//! level is a percent of `max_brightness`, never below 1 % (0 turns some panels off).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use smithay_client_toolkit::reexports::calloop::channel::Sender;

/// Where the kernel lists backlights; `JANTAR_BACKLIGHT_DIR` replaces it (tests).
const CLASS: &str = "/sys/class/backlight";
/// The lowest level set (percent).
const MIN: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlight {
    /// The device's name, e.g. "intel_backlight".
    pub name: String,
    dir: PathBuf,
    max: u32,
}

impl Backlight {
    /// The device a desktop should use: firmware first (ACPI), then platform, then raw
    /// (the GPU's), as systemd and the other desktops pick.
    pub fn find() -> Option<Self> {
        let class =
            std::env::var_os("JANTAR_BACKLIGHT_DIR").map_or_else(|| PathBuf::from(CLASS), PathBuf::from);
        Self::find_in(&class)
    }

    fn find_in(class: &Path) -> Option<Self> {
        let mut found: Vec<(u8, Self)> = fs::read_dir(class)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let dir = e.path();
                let max = read_u32(&dir.join("max_brightness")).filter(|&m| m > 0)?;
                let rank = match fs::read_to_string(dir.join("type")).unwrap_or_default().trim() {
                    "firmware" => 0,
                    "platform" => 1,
                    _ => 2,
                };
                let name = e.file_name().to_string_lossy().into_owned();
                Some((rank, Self { name, dir, max }))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        found.into_iter().next().map(|(_, b)| b)
    }

    /// The level in percent.
    pub fn percent(&self) -> Option<u32> {
        let raw = read_u32(&self.dir.join("brightness"))?;
        Some(to_percent(raw, self.max))
    }

    /// `level` changed by `delta` percent; at least one raw step, so the keys still work
    /// on devices with only a few levels (e.g. 0-7).
    fn step(&self, level: u32, delta: i32) -> u32 {
        nudge(level, delta, self.max)
    }

    fn set(&self, percent: u32, bus: &mut Option<zbus::Connection>) {
        let raw = to_raw(percent, self.max);
        match logind(bus, &self.name, raw) {
            Ok(()) => {}
            Err(e) => {
                log::debug!("brightness: logind: {e}; writing sysfs");
                if let Err(e) = fs::write(self.dir.join("brightness"), raw.to_string()) {
                    log::warn!("brightness: cannot set {}: {e}", self.name);
                }
            }
        }
    }
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn to_percent(raw: u32, max: u32) -> u32 {
    ((u64::from(raw) * 100 + u64::from(max) / 2) / u64::from(max.max(1))) as u32
}

fn to_raw(percent: u32, max: u32) -> u32 {
    let p = percent.clamp(MIN, 100);
    ((u64::from(p) * u64::from(max) + 50) / 100).max(1) as u32
}

fn logind(bus: &mut Option<zbus::Connection>, name: &str, raw: u32) -> zbus::Result<()> {
    zbus::block_on(async {
        if bus.is_none() {
            *bus = Some(zbus::Connection::system().await?);
        }
        let Some(conn) = bus.as_ref() else {
            return Ok(());
        };
        conn.call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1/session/auto",
            Some("org.freedesktop.login1.Session"),
            "SetBrightness",
            &("backlight", name, raw),
        )
        .await?;
        Ok(())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    /// Read the level again (changed elsewhere, e.g. by the firmware's keys).
    Refresh,
    /// Change by this many percent.
    Change(i32),
    /// Set to this percent (the popup's slider).
    Set(u32),
}

/// Sends commands to the worker.
#[derive(Clone)]
pub struct Control(mpsc::Sender<Cmd>);

impl Control {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.0.send(cmd);
    }
}

/// Start the worker for `light`; it sends the level (percent) after every change and
/// ends with the last [`Control`].
pub fn start(light: Backlight, tx: Sender<u32>) -> Option<Control> {
    let (cmds, rx) = mpsc::channel::<Cmd>();
    let worker = std::thread::Builder::new()
        .name("jantar-brightness".into())
        .spawn(move || work(&light, &tx, &rx));
    if let Err(e) = worker {
        log::error!("brightness: cannot start a thread: {e}");
        return None;
    }
    let control = Control(cmds);
    control.send(Cmd::Refresh);
    Some(control)
}

fn work(light: &Backlight, tx: &Sender<u32>, rx: &mpsc::Receiver<Cmd>) {
    let mut bus = None;
    while let Ok(first) = rx.recv() {
        // Waiting commands run together (held keys, a dragged slider): steps add up, the
        // last set wins.
        let (mut delta, mut set) = (0, None);
        for cmd in std::iter::once(first).chain(rx.try_iter()) {
            match cmd {
                Cmd::Refresh => {}
                Cmd::Change(d) => {
                    delta += d;
                    set = None;
                }
                Cmd::Set(p) => {
                    set = Some(p);
                    delta = 0;
                }
            }
        }
        let now = light.percent();
        let target = set.or_else(|| (delta != 0).then(|| light.step(now.unwrap_or(50), delta)));
        if let Some(p) = target
            && Some(p) != now
        {
            light.set(p, &mut bus);
        }
        let level = light.percent().or(target).unwrap_or(0);
        log::debug!("brightness: {level}%");
        if tx.send(level).is_err() {
            return;
        }
    }
}

/// `level` changed by `delta` percent, within 1-100.
pub fn step(level: u32, delta: i32) -> u32 {
    (level as i32 + delta).clamp(MIN as i32, 100) as u32
}

/// [`step`], moved to the next raw level when the step alone would not change it.
fn nudge(level: u32, delta: i32, max: u32) -> u32 {
    let target = step(level, delta);
    let (raw, wanted) = (to_raw(level, max), to_raw(target, max));
    if delta == 0 || raw != wanted {
        return target;
    }
    let next = if delta > 0 {
        raw.saturating_add(1).min(max)
    } else {
        raw.saturating_sub(1).max(1)
    };
    step(to_percent(next, max), 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_and_raw() {
        assert_eq!(to_percent(0, 1000), 0);
        assert_eq!(to_percent(505, 1000), 51);
        assert_eq!(to_percent(7, 7), 100);
        assert_eq!(to_raw(50, 1000), 500);
        // Never 0 (some panels turn off), never past the maximum.
        assert_eq!(to_raw(0, 1000), 10);
        assert_eq!(to_raw(1, 7), 1);
        assert_eq!(to_raw(250, 7), 7);
        assert_eq!(step(3, -5), 1);
        assert_eq!(step(98, 5), 100);
        // Few levels: every step still moves one level.
        assert_eq!(to_raw(nudge(43, 5, 7), 7), 4);
        assert_eq!(to_raw(nudge(43, -5, 7), 7), 2);
        assert_eq!(nudge(100, 5, 7), 100);
        assert_eq!(to_raw(nudge(14, -5, 7), 7), 1);
        assert_eq!(nudge(50, 5, 1000), 55);
    }

    #[test]
    fn the_firmware_device_first() {
        let dir = std::env::temp_dir().join(format!("jantar-backlight-{}", std::process::id()));
        for (name, kind, max) in [
            ("acpi_video0", "firmware", "15"),
            ("intel_backlight", "raw", "96000"),
        ] {
            let d = dir.join(name);
            fs::create_dir_all(&d).expect("dir");
            fs::write(d.join("type"), kind).expect("type");
            fs::write(d.join("max_brightness"), max).expect("max");
            fs::write(d.join("brightness"), "6").expect("level");
        }
        let found = Backlight::find_in(&dir).expect("a backlight");
        assert_eq!(found.name, "acpi_video0");
        assert_eq!(found.percent(), Some(40));
        let _ = fs::remove_dir_all(&dir);
    }
}
