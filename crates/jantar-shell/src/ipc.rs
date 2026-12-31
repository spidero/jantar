//! Control socket: `$XDG_RUNTIME_DIR/jantar.$WAYLAND_DISPLAY.sock`.
//!
//! One plain-text command per connection, terminated by a newline; the reply is one line,
//! `ok[: detail]` or `error: reason`. The socket name includes the Wayland display so a
//! nested test session does not clash with the real one. A live socket also means "already
//! running" on that display.

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

/// Longest accepted command line; anything longer is rejected (room for a path).
pub const MAX_LINE: usize = 4352;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Re-read `jantar.toml` now.
    Reload,
    /// Exit jantar-shell.
    Quit,
    /// Enter the panel edit mode (stage 4; for now only logged).
    EditPanel,
    /// Reply with the version.
    Version,
    /// Slideshow: show the next / previous image now.
    WallpaperNext,
    WallpaperPrev,
    /// Lock the screen (jantar-lock).
    Lock,
    /// Show the screensaver now (the settings' preview).
    Screensaver,
    /// Show the screensaver to place its panels with the mouse (from the settings).
    ScreensaverEdit,
    /// Open the run dialog (Alt+F2).
    Run,
    /// Plugins were installed, updated or removed: load them again.
    Plugins,
    /// Sleep, log out, restart, power off: at once, without asking.
    Session(crate::session::Action),
    /// The media keys: change the volume or the brightness by a step (or mute), with
    /// the on-screen display.
    VolumeUp,
    VolumeDown,
    VolumeMute,
    BrightnessUp,
    BrightnessDown,
    /// Print and Shift+Print: a screenshot of the whole screen, or of an area chosen
    /// with the mouse.
    Screenshot,
    ScreenshotArea,
    /// The night light now: on, off, or back to its schedule (until the shell restarts);
    /// toggle switches between on and off from what is shown.
    NightLight(Option<bool>),
    NightLightToggle,
    /// "Do not disturb": on, off, or switched (saved in jantar.toml).
    Quiet(Option<bool>),
    /// Speech on or off (saved in jantar.toml), and the time, the window and the battery said
    /// once, also with speech off.
    SpeechToggle,
    SpeakStatus,
    /// The on-screen keyboard shown or hidden.
    ScreenKeyboardToggle,
    /// Write a disk image to a USB stick (asks which stick and whether to overwrite it).
    WriteImage(PathBuf),
}

impl Command {
    pub const ALL: [&str; 33] = [
        "reload",
        "run",
        "plugins",
        "quit",
        "edit-panel",
        "version",
        "wallpaper-next",
        "wallpaper-prev",
        "lock",
        "screensaver",
        "screensaver-edit",
        "sleep",
        "logout",
        "restart",
        "poweroff",
        "volume-up",
        "volume-down",
        "volume-mute",
        "brightness-up",
        "brightness-down",
        "screenshot",
        "screenshot-area",
        "night-light-on",
        "night-light-off",
        "night-light-auto",
        "night-light-toggle",
        "do-not-disturb-on",
        "do-not-disturb-off",
        "do-not-disturb-toggle",
        "speech-toggle",
        "speak-status",
        "screen-keyboard-toggle",
        "write-image PATH",
    ];

    pub fn parse(line: &str) -> Result<Self, String> {
        // The path may have spaces; only the line's end is trimmed from it.
        let line = line.trim_start().trim_end_matches(['\n', '\r']);
        if let Some(path) = line.strip_prefix("write-image ") {
            let path = PathBuf::from(path);
            return if path.is_absolute() {
                Ok(Self::WriteImage(path))
            } else {
                Err("write-image needs an absolute path".into())
            };
        }
        match line.trim() {
            "reload" => Ok(Self::Reload),
            "quit" => Ok(Self::Quit),
            "plugins" => Ok(Self::Plugins),
            "run" => Ok(Self::Run),
            "edit-panel" => Ok(Self::EditPanel),
            "version" => Ok(Self::Version),
            "wallpaper-next" => Ok(Self::WallpaperNext),
            "wallpaper-prev" => Ok(Self::WallpaperPrev),
            "lock" => Ok(Self::Lock),
            "screensaver" => Ok(Self::Screensaver),
            "screensaver-edit" => Ok(Self::ScreensaverEdit),
            "sleep" => Ok(Self::Session(crate::session::Action::Sleep)),
            "logout" => Ok(Self::Session(crate::session::Action::LogOut)),
            "restart" => Ok(Self::Session(crate::session::Action::Restart)),
            "poweroff" => Ok(Self::Session(crate::session::Action::PowerOff)),
            "volume-up" => Ok(Self::VolumeUp),
            "volume-down" => Ok(Self::VolumeDown),
            "volume-mute" => Ok(Self::VolumeMute),
            "brightness-up" => Ok(Self::BrightnessUp),
            "brightness-down" => Ok(Self::BrightnessDown),
            "screenshot" => Ok(Self::Screenshot),
            "screenshot-area" => Ok(Self::ScreenshotArea),
            "night-light-on" => Ok(Self::NightLight(Some(true))),
            "night-light-off" => Ok(Self::NightLight(Some(false))),
            "night-light-auto" => Ok(Self::NightLight(None)),
            "night-light-toggle" => Ok(Self::NightLightToggle),
            "do-not-disturb-on" => Ok(Self::Quiet(Some(true))),
            "do-not-disturb-off" => Ok(Self::Quiet(Some(false))),
            "do-not-disturb-toggle" => Ok(Self::Quiet(None)),
            "speech-toggle" => Ok(Self::SpeechToggle),
            "speak-status" => Ok(Self::SpeakStatus),
            "screen-keyboard-toggle" => Ok(Self::ScreenKeyboardToggle),
            "" => Err("empty command".into()),
            other => Err(format!(
                "unknown command \"{other}\" (known: {})",
                Self::ALL.join(", ")
            )),
        }
    }
}

