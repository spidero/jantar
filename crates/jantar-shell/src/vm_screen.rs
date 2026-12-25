//! In a virtual machine the screen follows the size of the machine's window.
//!
//! When the window of a VM (QEMU with virtio-gpu or QXL, VMware, VirtualBox with VMSVGA,
//! Hyper-V) changes size, the host's tools give the guest's monitor a new preferred mode
//! and the kernel announces a DRM hotplug. wlroots does not read the modes of a monitor
//! that stays connected again, so labwc never learns the new size: the shell listens for
//! those kernel events, reads the preferred mode from sysfs and sets it through
//! wlr-output-management (as a custom mode when the compositor's list lacks it).
//!
//! Only for virtual monitors (connector `Virtual-N`) and only while no layout is saved
//! (`[[display]]`, profiles): a saved layout says what the user wants instead.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use jantar_config::Config;
use jantar_displays::{Displays, Outcome, Setting, pending};

/// Resizing a window sends a burst of events: act on the size it ends at.
const SETTLE: Duration = Duration::from_millis(500);

const DRM: &str = "/sys/class/drm";

/// A socket for the kernel's device events, when this machine has a virtual monitor.
pub fn hotplug_socket() -> Option<io::Result<OwnedFd>> {
    if virtual_monitors(Path::new(DRM)).is_empty() {
        return None;
    }
    use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, netlink, socket_with};
    // Group 1: the kernel's own events (what udev reads; open to every user).
    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        Some(netlink::KOBJECT_UEVENT),
    )
    .and_then(|fd| bind(&fd, &netlink::SocketAddrNetlink::new(0, 1)).map(|()| fd));
    Some(socket.map_err(io::Error::from))
}

/// Read the pending device events; true when one of them is a DRM hotplug.
pub fn drain(fd: impl AsFd) -> bool {
    let mut buf = [0u8; 8192];
    let mut hotplug = false;
    while let Ok((n, _)) = rustix::net::recv(&fd, &mut buf[..], rustix::net::RecvFlags::empty()) {
        if n == 0 {
            break;
        }
        hotplug |= is_drm_hotplug(&buf[..n.min(buf.len())]);
    }
    hotplug
}

/// A kernel event (`change@/devices/…`, then `KEY=value` fields, NUL-separated) about a
/// DRM hotplug.
fn is_drm_hotplug(event: &[u8]) -> bool {
    let mut drm = false;
    let mut hotplug = false;
    for field in event.split(|b| *b == 0) {
        drm |= field == b"SUBSYSTEM=drm";
        hotplug |= field == b"HOTPLUG=1";
    }
    drm && hotplug
}

/// Connected virtual monitors and the size of their preferred mode (the first one the
/// kernel lists), e.g. `("Virtual-1", (1600, 1000))`.
fn virtual_monitors(drm: &Path) -> Vec<(String, Option<(i32, i32)>)> {
    let Ok(dir) = std::fs::read_dir(drm) else {
        return Vec::new();
    };
    let mut found: Vec<_> = dir
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let file = file.to_str()?;
            // card0-Virtual-1 → Virtual-1 (the name wlroots gives the monitor too).
            let (card, name) = file.split_once('-')?;
            if !card.starts_with("card") || !name.starts_with("Virtual-") {
                return None;
            }
            let path = entry.path();
            let status = std::fs::read_to_string(path.join("status")).ok()?;
            if status.trim() != "connected" {
                return None;
            }
            let modes = std::fs::read_to_string(path.join("modes")).unwrap_or_default();
            Some((name.to_owned(), modes.lines().next().and_then(parse_mode)))
        })
        .collect();
    found.sort();
    found
}

/// `1600x1000` (sysfs may add `i` for interlaced modes) → (1600, 1000).
fn parse_mode(line: &str) -> Option<(i32, i32)> {
    let (w, h) = line.trim().split_once('x')?;
    let h = h.trim_end_matches(|c: char| !c.is_ascii_digit());
    Some((w.parse().ok()?, h.parse().ok()?)).filter(|&(w, h)| w > 0 && h > 0)
}

static RUNNING: Mutex<(bool, bool)> = Mutex::new((false, false));

