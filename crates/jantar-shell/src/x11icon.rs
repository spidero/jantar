//! Icons of X11 windows (XWayland), for the window list: `_NET_WM_ICON`.
//!
//! The Wayland window list (wlr-foreign-toplevel) gives a window's title and app id only,
//! so its icon comes from the program's desktop file and the icon theme. A program run
//! as it is (an AppImage not integrated, a Java or Wine program) has no desktop file and
//! an app id no theme knows (`chat-simplex-desktop-MainKt`), but under XWayland it often
//! sets its own icon on its X11 window, which labwc does not pass on: it is read here.

use std::path::{Path, PathBuf};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window};
use x11rb::rust_connection::RustConnection;

/// The largest icon side taken (a 2350 px icon is cut down by the panel anyway).
const MAX_SIDE: u32 = 1024;

struct Link {
    conn: RustConnection,
    root: Window,
    net_wm_icon: Atom,
}

pub struct X11Icons {
    link: Option<Link>,
    dir: PathBuf,
}

impl X11Icons {
    pub fn new() -> Self {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join("jantar")
            .join("x11-icons");
        Self { link: None, dir }
    }

    /// The icon an X11 window of `app_id` (its WM_CLASS) set for itself, the size closest
    /// to `px` (the smallest not below it), saved as a PNG file. None without XWayland
    /// running (connecting would start a lazily started one), or without such a window.
    pub fn icon(&mut self, app_id: &str, px: u32) -> Option<PathBuf> {
        if app_id.is_empty() || std::env::var_os("DISPLAY").is_none() || !xwayland_running() {
            return None;
        }
        if self.link.is_none() {
            self.link = connect().map_err(|e| log::debug!("X11 window icons: {e}")).ok();
        }
        let link = self.link.as_ref()?;
        let found = match find(link, app_id, px) {
            Ok(found) => found,
            Err(e) => {
                // The X server went away (XWayland restarted): connect again next time.
                log::debug!("X11 window icons: {e}");
                self.link = None;
                None
            }
        };
        let path = found.and_then(|(w, h, argb)| self.save(app_id, w, h, &argb));
        match &path {
            Some(p) => log::debug!("X11 icon for {app_id}: {}", p.display()),
            None => log::debug!("no X11 icon for {app_id}"),
        }
        path
    }

    fn save(&self, app_id: &str, w: u32, h: u32, argb: &[u32]) -> Option<PathBuf> {
        let rgba: Vec<u8> = argb
            .iter()
            .flat_map(|&p| {
                let [a, r, g, b] = p.to_be_bytes();
                [r, g, b, a]
            })
            .collect();
        let img = image::RgbaImage::from_raw(w, h, rgba)?;
        std::fs::create_dir_all(&self.dir).ok()?;
        let path = self.dir.join(format!("{}-{w}x{h}.png", file_name(app_id)));
        img.save(&path)
            .map_err(|e| log::debug!("{}: {e}", path.display()))
            .ok()?;
        Some(path)
    }
}

fn connect() -> Result<Link, Box<dyn std::error::Error>> {
    let (conn, screen) = RustConnection::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let net_wm_icon = conn.intern_atom(false, b"_NET_WM_ICON")?.reply()?.atom;
    Ok(Link {
        conn,
        root,
        net_wm_icon,
    })
}

type Icon = (u32, u32, Vec<u32>);