/// Path of the control socket for the current Wayland display.
pub fn socket_path() -> Option<PathBuf> {
    jantar_config::runtime_file("jantar", "sock")
}

/// Bind the control socket. Fails if another jantar-shell answers on it; a stale socket
/// file (left by a crash) is replaced.
pub fn bind(path: &PathBuf) -> io::Result<UnixListener> {
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("another jantar-shell is running ({})", path.display()),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Client side: send one command and return the reply line.
pub fn send(command: &str) -> io::Result<String> {
    let path = socket_path().ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    let mut stream = UnixStream::connect(&path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "cannot connect to {} (is jantar-shell running?): {e}",
                path.display()
            ),
        )
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(format!("{command}\n").as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply.trim_end().to_owned())
}

/// Server side: accumulate bytes of one connection until a full line arrives.
#[derive(Default)]
pub struct LineReader {
    buf: Vec<u8>,
}

/// What reading from a connection produced.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// No full line yet; wait for more data.
    Pending,
    /// A full line (without the newline), or what was sent before the client closed.
    Line(String),
    /// The client closed without sending anything, or sent garbage.
    Invalid(String),
}

impl LineReader {
    /// Read what is available from a non-blocking stream.
    pub fn read_from(&mut self, mut stream: &UnixStream) -> Incoming {
        let mut chunk = [0u8; 128];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => return self.finish(true),
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    if self.buf.contains(&b'\n') || self.buf.len() > MAX_LINE {
                        return self.finish(false);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Incoming::Pending,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Incoming::Invalid(e.to_string()),
            }
        }
    }

    fn finish(&mut self, eof: bool) -> Incoming {
        if self.buf.len() > MAX_LINE {
            return Incoming::Invalid("command too long".into());
        }
        let line = match self.buf.iter().position(|&b| b == b'\n') {
            Some(i) => &self.buf[..i],
            None if eof && !self.buf.is_empty() => &self.buf[..],
            None => return Incoming::Invalid("connection closed without a command".into()),
        };
        match std::str::from_utf8(line) {
            Ok(s) => Incoming::Line(s.to_owned()),
            Err(_) => Incoming::Invalid("command is not UTF-8".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        assert_eq!(Command::parse("reload\n"), Ok(Command::Reload));
        assert_eq!(Command::parse("  quit "), Ok(Command::Quit));
        assert_eq!(Command::parse("edit-panel"), Ok(Command::EditPanel));
        assert!(Command::parse("").is_err());
        assert_eq!(
            Command::parse("write-image /home/a/My image.iso\n"),
            Ok(Command::WriteImage(PathBuf::from("/home/a/My image.iso")))
        );
        assert!(Command::parse("write-image image.iso").is_err());
        assert!(
            Command::parse("reboot")
                .expect_err("unknown")
                .contains("unknown command")
        );
    }

    #[test]
    fn reads_lines_in_pieces() {
        let (a, mut b) = UnixStream::pair().expect("pair");
        a.set_nonblocking(true).expect("nonblocking");
        let mut r = LineReader::default();
        assert_eq!(r.read_from(&a), Incoming::Pending);
        b.write_all(b"rel").expect("write");
        assert_eq!(r.read_from(&a), Incoming::Pending);
        b.write_all(b"oad\n").expect("write");
        assert_eq!(r.read_from(&a), Incoming::Line("reload".into()));
    }

    #[test]
    fn line_without_newline_at_eof() {
        let (a, mut b) = UnixStream::pair().expect("pair");
        a.set_nonblocking(true).expect("nonblocking");
        b.write_all(b"quit").expect("write");
        drop(b);
        assert_eq!(LineReader::default().read_from(&a), Incoming::Line("quit".into()));
    }

    #[test]
    fn rejects_long_and_empty() {
        let (a, mut b) = UnixStream::pair().expect("pair");
        a.set_nonblocking(true).expect("nonblocking");
        b.write_all(&[b'x'; MAX_LINE + 10]).expect("write");
        assert!(matches!(
            LineReader::default().read_from(&a),
            Incoming::Invalid(_)
        ));

        let (a, b) = UnixStream::pair().expect("pair");
        a.set_nonblocking(true).expect("nonblocking");
        drop(b);
        assert!(matches!(
            LineReader::default().read_from(&a),
            Incoming::Invalid(_)
        ));
    }

    #[test]
    fn bind_replaces_stale_and_refuses_live() {
        let dir = std::env::temp_dir().join(format!("jantar-ipc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("test.sock");
        // Stale: a socket file nobody listens on.
        drop(UnixListener::bind(&path).expect("bind"));
        let live = bind(&path).expect("stale socket replaced");
        let err = bind(&path).expect_err("second instance refused");
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
        drop(live);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
