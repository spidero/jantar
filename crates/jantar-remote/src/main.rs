//! The remote desktop's gate (package jantar-remote, used by its plugin when the screen is
//! open to a network):
//!
//!     jantar-remote setup [--replace]     for the user: see `setup`
//!     jantar-remote fingerprint
//!     jantar-remote state                 for the settings window: see `setup`
//!     jantar-remote login
//!     jantar-remote check LIST
//!     jantar-remote gate ADDRESS PORT LIST SOCKET PEERS PARENT
//!     jantar-remote gate-all ADDRESS PORT SOCKET PEERS PARENT
//!
//! `gate` listens on ADDRESS:PORT and passes on to wayvnc's SOCKET (in a directory only the
//! user can enter) the connections of the computers in LIST. Any other is closed at once:
//! nothing it sends is read, and wayvnc never hears of it. (The kernel could drop such
//! packets itself, but on a TCP socket it lets only an administrator ask for that.)
//! `gate-all` passes on every connection: a command of its own, so that no text in a list can
//! mean "everybody".
//! The list is a second fence, not the first: addresses can be forged on a local network, so
//! the password and encryption, which are wayvnc's, stay required.
//!
//! PEERS is a file with the gate's process number and the addresses now connected, a line
//! each: wayvnc itself sees only the socket. PARENT is wayvnc's process number; the gate
//! ends with it, however it ends.

mod list;
mod setup;

use std::io;
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, getppid, set_parent_process_death_signal};

/// The list is empty or wrong (the plugin tells the user).
const BAD_LIST: u8 = 87;
/// Connections at a time; more are closed as if they were not listed.
const MOST: usize = 16;
/// The same from one computer, so that one cannot take every place (they are taken before any
/// password).
const MOST_EACH: usize = 4;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let checked = |l: &str| {
        list::parse(l).map_err(|e| {
            eprintln!("jantar-remote: {e}");
            ExitCode::from(BAD_LIST)
        })
    };
    match args[..] {
        ["setup"] => told(setup::run(false)),
        ["setup", "--replace"] => told(setup::run(true)),
        ["fingerprint"] => told(setup::fingerprint().map(|f| println!("{f}"))),
        ["state"] => told(setup::state().map(|s| print!("{s}"))),
        ["login"] => told(setup::login().map(|s| print!("{s}"))),
        ["check", list] => checked(list).map_or_else(|code| code, |_| ExitCode::SUCCESS),
        ["gate", address, port, list, socket, peers, parent] => match checked(list) {
            Ok(l) => open(address, port, Some(l), socket, peers, parent),
            Err(code) => code,
        },
        ["gate-all", address, port, socket, peers, parent] => {
            open(address, port, None, socket, peers, parent)
        }
        _ => usage(),
    }
}

fn open(
    address: &str,
    port: &str,
    allowed: Option<Vec<list::Net>>,
    socket: &str,
    peers: &str,
    parent: &str,
) -> ExitCode {
    let (Ok(port), Ok(parent)) = (port.parse::<u16>(), parent.parse()) else {
        return usage();
    };
    let gate = Gate {
        allowed,
        socket: socket.into(),
        peers: Peers::new(peers.into()),
    };
    let e = tied_to(parent)
        .and_then(|()| TcpListener::bind((address, port)))
        .and_then(|l| gate.peers.write().map(|()| l))
        .map(|l| Arc::new(gate).run(&l));
    if let Err(e) = e {
        eprintln!("jantar-remote: {address} port {port}: {e}");
    }
    ExitCode::FAILURE
}

fn told(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-remote: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: jantar-remote setup [--replace]   login, password and key for a network address\n\
        \x20      jantar-remote fingerprint         the key's, as a viewer shows it\n\
         (state and login are for the settings window; check, gate and gate-all for the plugin)"
    );
    ExitCode::from(2)
}