/// After a DRM hotplug: give virtual monitors their new preferred size, unless a layout
/// is saved. Runs on a short-lived thread (its own Wayland connection).
pub fn follow(config: &Config) {
    if config.has_layouts() {
        return;
    }
    let mut state = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    // (running, asked again while running)
    if state.0 {
        state.1 = true;
        return;
    }
    *state = (true, false);
    drop(state);
    let spawned = std::thread::Builder::new()
        .name("jantar-vm-screen".into())
        .spawn(|| {
            loop {
                std::thread::sleep(SETTLE);
                {
                    let mut state = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
                    if state.1 {
                        // Still resizing: wait for the end.
                        state.1 = false;
                        continue;
                    }
                }
                resize();
                let mut state = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
                if !state.1 {
                    state.0 = false;
                    return;
                }
                state.1 = false;
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot start the VM screen thread: {e}");
        RUNNING.lock().unwrap_or_else(PoisonError::into_inner).0 = false;
    }
}

fn resize() {
    let monitors = virtual_monitors(Path::new(DRM));
    if monitors.is_empty() || pending::active() {
        return;
    }
    let result = Displays::connect().and_then(|mut displays| {
        let mut changed = false;
        let mut settings: Vec<Setting> = displays
            .list()
            .iter()
            .filter(|d| d.enabled)
            .map(|d| {
                let mut setting = Setting::current(d);
                let wanted = monitors
                    .iter()
                    .find(|(name, _)| *name == d.name)
                    .and_then(|(_, size)| *size);
                if let (Some((w, h)), Some(now)) = (wanted, d.current_mode)
                    && (now.width, now.height) != (w, h)
                {
                    log::info!("VM screen: {} {}x{} → {w}x{h}", d.name, now.width, now.height);
                    setting.mode = Some((w, h, 0));
                    changed = true;
                }
                setting
            })
            .collect();
        if !changed {
            return Ok(Outcome::Succeeded);
        }
        side_by_side(&mut settings);
        displays.configure(&settings, true)
    });
    match result {
        Ok(Outcome::Succeeded) => {}
        Ok(other) => log::warn!("VM screen not resized: {other:?}"),
        Err(e) => log::warn!("VM screen not resized: {e}"),
    }
}

/// Several screens of a VM, one of them resized: lay them out again left to right in
/// the order they stood, at their new sizes, so that none covers another or leaves a gap.
fn side_by_side(settings: &mut [Setting]) {
    if settings.len() < 2 {
        return;
    }
    settings.sort_by_key(|s| s.position);
    let mut x = 0;
    for s in settings.iter_mut() {
        s.position = Some((x, 0));
        x += s.logical_size().map_or(0, |(w, _)| w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_side_by_side() {
        let screen = |name: &str, w, x| Setting {
            name: name.to_owned(),
            enabled: true,
            mode: Some((w, 768, 0)),
            position: Some((x, 0)),
            transform: None,
            scale: Some(1.0),
        };
        // Virtual-1 grew from 1024 to 1600 px: Virtual-2 moves to its new edge.
        let mut settings = vec![screen("Virtual-2", 1024, 1024), screen("Virtual-1", 1600, 0)];
        side_by_side(&mut settings);
        let at: Vec<_> = settings.iter().map(|s| (s.name.as_str(), s.position)).collect();
        assert_eq!(
            at,
            vec![("Virtual-1", Some((0, 0))), ("Virtual-2", Some((1600, 0)))]
        );
        let mut one = vec![screen("Virtual-1", 800, 40)];
        side_by_side(&mut one);
        assert_eq!(one[0].position, Some((40, 0)));
    }

    #[test]
    fn hotplug_events() {
        let event = b"change@/devices/pci0000:00/0000:00:03.0/virtio1/drm/card0\0ACTION=change\0\
DEVPATH=/devices/pci0000:00/0000:00:03.0/virtio1/drm/card0\0SUBSYSTEM=drm\0HOTPLUG=1\0\
DEVNAME=dri/card0\0DEVTYPE=drm_minor\0SEQNUM=4321\0";
        assert!(is_drm_hotplug(event));
        let other = b"change@/devices/virtual/net/lo\0ACTION=change\0SUBSYSTEM=net\0HOTPLUG=1\0";
        assert!(!is_drm_hotplug(other));
        let no_hotplug = b"change@/x\0ACTION=change\0SUBSYSTEM=drm\0";
        assert!(!is_drm_hotplug(no_hotplug));
    }

    #[test]
    fn modes() {
        assert_eq!(parse_mode("1600x1000\n"), Some((1600, 1000)));
        assert_eq!(parse_mode("1920x1080i"), Some((1920, 1080)));
        assert_eq!(parse_mode("x"), None);
        assert_eq!(parse_mode("0x800"), None);
    }

    #[test]
    fn finds_virtual_monitors() {
        let dir = std::env::temp_dir().join(format!("jantar-vm-screen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let make = |name: &str, status: &str, modes: &str| {
            let p = dir.join(name);
            std::fs::create_dir_all(&p).expect("dir");
            std::fs::write(p.join("status"), status).expect("status");
            std::fs::write(p.join("modes"), modes).expect("modes");
        };
        make("card0-Virtual-1", "connected\n", "1600x1000\n5120x2160\n");
        make("card0-Virtual-2", "disconnected\n", "");
        make("card1-HDMI-A-1", "connected\n", "1920x1080\n");
        std::fs::create_dir_all(dir.join("card0")).expect("card");
        assert_eq!(
            virtual_monitors(&dir),
            vec![("Virtual-1".to_owned(), Some((1600, 1000)))]
        );
        std::fs::remove_dir_all(&dir).expect("clean");
    }
}
