//! One process for all terminal windows: the first `jantar-term` listens on a socket in
//! `$XDG_RUNTIME_DIR`, later ones ask it for a window (or tab) and exit at once.
//!
//! A request is NUL-separated: a version tag, the kind ("window", "tab" or "toggle"), the caller's
//! working directory, then the command and its arguments (none: the shell). The server
//! answers "ok". The runtime directory belongs to the user alone (0700), so only the
//! user's own programs can connect.

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use smithay_client_toolkit::reexports::calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken, generic::Generic,
};

use crate::app::App;

const TAG: &str = "jantar-term 1";
/// Requests larger than this are refused (a command line is far smaller).
const MAX_REQUEST: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Window,
    Tab,
    /// Show or hide the quake terminal.
    Toggle,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Request {
    pub kind: Kind,
    pub cwd: Option<PathBuf>,
    pub command: Vec<String>,
}

impl Request {
    fn encode(&self) -> Vec<u8> {
        let kind = match self.kind {
            Kind::Window => "window",
            Kind::Tab => "tab",
            Kind::Toggle => "toggle",
        };
        let cwd = self.cwd.as_ref().and_then(|p| p.to_str()).unwrap_or_default();
        let mut fields = vec![TAG, kind, cwd];
        fields.extend(self.command.iter().map(String::as_str));
        fields.join("\0").into_bytes()
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut fields = text.split('\0');
        if fields.next()? != TAG {
            return None;
        }
        let kind = match fields.next()? {
            "window" => Kind::Window,
            "tab" => Kind::Tab,
            "toggle" => Kind::Toggle,
            _ => return None,
        };
        let cwd = Some(fields.next()?).filter(|c| !c.is_empty()).map(PathBuf::from);
        Some(Self {
            kind,
            cwd,
            command: fields.map(str::to_string).collect(),
        })
    }
}

/// The socket of this Wayland display's terminal server.
fn socket_path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    let display: String = display
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(dir.join(format!("jantar-term-{display}.sock")))
}

/// Whether a terminal server answers on this display.
pub fn running() -> bool {
    socket_path().is_some_and(|p| UnixStream::connect(p).is_ok())
}

/// Hand `request` to a running terminal; Err when none answers.
pub fn send(request: &Request) -> io::Result<()> {
    let path = socket_path().ok_or_else(|| io::Error::other("no XDG_RUNTIME_DIR"))?;
    let mut stream = UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(&request.encode())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut answer = String::new();
    stream.take(64).read_to_string(&mut answer)?;
    if answer == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(format!("the terminal answered {answer:?}")))
    }
}

/// The listening socket; removed when dropped.
pub struct Server {
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Become the server: None when another process already is (or there is no runtime
/// directory); then this process runs alone.
pub fn listen() -> Option<(UnixListener, Server)> {
    let path = socket_path()?;
    match UnixListener::bind(&path) {
        Ok(listener) => Some((listener, Server { path })),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            // A socket left by a terminal that crashed: nobody answers on it.
            if UnixStream::connect(&path).is_ok() {
                return None;
            }
            let _ = std::fs::remove_file(&path);
            UnixListener::bind(&path)
                .ok()
                .map(|listener| (listener, Server { path }))
        }
        Err(e) => {
            log::warn!("{}: {e}", path.display());
            None
        }
    }
}

/// Serve requests in the event loop: each connection is read as it arrives.
pub fn serve(handle: &LoopHandle<'static, App>, listener: UnixListener) -> io::Result<RegistrationToken> {
    listener.set_nonblocking(true)?;
    let inner = handle.clone();
    let token = handle
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            move |_, listener, _| {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => accept(&inner, stream),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => {
                            log::warn!("terminal socket: {e}");
                            break;
                        }
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
    Ok(token)
}

fn accept(handle: &LoopHandle<'static, App>, stream: UnixStream) {
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut got = Vec::new();
    let inserted = handle.insert_source(
        Generic::new(stream, Interest::READ, Mode::Level),
        move |_, stream, app| {
            let mut s: &UnixStream = stream;
            let mut buf = [0u8; 4096];
            loop {
                match s.read(&mut buf) {
                    Ok(0) => {
                        let answer = match Request::decode(&got) {
                            Some(request) => {
                                app.open(request);
                                "ok"
                            }
                            None => "bad request",
                        };
                        // Best effort: the caller may be gone already.
                        let _ = s.write(answer.as_bytes());
                        return Ok(PostAction::Remove);
                    }
                    Ok(n) => {
                        got.extend_from_slice(&buf[..n]);
                        if got.len() > MAX_REQUEST {
                            return Ok(PostAction::Remove);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return Ok(PostAction::Remove),
                }
            }
        },
    );
    if let Err(e) = inserted {
        log::warn!("terminal socket: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_survive_the_trip() {
        let request = Request {
            kind: Kind::Window,
            cwd: Some(PathBuf::from("/home/x/dir with space")),
            command: vec!["vim".into(), "a\nb".into()],
        };
        assert_eq!(Request::decode(&request.encode()), Some(request));
        let shell = Request {
            kind: Kind::Tab,
            cwd: None,
            command: Vec::new(),
        };
        assert_eq!(Request::decode(&shell.encode()), Some(shell));
        assert_eq!(Request::decode(b"other 1\0window\0"), None);
        assert_eq!(Request::decode(b"jantar-term 1\0spawn\0"), None);
    }
}