/// End when the parent does.
fn tied_to(parent: i32) -> io::Result<()> {
    set_parent_process_death_signal(Some(Signal::KILL))?;
    // It may have ended before that.
    if getppid().map(Pid::as_raw_pid) != Some(parent) {
        return Err(io::Error::other("the VNC server is gone"));
    }
    Ok(())
}

struct Gate {
    /// None: everybody.
    allowed: Option<Vec<list::Net>>,
    socket: PathBuf,
    peers: Peers,
}

impl Gate {
    fn run(self: Arc<Self>, listener: &TcpListener) {
        // Said once for each address (the first ones): a stranger cannot fill the log.
        let mut refused: Vec<IpAddr> = Vec::new();
        loop {
            match listener.accept() {
                Ok((viewer, from)) => {
                    let from = from.ip().to_canonical();
                    if !self.lets_in(from) {
                        if refused.len() < 64 && !refused.contains(&from) {
                            eprintln!("jantar-remote: {from} is not on the list");
                            refused.push(from);
                        }
                        continue;
                    }
                    let gate = Arc::clone(&self);
                    // (Without a thread the connection is closed.)
                    let _ = thread::Builder::new().spawn(move || {
                        if let Err(e) = gate.pass(&viewer, from) {
                            eprintln!("jantar-remote: {from}: {e}");
                        }
                    });
                }
                // Such as too many open files: it may pass.
                Err(e) => {
                    eprintln!("jantar-remote: {e}");
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    fn lets_in(&self, from: IpAddr) -> bool {
        self.allowed
            .as_ref()
            .is_none_or(|l| l.iter().any(|n| n.contains(from)))
    }

    /// Carry one connection until either side ends it.
    fn pass(&self, viewer: &TcpStream, from: IpAddr) -> io::Result<()> {
        let Some(_here) = self.peers.enter(from) else {
            return Err(io::Error::other("too many connections"));
        };
        let server = UnixStream::connect(&self.socket)?;
        viewer.set_nodelay(true)?;
        // A viewer whose computer vanished does not stay listed for good.
        rustix::net::sockopt::set_socket_keepalive(viewer, true)?;
        rustix::net::sockopt::set_tcp_keepidle(viewer, Duration::from_secs(30))?;
        rustix::net::sockopt::set_tcp_keepintvl(viewer, Duration::from_secs(10))?;
        rustix::net::sockopt::set_tcp_keepcnt(viewer, 3)?;
        let end = || {
            let _ = viewer.shutdown(Shutdown::Both);
            let _ = server.shutdown(Shutdown::Both);
        };
        thread::scope(|s| {
            let up = thread::Builder::new().spawn_scoped(s, || {
                let _ = io::copy(&mut &*viewer, &mut &server);
                end();
            });
            if up.is_ok() {
                let _ = io::copy(&mut &server, &mut &*viewer);
            }
            end();
        });
        Ok(())
    }
}

/// Who is connected, kept in a file for the plugin.
struct Peers {
    file: PathBuf,
    now: Mutex<Vec<IpAddr>>,
}

/// One connection's place on the list.
struct Here<'a>(&'a Peers, IpAddr);

impl Peers {
    fn new(file: PathBuf) -> Self {
        Self {
            file,
            now: Mutex::new(Vec::new()),
        }
    }

    fn enter(&self, from: IpAddr) -> Option<Here<'_>> {
        {
            let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
            if now.len() >= MOST || now.iter().filter(|a| same_computer(**a, from)).count() >= MOST_EACH {
                return None;
            }
            now.push(from);
            save(&self.file, &now);
        }
        Some(Here(self, from))
    }

    fn write(&self) -> io::Result<()> {
        store(
            &self.file,
            &self.now.lock().unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// One address; of IPv6 one network of 64 bits, as a computer there has as many as it likes.
fn same_computer(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V6(a), IpAddr::V6(b)) => a.segments()[..4] == b.segments()[..4],
        _ => a == b,
    }
}

impl Drop for Here<'_> {
    fn drop(&mut self) {
        let mut now = self.0.now.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(i) = now.iter().position(|a| *a == self.1) {
            now.remove(i);
        }
        save(&self.0.file, &now);
    }
}

fn save(file: &Path, now: &[IpAddr]) {
    if let Err(e) = store(file, now) {
        eprintln!("jantar-remote: {}: {e}", file.display());
    }
}

/// Written aside and renamed: a reader never sees half of it.
fn store(file: &Path, now: &[IpAddr]) -> io::Result<()> {
    let mut text = format!("{}\n", std::process::id());
    for a in now {
        text.push_str(&format!("{a}\n"));
    }
    let new = file.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    /// A server behind a gate for `allowed`; whether a viewer on this computer gets its
    /// greeting, and what the server got.
    fn greeted(name: &str, allowed: Option<&str>) -> (Option<String>, bool) {
        let dir = std::env::temp_dir().join(format!("jantar-gate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let server = UnixListener::bind(dir.join("vnc.sock")).expect("bind");
        server.set_nonblocking(true).expect("nonblocking");
        let gate = Arc::new(Gate {
            allowed: allowed.map(|l| list::parse(l).expect("list")),
            socket: dir.join("vnc.sock"),
            peers: Peers::new(dir.join("peers")),
        });
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let at = listener.local_addr().expect("address");
        thread::spawn({
            let gate = Arc::clone(&gate);
            move || gate.run(&listener)
        });
        let mut viewer = TcpStream::connect(at).expect("connect");
        viewer
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let mut came = None;
        for _ in 0..50 {
            if let Ok((c, _)) = server.accept() {
                came = Some(c);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let reached = came.is_some();
        if let Some(mut c) = came {
            c.set_nonblocking(false).expect("blocking");
            let peers = std::fs::read_to_string(dir.join("peers")).expect("peers");
            assert_eq!(peers, format!("{}\n127.0.0.1\n", std::process::id()));
            viewer.write_all(b"hello").expect("write");
            let mut five = [0; 5];
            c.read_exact(&mut five).expect("read");
            c.write_all(&five).expect("write");
        }
        // The server's side is closed by now: so is the viewer's.
        let mut got = String::new();
        let got = viewer.read_to_string(&mut got).is_ok().then_some(got);
        for _ in 0..100 {
            if gate.peers.now.lock().expect("lock").is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(gate.peers.now.lock().expect("lock").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        (got, reached)
    }

    #[test]
    fn a_listed_computer_reaches_the_server() {
        assert_eq!(
            greeted("in", Some("10.0.0.0/8, 127.0.0.1")),
            (Some("hello".into()), true)
        );
    }

    #[test]
    fn one_computer_cannot_take_every_place() {
        let file = std::env::temp_dir().join(format!("jantar-gate-places-{}", std::process::id()));
        let peers = Peers::new(file.clone());
        let ip = |s: &str| s.parse::<IpAddr>().expect("address");
        let mut here: Vec<_> = (0..MOST_EACH).map(|_| peers.enter(ip("10.0.0.1"))).collect();
        assert!(here.iter().all(Option::is_some));
        assert!(peers.enter(ip("10.0.0.1")).is_none());
        here.push(peers.enter(ip("10.0.0.2")));
        assert!(here.last().expect("one").is_some(), "another one still comes in");
        // It left: its place is free again.
        here.remove(0);
        assert!(peers.enter(ip("10.0.0.1")).is_some());
        assert!(same_computer(ip("2001:db8::1"), ip("2001:db8::ffff:1")));
        assert!(!same_computer(ip("2001:db8::1"), ip("2001:db8:0:1::1")));
        drop(here);
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn without_a_list_everybody_does() {
        assert_eq!(greeted("all", None), (Some("hello".into()), true));
    }

    #[test]
    fn another_one_is_closed_and_the_server_hears_nothing() {
        let (got, reached) = greeted("out", Some("10.0.0.0/8, 127.0.0.2"));
        assert!(!reached);
        // Closed (or reset), with nothing sent.
        assert!(got.is_none_or(|g| g.is_empty()));
    }
}