/// The icon of the first top-level X11 window whose WM_CLASS (instance or class) is
/// `app_id`, as labwc names XWayland windows, and which has one.
fn find(link: &Link, app_id: &str, px: u32) -> Result<Option<Icon>, Box<dyn std::error::Error>> {
    let conn = &link.conn;
    let windows = conn.query_tree(link.root)?.reply()?.children;
    // All questions first, then the answers: one round trip, not one per window.
    let cookies = windows
        .iter()
        .map(|&w| conn.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256))
        .collect::<Result<Vec<_>, _>>()?;
    let mut matching = Vec::new();
    for (&w, cookie) in windows.iter().zip(cookies) {
        let Ok(reply) = cookie.reply() else { continue };
        if class_matches(&reply.value, app_id) {
            matching.push(w);
        }
    }
    for w in matching {
        let reply = conn
            .get_property(false, w, link.net_wm_icon, AtomEnum::CARDINAL, 0, u32::MAX / 4)?
            .reply()?;
        let Some(values) = reply.value32() else { continue };
        let values: Vec<u32> = values.collect();
        if let Some(icon) = pick(&values, px) {
            return Ok(Some(icon));
        }
    }
    Ok(None)
}

/// WM_CLASS is "instance\0class\0".
fn class_matches(value: &[u8], app_id: &str) -> bool {
    value
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .any(|s| String::from_utf8_lossy(s).eq_ignore_ascii_case(app_id))
}

/// Out of `_NET_WM_ICON` (width, height, width × height ARGB pixels, again for each
/// size) the smallest icon not below `px`, else the largest.
fn pick(values: &[u32], px: u32) -> Option<Icon> {
    let mut icons: Vec<(u32, u32, &[u32])> = Vec::new();
    let mut rest = values;
    while let [w, h, tail @ ..] = rest {
        let (w, h) = (*w, *h);
        let n = (w as usize).checked_mul(h as usize)?;
        if w == 0 || h == 0 || n > tail.len() {
            break;
        }
        if w <= MAX_SIDE && h <= MAX_SIDE {
            icons.push((w, h, &tail[..n]));
        }
        rest = &tail[n..];
    }
    let side = |i: &(u32, u32, &[u32])| i.0.min(i.1);
    let best = icons
        .iter()
        .filter(|i| side(i) >= px)
        .min_by_key(|i| side(i))
        .or_else(|| icons.iter().max_by_key(|i| side(i)))?;
    Some((best.0, best.1, best.2.to_vec()))
}

/// A file name out of an app id (any text a program chooses).
fn file_name(app_id: &str) -> String {
    app_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect()
}

/// Whether an Xwayland of this user runs: labwc may start it only when a program
/// connects, and the window list should not be the one to start it.
fn xwayland_running() -> bool {
    use std::os::unix::fs::MetadataExt;
    let uid = rustix::process::getuid().as_raw();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return false;
    };
    dir.flatten().any(|e| {
        let p = e.path();
        e.file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
            && std::fs::metadata(&p).is_ok_and(|m| m.uid() == uid)
            && read_trim(&p.join("comm")).as_deref() == Some("Xwayland")
    })
}

fn read_trim(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_size_closest_above() {
        // 2×2, 4×4 and 1×1 icons, one after another.
        let mut v = vec![2, 2, 1, 2, 3, 4, 4, 4];
        v.extend(10..26);
        v.extend([1, 1, 99]);
        assert_eq!(pick(&v, 3).map(|i| (i.0, i.1, i.2[0])), Some((4, 4, 10)));
        assert_eq!(pick(&v, 2).map(|i| (i.0, i.1)), Some((2, 2)));
        assert_eq!(pick(&v, 96).map(|i| (i.0, i.1)), Some((4, 4)));
        // Cut short: the sizes before the cut still count.
        assert_eq!(pick(&[2, 2, 1, 2, 3, 4, 9, 9, 1], 96).map(|i| i.0), Some(2));
        assert_eq!(pick(&[], 96), None);
        assert_eq!(pick(&[0, 0], 96), None);
    }

    #[test]
    fn matches_instance_or_class() {
        let v = b"sun-awt-X11-XFramePeer\0chat-simplex-desktop-MainKt\0";
        assert!(class_matches(v, "chat-simplex-desktop-MainKt"));
        assert!(class_matches(b"xterm\0XTerm\0", "xterm"));
        assert!(!class_matches(b"xterm\0XTerm\0", "foot"));
        assert_eq!(file_name("a/b c"), "a_b_c");
    }
}
