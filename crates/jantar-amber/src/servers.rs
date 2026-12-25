//! Servers shown as folders: the system mounts them, amber browses the mount like any
//! other folder (so copying, F3, archives and plugins work there as well).
//!
//! SFTP goes through `sshfs` (keys, agent and `~/.ssh/config` as `ssh` has them),
//! or through gvfs when sshfs is missing; SMB, FTP and WebDAV through gvfs (`gio
//! mount`, seen as folders with `gvfs-fuse`). Mounting runs in a thread that asks the
//! window (login, password, an unknown host key) through [`Event::Ask`] and waits for
//! a [`Reply`]. Passwords are only handed to the mounting program, never kept.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How long a mounting program may take before it is given up on.
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Sftp,
    Smb,
    Ftp,
    /// FTP with TLS asked for after connecting (AUTH TLS, port 21).
    Ftps,
    /// FTP over TLS from the start (port 990).
    Ftpis,
    Dav,
    Davs,
}

impl Scheme {
    fn of(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "sftp" | "ssh" => Self::Sftp,
            "smb" | "cifs" => Self::Smb,
            "ftp" => Self::Ftp,
            "ftps" | "ftpes" => Self::Ftps,
            "ftpis" => Self::Ftpis,
            "dav" | "webdav" => Self::Dav,
            "davs" | "webdavs" => Self::Davs,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sftp => "sftp",
            Self::Smb => "smb",
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
            Self::Ftpis => "ftpis",
            Self::Dav => "dav",
            Self::Davs => "davs",
        }
    }

    /// The gvfs backend that serves it (`gvfsd-<backend>`).
    fn backend(self) -> &'static str {
        match self {
            Self::Sftp => "sftp",
            Self::Smb => "smb",
            Self::Ftp | Self::Ftps | Self::Ftpis => "ftp",
            Self::Dav | Self::Davs => "dav",
        }
    }

    /// As people know it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Sftp => "SFTP",
            Self::Smb => "SMB",
            Self::Ftp => "FTP",
            Self::Ftps | Self::Ftpis => "FTPS",
            Self::Dav | Self::Davs => "WebDAV",
        }
    }
}

/// A server's address: `sftp://user@host:port/path`, `smb://host/share`, or the
/// `user@host:path` of `scp` (SFTP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub scheme: Scheme,
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    /// From the root ("/srv"), or from the home folder over SFTP ("docs", as `scp`
    /// writes it); empty for the server's start folder.
    pub path: String,
}

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (scheme, rest, scp) = match text.split_once("://") {
            Some((scheme, rest)) => (Scheme::of(scheme)?, rest, false),
            None if text.contains(':') || text.contains('@') => (Scheme::Sftp, text, true),
            None => return None,
        };
        let (user, rest) = match rest.rsplit_once('@') {
            Some((user, rest)) if !user.is_empty() && !user.contains('/') => (Some(user.to_owned()), rest),
            _ => (None, rest),
        };
        let (host, port, path) = if scp {
            // user@host:path, the path from the home folder (or "/" on).
            let (host, path) = rest.split_once(':').unwrap_or((rest, ""));
            let path = match path.strip_prefix('/') {
                Some(abs) => format!("/{abs}"),
                None => path.to_owned(),
            };
            (host.to_owned(), None, path)
        } else {
            let (hostport, path, slash) = match rest.split_once('/') {
                Some((hostport, path)) => (hostport, path, true),
                None => (rest, "", false),
            };
            let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
                let (host, after) = v6.split_once(']')?;
                (host, after.strip_prefix(':'))
            } else {
                match hostport.rsplit_once(':') {
                    Some((host, port)) => (host, Some(port)),
                    None => (hostport, None),
                }
            };
            let port = match port {
                Some(p) => Some(p.parse::<u16>().ok().filter(|&p| p > 0)?),
                None => None,
            };
            // A path in an address is from the root (`sftp://host/srv`, over SFTP
            // `sftp://host/` too); none: the server's start folder (the home folder
            // over SFTP).
            let path = path.trim_end_matches('/');
            let path = match path.strip_prefix('~') {
                // `/~/docs`, as amber names a mount of the home folder: from the home folder.
                Some(home) if scheme == Scheme::Sftp && (home.is_empty() || home.starts_with('/')) => {
                    home.trim_start_matches('/').to_owned()
                }
                _ if path.is_empty() && slash && scheme == Scheme::Sftp => "/".to_owned(),
                _ if path.is_empty() => String::new(),
                _ => format!("/{path}"),
            };
            (host.to_owned(), port, path)
        };
        let valid = |c: char| c.is_alphanumeric() || "-._:".contains(c);
        // A leading '-' would be an option of ssh or sshfs (-oProxyCommand=…).
        if host.is_empty() || host.starts_with('-') || !host.chars().all(valid) {
            return None;
        }
        if let Some(u) = &user
            && (u.starts_with('-')
                || u.contains(':')
                || u.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            return None;
        }
        Some(Self {
            scheme,
            user,
            host,
            port,
            path,
        })
    }

    /// Whether `text` carries a password (`user:password@host`): such an address is
    /// refused, the password is asked for and never written anywhere.
    pub fn has_password(text: &str) -> bool {
        let rest = text.trim().split_once("://").map_or(text.trim(), |(_, r)| r);
        let authority = rest.split('/').next().unwrap_or("");
        authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
    }

    /// As gvfs takes it.
    pub fn uri(&self) -> String {
        let user = self.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        let path = self.path.trim_start_matches('/');
        format!("{}://{user}{host}{port}/{path}", self.scheme.name())
    }

    /// `user@host` (with `:port`), as the server is named in dialogs and places.
    pub fn label(&self) -> String {
        let user = self.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        format!("{user}{}{port}", self.host)
    }

    /// The `ssh` destination and options of the port.
    fn ssh_target(&self) -> (String, Vec<String>) {
        let user = self.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        let port = self
            .port
            .map(|p| vec!["-p".to_owned(), p.to_string()])
            .unwrap_or_default();
        (format!("{user}{}", self.host), port)
    }
}

/// How a server gets mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Sshfs,
    Gio,
}

/// One program (or part of gvfs) servers need, and whether it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    pub name: &'static str,
    /// The package that brings it on this system.
    pub package: &'static str,
    /// What it is for ("SFTP", "SMB, FTP, WebDAV").
    pub serves: String,
    pub found: bool,
}

/// The programs found for servers.
#[derive(Debug, Clone, Default)]
pub struct Tools {
    pub sshfs: Option<PathBuf>,
    pub ssh: Option<PathBuf>,
    pub fusermount: Option<PathBuf>,
    pub gio: Option<PathBuf>,
    /// gvfs shows its mounts as folders (`gvfsd-fuse`).
    pub gvfs_fuse: bool,
    /// The gvfs backends found (`gvfsd-<name>`).
    pub backends: Vec<String>,
    family: Family,
}

/// Where package names come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Family {
    #[default]
    Debian,
    Arch,
    Fedora,
}

/// Where gvfs keeps its programs, by distribution.
const GVFS_DIRS: [&str; 4] = ["/usr/libexec", "/usr/lib/gvfs", "/usr/lib", "/usr/libexec/gvfs"];

impl Tools {
    pub fn find() -> Self {
        let program = |names: &[&str]| jantar_config::find_program("", names);
        let gvfs = |name: &str| GVFS_DIRS.iter().any(|d| Path::new(d).join(name).is_file());
        let backends = ["sftp", "smb", "ftp", "dav"]
            .into_iter()
            .filter(|b| gvfs(&format!("gvfsd-{b}")))
            .map(str::to_owned)
            .collect();
        let family = if Path::new("/usr/bin/pacman").exists() {
            Family::Arch
        } else if Path::new("/usr/bin/rpm").exists() && !Path::new("/usr/bin/dpkg").exists() {
            Family::Fedora
        } else {
            Family::Debian
        };
        Self {
            sshfs: program(&["sshfs"]),
            ssh: program(&["ssh"]),
            fusermount: program(&["fusermount3", "fusermount"]),
            gio: program(&["gio"]),
            gvfs_fuse: gvfs("gvfsd-fuse"),
            backends,
            family,
        }
    }

    fn gvfs_serves(&self, scheme: Scheme) -> bool {
        self.gio.is_some() && self.gvfs_fuse && self.backends.iter().any(|b| b == scheme.backend())
    }

    /// How `scheme` gets mounted here; None when something is missing ([`Tools::needs`]
    /// says what).
    pub fn how(&self, scheme: Scheme) -> Option<How> {
        let sshfs = self.sshfs.is_some() && self.ssh.is_some() && self.fusermount.is_some();
        if scheme == Scheme::Sftp && sshfs {
            Some(How::Sshfs)
        } else if self.gvfs_serves(scheme) {
            Some(How::Gio)
        } else {
            None
        }
    }

    /// What servers need, found or not, with the packages of this system.
    pub fn needs(&self) -> Vec<Need> {
        let pkg = |debian: &'static str, arch: &'static str, fedora: &'static str| match self.family {
            Family::Debian => debian,
            Family::Arch => arch,
            Family::Fedora => fedora,
        };
        let backend = |b: &str| self.backends.iter().any(|x| x == b);
        let mut out = vec![
            Need {
                name: "ssh",
                package: pkg("openssh-client", "openssh", "openssh-clients"),
                serves: "SFTP".into(),
                found: self.ssh.is_some(),
            },
            Need {
                name: "sshfs",
                package: pkg("sshfs", "sshfs", "fuse-sshfs"),
                serves: "SFTP".into(),
                found: self.sshfs.is_some() && self.fusermount.is_some(),
            },
            Need {
                name: "gio",
                package: pkg("libglib2.0-bin", "glib2", "glib2"),
                serves: "SMB, FTP, WebDAV".into(),
                found: self.gio.is_some(),
            },
            Need {
                name: "gvfs-fuse",
                package: pkg("gvfs-fuse", "gvfs", "gvfs-fuse"),
                serves: "SMB, FTP, WebDAV".into(),
                found: self.gvfs_fuse,
            },
        ];
        // The backends: Debian and Fedora have most in one package, smb apart on Arch
        // and Fedora.
        let (smb_pkg, other_pkg) = (
            pkg("gvfs-backends", "gvfs-smb", "gvfs-smb"),
            pkg("gvfs-backends", "gvfs", "gvfs"),
        );
        out.push(Need {
            name: "gvfsd-smb",
            package: smb_pkg,
            serves: "SMB".into(),
            found: backend("smb"),
        });
        out.push(Need {
            name: "gvfsd-ftp, gvfsd-dav",
            package: other_pkg,
            serves: "FTP, FTPS, WebDAV".into(),
            found: backend("ftp") && backend("dav"),
        });
        out
    }

    /// The packages that `scheme` still needs here.
    pub fn missing_for(&self, scheme: Scheme) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = self
            .needs()
            .into_iter()
            .filter(|n| !n.found)
            .filter(|n| match scheme {
                Scheme::Sftp => n.serves.contains("SFTP"),
                _ => n.serves.contains(scheme.title()) || n.name == "gio" || n.name == "gvfs-fuse",
            })
            .map(|n| n.package)
            .collect();
        out.dedup();
        out
    }
}

/// What the mounting thread asks the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    User {
        default: String,
    },
    Domain {
        default: String,
    },
    Password,
    /// A question with answers (gvfs': an unknown key, …); `message` its lines.
    Choice {
        message: Vec<String>,
        choices: Vec<String>,
    },
    /// The key of a server `ssh` does not know yet: connect (and remember it)?
    HostKey {
        fingerprints: Vec<String>,
    },
}

/// The window's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Text(String),
    Choice(usize),
    Cancel,
}

/// What a mounting thread tells the window.
#[derive(Debug)]
pub enum Event {
    Ask(Prompt),
    /// Mounted: the folder to show; or why not (None: cancelled).
    Done(Result<PathBuf, Option<String>>),
}

/// The thread's side of the conversation.
struct Talk {
    events: Box<dyn Fn(Event) + Send>,
    replies: mpsc::Receiver<Reply>,
    stop: Arc<AtomicBool>,
}

impl Talk {
    fn ask(&self, prompt: Prompt) -> Option<Reply> {
        (self.events)(Event::Ask(prompt));
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            match self.replies.recv_timeout(Duration::from_millis(200)) {
                Ok(Reply::Cancel) => return None,
                Ok(reply) => return Some(reply),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Mount `address` in a thread: `events` gets the questions and the end, `replies`
/// carries the answers; `stop` gives up (the program is stopped).
pub fn connect(
    address: Address,
    how: How,
    tools: Tools,
    events: impl Fn(Event) + Send + 'static,
    replies: mpsc::Receiver<Reply>,
    stop: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let talk = Talk {
            events: Box::new(events),
            replies,
            stop,
        };
        let result = match how {
            How::Sshfs => sshfs(&address, &tools, &talk),
            How::Gio => gio(&address, &tools, &talk),
        };
        let result = if talk.stopped() { Err(None) } else { result };
        // The new mount's folder is a server's root at once (its ".." hidden).
        forget_roots();
        match &result {
            Ok(dir) => log::info!("server {} mounted at {}", address.label(), dir.display()),
            Err(Some(e)) => log::info!("server {}: {e}", address.label()),
            Err(None) => log::info!("server {}: cancelled", address.label()),
        }
        (talk.events)(Event::Done(result));
    });
}

/// Where amber mounts SFTP servers (with sshfs).
pub fn mounts_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("jantar/servers"))
}

/// The socket of the ssh connection an sshfs mount at `point` shares (short: socket
/// paths are limited to about 100 bytes).
pub fn control_path(point: &Path) -> Option<PathBuf> {
    // FNV-1a of the mount point: the same folder, the same socket, in every amber.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in point.as_os_str().as_encoded_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    Some(mounts_dir()?.parent()?.join(format!("ssh/{h:016x}")))
}

/// A server mounted with sshfs whose connection amber shares: commands run there, on
/// the server's own disk (a copy within the server does not go through this computer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// The mount point and the server's folder it shows (`""`: the home folder).
    pub point: PathBuf,
    base: String,
    /// `user@host`, as ssh takes it.
    target: String,
    socket: PathBuf,
}

impl Remote {
    /// The server `path` is on, when its connection can be shared (else `None`: the
    /// work goes through the mount as anywhere else).
    pub fn of(path: &Path) -> Option<Self> {
        let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
        let dir = mounts_dir()?;
        let (point, source) = sshfs_mounts(&mountinfo)
            .into_iter()
            .filter(|(p, _)| p.starts_with(&dir) && path.starts_with(p))
            .max_by_key(|(p, _)| p.as_os_str().len())?;
        let socket = control_path(&point)?;
        if !socket.exists() {
            return None;
        }
        let (host, base) = split_source(&source);
        let remote = Self {
            point,
            base: base.to_owned(),
            target: host.replace(['[', ']'], ""),
            socket,
        };
        let stop = AtomicBool::new(false);
        let (ok, _, _) = run(remote.ssh(&["-O", "check"]), None, &stop).ok()?;
        if !ok {
            return None;
        }
        // An account that may only use SFTP (ForceCommand internal-sftp) answers every
        // command with success and runs none: asked to say a word, it says nothing.
        let mut probe = remote.ssh(&["-T"]);
        probe.arg("echo jantar-shell-ok");
        let (ok, out, _) = run_for(probe, None, &stop, Some(Duration::from_secs(10))).ok()?;
        (ok && out.contains("jantar-shell-ok")).then_some(remote)
    }

    fn ssh(&self, extra: &[&str]) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args(ssh_config())
            .arg("-S")
            .arg(&self.socket)
            .args(["-o", "ControlMaster=no", "-o", "BatchMode=yes"])
            // The command is amber's own, whatever ~/.ssh/config asks to run there.
            .args(["-o", "RemoteCommand=none"])
            .args(extra)
            .args(["--", &self.target]);
        cmd
    }

    /// `local` (under the mount point) as the server names it.
    pub fn path(&self, local: &Path) -> Option<String> {
        let rest = local.strip_prefix(&self.point).ok()?.to_str()?;
        let base = match self.base.trim_end_matches('/') {
            // "/" is the root, "" the home folder.
            "" if !self.base.is_empty() => "/",
            b => b,
        };
        Some(match (base, rest) {
            ("", "") => ".".to_owned(),
            ("", r) => r.to_owned(),
            (b, "") => b.to_owned(),
            ("/", r) => format!("/{r}"),
            (b, r) => format!("{b}/{r}"),
        })
    }

    /// Run `words` (a program and its arguments, quoted for the server's shell) there,
    /// until done or `stop`.
    pub fn run(&self, words: &[&str], stop: &AtomicBool) -> std::io::Result<()> {
        let line = words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ");
        // In a terminal of its own there: when amber stops waiting (Stop), the
        // connection's end hangs the terminal up and the command ends with it, instead
        // of copying or deleting on to the end.
        let mut cmd = self.ssh(&["-tt", "-q"]);
        cmd.arg(&line);
        log::info!("on the server {}: {line}", self.target);
        let (ok, out, err) = run_for(cmd, None, stop, None)?;
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
        }
        if ok {
            Ok(())
        } else {
            // The terminal brings the command's errors on its output.
            let said = if err.trim().is_empty() { &out } else { &err };
            Err(std::io::Error::other(last_line(said)))
        }
    }
}

/// `user@host:path` → (`user@host`, `path`); the host's own `:` are in brackets.
fn split_source(source: &str) -> (&str, &str) {
    let cut = match source.find("]:") {
        Some(i) => Some(i + 1),
        None => source.find(':'),
    };
    match cut {
        Some(i) => (&source[..i], &source[i + 1..]),
        None => (source, ""),
    }
}

/// `word` for a POSIX shell: in single quotes, its own quotes escaped.
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// sshfs keeps folders' contents for a while: something made or removed in `dir` on
/// the server's side shows only after a change through the mount, made here.
pub fn refresh(dir: &Path) {
    let probe = dir.join(format!(".jantar-refresh-{}", std::process::id()));
    if std::fs::File::create(&probe).is_ok() {
        let _ = std::fs::remove_file(&probe);
    }
}

/// gvfs' folder of mounts.
fn gvfs_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("gvfs"))
}

/// The servers mounted now: (name, folder), by name. Amber's sshfs mounts and gvfs' ones.
pub fn mounted() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = roots().into_iter().map(|(dir, name)| (name, dir)).collect();
    out.sort();
    out
}

/// The servers' folders and their names as addresses (`sftp://host/srv`, `smb://nas/foto`),
/// the longest first; read again at most once a second.
pub fn roots() -> Vec<(PathBuf, String)> {
    let Ok(mut cache) = ROOTS.lock() else {
        return Vec::new();
    };
    if let Some((at, roots)) = cache.as_ref()
        && at.elapsed() < Duration::from_secs(1)
    {
        return roots.clone();
    }
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut roots = Vec::new();
    if let Some(dir) = mounts_dir() {
        for (point, source) in sshfs_mounts(&mountinfo) {
            if point.starts_with(&dir) {
                roots.push((point, sshfs_label(&source)));
            }
        }
    }
    if let Some(dir) = gvfs_dir()
        && let Ok(list) = std::fs::read_dir(&dir)
    {
        for item in list.flatten() {
            roots.push((item.path(), gvfs_label(&item.file_name().to_string_lossy())));
        }
    }
    roots.sort_by_key(|(p, _)| std::cmp::Reverse(p.as_os_str().len()));
    *cache = Some((Instant::now(), roots.clone()));
    roots
}

type Roots = Vec<(PathBuf, String)>;
static ROOTS: std::sync::Mutex<Option<(Instant, Roots)>> = std::sync::Mutex::new(None);

/// Read the servers' folders anew next time (a server was just mounted).
fn forget_roots() {
    if let Ok(mut cache) = ROOTS.lock() {
        *cache = None;
    }
}

/// The server folder `path` is in: (its folder, its name).
pub fn root_of(path: &Path) -> Option<(PathBuf, String)> {
    roots().into_iter().find(|(root, _)| path.starts_with(root))
}

/// `host:/srv` → `sftp://host/srv`; `ola@host:docs` (from the home folder) →
/// `sftp://ola@host/~/docs`.
fn sshfs_label(source: &str) -> String {
    // "[fe80::1]:/srv": the host's own ':' are in brackets.
    let (host, path) = split_source(source);
    let path = match path {
        "" => "/~".to_owned(),
        p if p.starts_with('/') => p.trim_end_matches('/').to_owned(),
        p => format!("/~/{}", p.trim_end_matches('/')),
    };
    format!("sftp://{host}{path}")
}

/// The sshfs mounts of a mountinfo text: (mount point, source).
fn sshfs_mounts(mountinfo: &str) -> Vec<(PathBuf, String)> {
    mountinfo
        .lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            let source = right.strip_prefix("fuse.sshfs ")?.split(' ').next()?;
            let point = left.split(' ').nth(4).map(crate_unescape)?;
            Some((PathBuf::from(point), crate_unescape(source)))
        })
        .collect()
}

/// Whether an error reading a server's folder means its connection is gone.
pub fn gone(e: &std::io::Error) -> bool {
    // ENOTCONN (a dead FUSE mount), EIO, ECONNABORTED, ETIMEDOUT, EHOSTUNREACH.
    matches!(e.raw_os_error(), Some(107 | 5 | 103 | 110 | 113))
}

/// The sshfs mount points of a mountinfo text.
fn sshfs_points(mountinfo: &str) -> Vec<PathBuf> {
    mountinfo
        .lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            right
                .starts_with("fuse.sshfs ")
                .then(|| left.split(' ').nth(4).map(crate_unescape))
                .flatten()
        })
        .map(PathBuf::from)
        .collect()
}

fn crate_unescape(s: &str) -> String {
    crate::app::unescape_mount(s)
}

/// Whether the server at `address` (as typed) is among `mounted` ([`mounted`]).
pub fn is_mounted(address: &str, mounted: &[(String, PathBuf)]) -> bool {
    let Some(a) = Address::parse(address) else {
        return false;
    };
    // Every SFTP mount is of the server's root, whatever folder it shows.
    let ours = mount_name(&Address {
        path: "/".to_owned(),
        ..a.clone()
    });
    let user = a.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
    let port = a.port.map(|p| format!(":{p}")).unwrap_or_default();
    let share = match a.scheme {
        Scheme::Smb => a
            .path
            .trim_start_matches('/')
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| format!("/{s}"))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let gvfs = format!("{}://{user}{}{port}{share}", a.scheme.name(), a.host);
    let in_ours = |dir: &PathBuf| a.scheme == Scheme::Sftp && dir.file_name().is_some_and(|n| *n == *ours);
    mounted.iter().any(|(name, dir)| *name == gvfs || in_ours(dir))
}

/// gvfs shows its mounts as folders now.
fn gvfs_fuse_mounted() -> bool {
    let Some(dir) = gvfs_dir() else {
        return false;
    };
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    mountinfo.lines().any(|l| {
        let Some((left, right)) = l.split_once(" - ") else {
            return false;
        };
        right.starts_with("fuse.gvfsd-fuse ")
            && left
                .split(' ')
                .nth(4)
                .map(crate_unescape)
                .is_some_and(|p| Path::new(&p) == dir)
    })
}

/// `smb-share:server=nas,share=photos` → `smb://nas/photos`.
fn gvfs_label(name: &str) -> String {
    let Some((kind, rest)) = name.split_once(':') else {
        return name.to_owned();
    };
    let mut server = "";
    let mut share = "";
    let mut user = "";
    let mut port = "";
    for kv in rest.split(',') {
        match kv.split_once('=') {
            Some(("server" | "host", v)) => server = v,
            Some(("share", v)) => share = v,
            Some(("user", v)) => user = v,
            Some(("port", v)) => port = v,
            _ => {}
        }
    }
    let mut scheme = kind.split('-').next().unwrap_or(kind);
    if scheme == "dav" && rest.split(',').any(|kv| kv == "ssl=true") {
        scheme = "davs";
    }
    let user = if user.is_empty() {
        String::new()
    } else {
        format!("{user}@")
    };
    let port = if port.is_empty() {
        String::new()
    } else {
        format!(":{port}")
    };
    let share = if share.is_empty() {
        String::new()
    } else {
        format!("/{share}")
    };
    format!("{scheme}://{user}{server}{port}{share}")
}

/// Run `cmd` (C locale) with `input` written to it, stopping it when `stop` is set or
/// after [`TIMEOUT`]: (exit status success, standard output, standard error).
fn run(cmd: Command, input: Option<&str>, stop: &AtomicBool) -> std::io::Result<(bool, String, String)> {
    run_for(cmd, input, stop, Some(TIMEOUT))
}

/// [`run`] for as long as `limit`, or until done or stopped (`None`).
fn run_for(
    mut cmd: Command,
    input: Option<&str>,
    stop: &AtomicBool,
    limit: Option<Duration>,
) -> std::io::Result<(bool, String, String)> {
    cmd.env("LC_ALL", "C")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let status = wait(&mut child, stop, limit)?;
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    Ok((status, out, err))
}

fn drain(from: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut f) = from {
            let mut bytes = Vec::new();
            let _ = f.read_to_end(&mut bytes);
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        text
    })
}

/// Wait for `child`, killing it when stopped or too slow; whether it succeeded.
fn wait(child: &mut Child, stop: &AtomicBool, limit: Option<Duration>) -> std::io::Result<bool> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if stop.load(Ordering::Relaxed) || limit.is_some_and(|l| start.elapsed() > l) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What `ssh` said, read.
#[derive(Debug, PartialEq, Eq)]
enum SshSays {
    Fine,
    UnknownKey,
    ChangedKey,
    Denied,
    Other(String),
}

fn ssh_says(ok: bool, err: &str) -> SshSays {
    if ok {
        SshSays::Fine
    } else if err.contains("IDENTIFICATION HAS CHANGED") || err.contains("Host key for") {
        SshSays::ChangedKey
    } else if err.contains("Host key verification failed") || err.contains("No ED25519 host key is known") {
        SshSays::UnknownKey
    } else if err.contains("Permission denied") {
        SshSays::Denied
    } else {
        SshSays::Other(last_line(err))
    }
}

fn last_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("")
        .to_owned()
}

/// An `ssh` configuration for tests (`-F`), as `ssh` reads `~` from the user database,
/// not from `$HOME`.
fn ssh_config() -> Vec<String> {
    std::env::var("JANTAR_SSH_CONFIG")
        .ok()
        .filter(|c| !c.is_empty())
        .map(|c| vec!["-F".to_owned(), c])
        .unwrap_or_default()
}

fn ssh_probe(address: &Address, tools: &Tools, extra: &[&str], stop: &AtomicBool) -> SshSays {
    let Some(ssh) = &tools.ssh else {
        return SshSays::Other("ssh".into());
    };
    let (target, port) = address.ssh_target();
    let mut cmd = Command::new(ssh);
    cmd.args(ssh_config())
        .args(port)
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=15"]);
    for o in extra {
        cmd.args(["-o", o]);
    }
    cmd.args(["--", target.as_str(), "true"]);
    match run(cmd, None, stop) {
        Ok((ok, _, err)) => ssh_says(ok, &err),
        Err(e) => SshSays::Other(e.to_string()),
    }
}

/// The fingerprints of the server's keys (`ssh-keyscan | ssh-keygen -lf -`), at the
/// host name and port `ssh` takes for it (its configuration may name it otherwise).
fn fingerprints(address: &Address, tools: &Tools, stop: &AtomicBool) -> Vec<String> {
    let (mut host, mut port) = (address.host.clone(), address.port.unwrap_or(22));
    if let Some(ssh) = &tools.ssh {
        let (target, port_args) = address.ssh_target();
        let mut cmd = Command::new(ssh);
        cmd.args(ssh_config()).args(port_args).args(["-G", "--", &target]);
        if let Ok((true, out, _)) = run(cmd, None, stop) {
            for line in out.lines() {
                match line.split_once(' ') {
                    Some(("hostname", h)) => host = h.to_owned(),
                    Some(("port", p)) => port = p.parse().unwrap_or(port),
                    _ => {}
                }
            }
        }
    }
    let mut scan = Command::new("ssh-keyscan");
    scan.args(["-p", &port.to_string(), "-T", "10", "--", &host]);
    let Ok((_, keys, _)) = run(scan, None, stop) else {
        return Vec::new();
    };
    let mut keygen = Command::new("ssh-keygen");
    keygen.args(["-l", "-f", "-"]);
    let Ok((_, out, _)) = run(keygen, Some(&keys), stop) else {
        return Vec::new();
    };
    // "256 SHA256:abc… [host]:port (ED25519)" → "ED25519 SHA256:abc…"
    out.lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let hash = words.nth(1)?;
            let kind = l.rsplit_once('(')?.1.trim_end_matches(')');
            Some(format!("{kind} {hash}"))
        })
        .collect()
}

/// A folder name for the mount of `address`: its server and folder, so that two folders
/// of one server are two mounts.
fn mount_name(address: &Address) -> String {
    let path = match address.path.as_str() {
        "" => String::new(),
        p if p.starts_with('/') => p.to_owned(),
        p => format!("~/{p}"),
    };
    format!("{}{path}", address.label())
        .chars()
        .map(|c| if c == '/' { '_' } else { c })
        .collect()
}

/// An SFTP server is mounted from its root and shown in the folder of its address
/// there (the home folder without one), so ".." goes on up the server instead of out
/// of it; two folders of one server share the mount.
fn sshfs(address: &Address, tools: &Tools, talk: &Talk) -> Result<PathBuf, Option<String>> {
    let root = Address {
        path: "/".to_owned(),
        ..address.clone()
    };
    let point = sshfs_mount(&root, tools, talk)?;
    let dir = match address.path.as_str() {
        abs if abs.starts_with('/') => join_within(&point, &point, abs),
        rel => match home_on(&root, &point, &talk.stop) {
            Some(home) => join_within(&home, &point, rel),
            // Without the home folder a folder from it cannot be found: the root
            // would show another folder under its name.
            None if !rel.is_empty() => {
                return Err(Some(format!(
                    "{}: the home folder on the server is not known",
                    address.label()
                )));
            }
            None => point.clone(),
        },
    };
    // A folder that is not there: the nearest one above it that is.
    Ok(dir
        .ancestors()
        .take_while(|d| d.starts_with(&point))
        .find(|d| d.is_dir())
        .map_or(point.clone(), Path::to_path_buf))
}

/// `path` (its '/' parts) from `base`, ".." going up but never above `point`, the mount
/// of the server's root: an address cannot lead to a folder of this computer.
fn join_within(base: &Path, point: &Path, path: &str) -> PathBuf {
    let mut dir = base.to_path_buf();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if dir != point {
                    dir.pop();
                }
            }
            part => dir.push(part),
        }
    }
    dir
}

/// The home folder on the server mounted at `point` (from its root), asked of `sftp`
/// through the mount's shared connection (it works on accounts limited to SFTP too).
fn home_on(address: &Address, point: &Path, stop: &AtomicBool) -> Option<PathBuf> {
    let socket = control_path(point).filter(|s| s.exists())?;
    let user = address.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
    let mut cmd = Command::new("sftp");
    cmd.args(ssh_config())
        .args(["-q", "-b", "-", "-o", "ControlMaster=no", "-o", "BatchMode=yes"])
        .arg("-o")
        .arg(format!("ControlPath={}", socket.display()));
    if let Some(p) = address.port {
        cmd.args(["-P", &p.to_string()]);
    }
    let host = if address.host.contains(':') {
        format!("[{}]", address.host)
    } else {
        address.host.clone()
    };
    cmd.arg("--").arg(format!("{user}{host}"));
    let (ok, out, _) = run_for(cmd, Some("pwd\n"), stop, Some(Duration::from_secs(15))).ok()?;
    let home = home_in(&out).filter(|_| ok)?;
    let dir = point.join(home.trim_start_matches('/'));
    log::info!("server {}: home folder {home}", address.label());
    dir.is_dir().then_some(dir)
}

/// The folder in sftp's answer to `pwd` ("Remote working directory: /home/ola").
fn home_in(out: &str) -> Option<&str> {
    out.lines()
        .find_map(|l| l.trim().strip_prefix("Remote working directory: "))
        .map(str::trim)
        .filter(|h| h.starts_with('/'))
}

fn sshfs_mount(address: &Address, tools: &Tools, talk: &Talk) -> Result<PathBuf, Option<String>> {
    let base = mounts_dir().ok_or_else(|| Some("XDG_RUNTIME_DIR".to_owned()))?;
    let point = base.join(mount_name(address));
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    if sshfs_points(&mountinfo).contains(&point) {
        return Ok(point);
    }
    // ssh first: its words are clearer than sshfs' ("read: Connection reset by peer").
    let mut password = None;
    let mut accept_new = false;
    loop {
        if talk.stopped() {
            return Err(None);
        }
        let extra: &[&str] = if accept_new {
            &["StrictHostKeyChecking=accept-new"]
        } else {
            &[]
        };
        match ssh_probe(address, tools, extra, &talk.stop) {
            SshSays::Fine => break,
            SshSays::UnknownKey if !accept_new => {
                let fingerprints = fingerprints(address, tools, &talk.stop);
                log::info!(
                    "server {}: unknown host key {}",
                    address.label(),
                    fingerprints.join(", ")
                );
                match talk.ask(Prompt::HostKey { fingerprints }) {
                    Some(Reply::Choice(0)) => accept_new = true,
                    _ => return Err(None),
                }
            }
            SshSays::ChangedKey => return Err(Some("host key changed".to_owned())),
            SshSays::Denied => {
                match talk.ask(Prompt::Password) {
                    Some(Reply::Text(p)) => password = Some(p),
                    _ => return Err(None),
                }
                break;
            }
            SshSays::UnknownKey => return Err(Some("Host key verification failed".to_owned())),
            SshSays::Other(e) => return Err(Some(e)),
        }
    }
    std::fs::create_dir_all(&point).map_err(|e| Some(format!("{}: {e}", point.display())))?;
    let mut tries = 0;
    loop {
        tries += 1;
        // sshfs ends the host at the first ':' unless it is in brackets (IPv6).
        let user = address.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        let target = if address.host.contains(':') {
            format!("{user}[{}]", address.host)
        } else {
            format!("{user}{}", address.host)
        };
        let mut cmd = Command::new(tools.sshfs.as_ref().ok_or(None)?);
        cmd.args(ssh_config());
        if let Some(p) = address.port {
            cmd.args(["-p", &p.to_string()]);
        }
        cmd.arg(format!("{target}:{}", address.path))
            .arg(&point)
            .args(["-o", "reconnect,ServerAliveInterval=15,ServerAliveCountMax=3"])
            .args(["-o", "ConnectTimeout=15"]);
        // The connection is shared: amber runs commands on the server through it
        // (copies there, deleting), without logging in again.
        if let Some(socket) = control_path(&point) {
            if let Some(dir) = socket.parent() {
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
            }
            cmd.args(["-o", "ControlMaster=auto"])
                .arg("-o")
                .arg(format!("ControlPath={}", socket.display()));
        }
        if accept_new {
            cmd.args(["-o", "StrictHostKeyChecking=accept-new"]);
        }
        let input = password.as_ref().map(|p| format!("{p}\n"));
        if input.is_some() {
            cmd.args(["-o", "password_stdin,NumberOfPasswordPrompts=1"]);
        } else {
            cmd.args(["-o", "BatchMode=yes"]);
        }
        let (ok, _, err) = run(cmd, input.as_deref(), &talk.stop).map_err(|e| Some(e.to_string()))?;
        if ok {
            return Ok(point);
        }
        let _ = std::fs::remove_dir(&point);
        if talk.stopped() {
            return Err(None);
        }
        if password.is_some() && tries < 3 && (err.contains("Permission denied") || err.trim().is_empty()) {
            match talk.ask(Prompt::Password) {
                Some(Reply::Text(p)) => password = Some(p),
                _ => return Err(None),
            }
            std::fs::create_dir_all(&point).map_err(|e| Some(e.to_string()))?;
            continue;
        }
        let e = last_line(&err);
        return Err(Some(if e.is_empty() { "sshfs".to_owned() } else { e }));
    }
}

/// Unmount a server's folder (sshfs: `fusermount -u`; gvfs: `gio mount -u`).
pub fn disconnect(dir: &Path, tools: &Tools) -> Result<(), String> {
    let stop = AtomicBool::new(false);
    let in_gvfs = gvfs_dir().is_some_and(|g| dir.starts_with(g));
    let cmd = if in_gvfs {
        let mut c = Command::new(tools.gio.as_ref().ok_or("gio")?);
        c.args(["mount", "-u"]).arg(dir);
        c
    } else {
        let mut c = Command::new(tools.fusermount.as_ref().ok_or("fusermount")?);
        c.arg("-u").arg(dir);
        c
    };
    let (ok, _, err) = run(cmd, None, &stop).map_err(|e| e.to_string())?;
    if !ok {
        // A dead connection may not let go: detached all the same.
        let lazy = tools.fusermount.as_ref().map(|f| {
            let mut c = Command::new(f);
            c.args(["-u", "-z"]).arg(dir);
            run(c, None, &stop)
        });
        if !matches!(lazy, Some(Ok((true, _, _)))) {
            return Err(last_line(&err));
        }
    }
    if !in_gvfs {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

/// A prompt of `gio mount` read from what it wrote so far: `User [x]: `, `Domain: `,
/// `Password: ` or `Choice: ` (after the question and its `[n] answer` lines).
fn gio_prompt(text: &str) -> Option<Prompt> {
    let text = text.strip_suffix(' ').unwrap_or(text);
    let text = text.strip_suffix(':')?;
    let (before, last) = match text.rsplit_once('\n') {
        Some((b, l)) => (b, l),
        None => ("", text),
    };
    let (word, default) = match last.split_once(" [") {
        Some((w, d)) => (w, d.trim_end_matches(']').to_owned()),
        None => (last, String::new()),
    };
    Some(match word.trim() {
        "User" => Prompt::User { default },
        "Domain" => Prompt::Domain { default },
        "Password" => Prompt::Password,
        "Choice" => {
            let mut message = Vec::new();
            let mut choices = Vec::new();
            for line in before.lines().filter(|l| !l.trim().is_empty()) {
                match line.strip_prefix('[').and_then(|l| l.split_once("] ")) {
                    Some((n, answer)) if n.parse::<usize>().is_ok() => choices.push(answer.to_owned()),
                    _ => message.push(line.to_owned()),
                }
            }
            Prompt::Choice { message, choices }
        }
        _ => return None,
    })
}

/// The first number of gio's `[n]` answers (0 or 1, by gio's version).
fn gio_first_choice(text: &str) -> usize {
    text.lines()
        .find_map(|l| l.strip_prefix('[')?.split_once(']')?.0.parse().ok())
        .unwrap_or(0)
}

fn gio(address: &Address, tools: &Tools, talk: &Talk) -> Result<PathBuf, Option<String>> {
    let gio = tools.gio.as_ref().ok_or(None)?;
    let uri = address.uri();
    let mut child = Command::new(gio)
        .args(["mount", &uri])
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Some(e.to_string()))?;
    let mut stdin = child.stdin.take();
    let err = drain(child.stderr.take());
    // Its output in pieces, as it comes: the prompts end without a new line.
    let (tx, pieces) = mpsc::channel::<String>();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                    break;
                }
            }
        });
    }
    let start = Instant::now();
    let mut said = String::new();
    let status = loop {
        if let Ok(piece) = pieces.recv_timeout(Duration::from_millis(100)) {
            said.push_str(&piece);
            if let Some(prompt) = gio_prompt(&said) {
                let first = gio_first_choice(&said);
                said.clear();
                let answer = match talk.ask(prompt) {
                    Some(Reply::Text(t)) => t,
                    Some(Reply::Choice(i)) => (first + i).to_string(),
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(None);
                    }
                };
                if let Some(w) = stdin.as_mut() {
                    let _ = writeln!(w, "{answer}");
                    let _ = w.flush();
                }
            }
        }
        if let Some(status) = child.try_wait().map_err(|e| Some(e.to_string()))? {
            break status;
        }
        if talk.stopped() || start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(None);
        }
    };
    let err = err.join().unwrap_or_default();
    if !status.success() && !err.contains("already mounted") {
        let e = last_line(&err);
        // "gio: smb://nas/x/: Failed to mount …": the address is known.
        let e = e.rsplit_once(": ").map_or(e.as_str(), |(_, e)| e).to_owned();
        return Err(Some(if e.is_empty() { "gio mount".to_owned() } else { e }));
    }
    // gvfs starts gvfsd-fuse with itself: just activated, it may need a moment.
    let start = Instant::now();
    loop {
        let mut info = Command::new(gio);
        info.args(["info", &uri]);
        let (_, out, _) = run(info, None, &talk.stop).map_err(|e| Some(e.to_string()))?;
        let local = out
            .lines()
            .find_map(|l| l.trim().strip_prefix("local path:"))
            .map(|p| PathBuf::from(p.trim()))
            .filter(|p| p.is_dir());
        if let Some(dir) = local {
            return Ok(dir);
        }
        if talk.stopped() {
            return Err(None);
        }
        if start.elapsed() > Duration::from_secs(3) {
            // Installed while gvfs was running: it starts with the next login.
            return Err(Some(if tools.gvfs_fuse && !gvfs_fuse_mounted() {
                "gvfs-fuse-off".to_owned()
            } else {
                "gvfs-fuse".to_owned()
            }));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_quoted_for_the_server() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote("$(rm -rf ~)"), "'$(rm -rf ~)'");
    }

    #[test]
    fn server_paths_of_a_mount() {
        assert_eq!(split_source("ola@host:/srv"), ("ola@host", "/srv"));
        assert_eq!(split_source("[fe80::1]:docs"), ("[fe80::1]", "docs"));
        assert_eq!(split_source("host:"), ("host", ""));
        let r = |base: &str| Remote {
            point: PathBuf::from("/run/m"),
            base: base.into(),
            target: "host".into(),
            socket: PathBuf::from("/run/s"),
        };
        assert_eq!(
            r("/srv").path(Path::new("/run/m/a b/c")).as_deref(),
            Some("/srv/a b/c")
        );
        assert_eq!(r("/srv/").path(Path::new("/run/m")).as_deref(), Some("/srv"));
        assert_eq!(r("").path(Path::new("/run/m/docs")).as_deref(), Some("docs"));
        assert_eq!(r("").path(Path::new("/run/m")).as_deref(), Some("."));
        assert_eq!(r("/").path(Path::new("/run/m/etc")).as_deref(), Some("/etc"));
        assert_eq!(r("/srv").path(Path::new("/elsewhere")), None);
    }

    #[test]
    fn addresses() {
        let a = Address::parse("sftp://ola@nas.local:2222/srv/foto/").expect("sftp");
        assert_eq!(a.scheme, Scheme::Sftp);
        assert_eq!(a.user.as_deref(), Some("ola"));
        assert_eq!(
            (a.host.as_str(), a.port, a.path.as_str()),
            ("nas.local", Some(2222), "/srv/foto")
        );
        assert_eq!(a.uri(), "sftp://ola@nas.local:2222/srv/foto");
        assert_eq!(a.label(), "ola@nas.local:2222");
        let s = Address::parse("smb://nas/zdjęcia").expect("smb");
        assert_eq!((s.scheme, s.path.as_str()), (Scheme::Smb, "/zdjęcia"));
        let scp = Address::parse("piotr@192.168.1.5:dokumenty").expect("scp");
        assert_eq!((scp.scheme, scp.path.as_str()), (Scheme::Sftp, "dokumenty"));
        let abs = Address::parse("host:/var/www").expect("scp absolute");
        assert_eq!(abs.path, "/var/www");
        let v6 = Address::parse("sftp://[::1]:22/").expect("v6");
        assert_eq!((v6.host.as_str(), v6.port), ("::1", Some(22)));
        assert_eq!(v6.uri(), "sftp://[::1]:22/");
        // Over SFTP a bare "/" is the root, no slash the home folder; elsewhere both
        // are the server's start folder.
        assert_eq!(v6.path, "/");
        assert_eq!(Address::parse("sftp://nas").map(|a| a.path), Some(String::new()));
        assert_eq!(
            Address::parse("sftp://nas/~/").map(|a| a.path),
            Some(String::new())
        );
        assert_eq!(Address::parse("smb://nas/").map(|a| a.path), Some(String::new()));
        assert_eq!(Address::parse("ssh://h").map(|a| a.scheme), Some(Scheme::Sftp));
        assert_eq!(
            Address::parse("webdavs://h/x").map(|a| a.scheme),
            Some(Scheme::Davs)
        );
        assert_eq!(Address::parse("nas"), None);
        assert_eq!(Address::parse("http://nas"), None);
        assert_eq!(Address::parse("sftp://nas:99999"), None);
        assert_eq!(Address::parse("sftp:///x"), None);
        assert_eq!(Address::parse("sftp://a b"), None);
    }

    #[test]
    fn what_ssh_says() {
        assert_eq!(ssh_says(true, ""), SshSays::Fine);
        assert_eq!(
            ssh_says(false, "Host key verification failed.\n"),
            SshSays::UnknownKey
        );
        let changed = "@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n…\nHost key verification failed.\n";
        assert_eq!(ssh_says(false, changed), SshSays::ChangedKey);
        assert_eq!(
            ssh_says(false, "ola@nas: Permission denied (publickey,password).\n"),
            SshSays::Denied
        );
        assert_eq!(
            ssh_says(false, "ssh: connect to host nas port 22: Connection refused\n"),
            SshSays::Other("ssh: connect to host nas port 22: Connection refused".into())
        );
    }

    #[test]
    fn gio_prompts() {
        assert_eq!(
            gio_prompt("Password required for share x on nas\nUser [piotr]: "),
            Some(Prompt::User {
                default: "piotr".into()
            })
        );
        assert_eq!(
            gio_prompt("Domain [WORKGROUP]: "),
            Some(Prompt::Domain {
                default: "WORKGROUP".into()
            })
        );
        assert_eq!(gio_prompt("Password: "), Some(Prompt::Password));
        assert_eq!(gio_prompt("Password required for share x\n"), None);
        let q = "Can't verify the identity of \"nas\".\nIf you want to be absolutely sure…\n[1] Log In Anyway\n[2] Cancel\nChoice: ";
        assert_eq!(
            gio_prompt(q),
            Some(Prompt::Choice {
                message: vec![
                    "Can't verify the identity of \"nas\".".into(),
                    "If you want to be absolutely sure…".into()
                ],
                choices: vec!["Log In Anyway".into(), "Cancel".into()],
            })
        );
        assert_eq!(gio_first_choice(q), 1);
        assert_eq!(gio_prompt("Mounted: x"), None);
    }

    #[test]
    fn mounts() {
        let info = "465 401 0:69 / /run/user/1000/jantar/servers/ola@nas rw,nosuid shared:1 - fuse.sshfs ola@nas: rw\n\
                    466 401 0:70 / /media/usb rw - vfat /dev/sdb1 rw\n\
                    467 401 0:71 / /run/user/1000/jantar/servers/a\\040b rw - fuse.sshfs a: rw\n";
        assert_eq!(
            sshfs_points(info),
            [
                PathBuf::from("/run/user/1000/jantar/servers/ola@nas"),
                PathBuf::from("/run/user/1000/jantar/servers/a b")
            ]
        );
        assert_eq!(
            gvfs_label("smb-share:server=nas,share=foto,user=ola"),
            "smb://ola@nas/foto"
        );
        assert_eq!(gvfs_label("sftp:host=nas,port=2222"), "sftp://nas:2222");
        assert_eq!(gvfs_label("weird"), "weird");
        assert_eq!(sshfs_label("test-server:/tmp/srv/"), "sftp://test-server/tmp/srv");
        assert_eq!(sshfs_label("ola@nas:docs"), "sftp://ola@nas/~/docs");
        assert_eq!(sshfs_label("nas:"), "sftp://nas/~");
        assert_eq!(sshfs_label("ola@[fe80::1]:/srv"), "sftp://ola@[fe80::1]/srv");
        assert_eq!(
            sshfs_mounts(info)[0],
            (
                PathBuf::from("/run/user/1000/jantar/servers/ola@nas"),
                "ola@nas:".to_owned()
            )
        );
        assert_eq!(
            gvfs_label("dav:host=127.0.0.1,port=8399,ssl=false"),
            "dav://127.0.0.1:8399"
        );
        assert_eq!(gvfs_label("dav:host=x,ssl=true,user=ola"), "davs://ola@x");
        // SFTP servers are mounted from their root (sshfs_label of "host:/").
        let mounted = vec![
            ("smb://ola@nas/foto".to_owned(), PathBuf::from("/g/1")),
            (sshfs_label("test-server:/"), PathBuf::from("/s/test-server_")),
            (sshfs_label("ola@nas:/"), PathBuf::from("/s/ola@nas:2222_")),
        ];
        assert!(is_mounted("smb://ola@nas/foto/2024", &mounted));
        assert!(!is_mounted("smb://nas/foto", &mounted));
        assert!(is_mounted("sftp://test-server/srv", &mounted));
        assert!(is_mounted("test-server:docs", &mounted));
        // Every folder of a server shares its mount.
        assert!(is_mounted("sftp://test-server/home", &mounted));
        assert!(is_mounted("sftp://test-server", &mounted));
        // The port is not in sshfs' source, only in the mount's name.
        assert!(is_mounted("sftp://ola@nas:2222/srv", &mounted));
        assert!(!is_mounted("sftp://ola@nas:2223/srv", &mounted));
        assert!(!is_mounted("sftp://other/srv", &mounted));
    }

    #[test]
    fn join_within_stays_on_the_server() {
        let point = Path::new("/run/m/host_");
        let home = point.join("home/ola");
        assert_eq!(join_within(point, point, "/srv/www"), point.join("srv/www"));
        assert_eq!(join_within(point, point, "/"), point);
        assert_eq!(join_within(point, point, "/../../x"), point.join("x"));
        assert_eq!(join_within(&home, point, "docs/./a"), home.join("docs/a"));
        assert_eq!(join_within(&home, point, "../../../.."), point);
        assert_eq!(join_within(&home, point, "../b"), point.join("home/b"));
    }

    #[test]
    fn missing_programs() {
        let none = Tools::default();
        assert_eq!(none.how(Scheme::Sftp), None);
        assert_eq!(none.missing_for(Scheme::Sftp), ["openssh-client", "sshfs"]);
        assert_eq!(
            none.missing_for(Scheme::Smb),
            ["libglib2.0-bin", "gvfs-fuse", "gvfs-backends"]
        );
        let sshfs = Tools {
            sshfs: Some("/usr/bin/sshfs".into()),
            ssh: Some("/usr/bin/ssh".into()),
            fusermount: Some("/usr/bin/fusermount3".into()),
            gio: Some("/usr/bin/gio".into()),
            backends: vec!["smb".into(), "ftp".into(), "dav".into(), "sftp".into()],
            ..Tools::default()
        };
        assert_eq!(sshfs.how(Scheme::Sftp), Some(How::Sshfs));
        // Without gvfs-fuse gvfs gives no folder to browse.
        assert_eq!(sshfs.how(Scheme::Smb), None);
        assert_eq!(sshfs.missing_for(Scheme::Smb), ["gvfs-fuse"]);
        let gvfs = Tools {
            gvfs_fuse: true,
            sshfs: None,
            ..sshfs
        };
        assert_eq!(gvfs.how(Scheme::Smb), Some(How::Gio));
        assert_eq!(gvfs.how(Scheme::Sftp), Some(How::Gio));
    }

    #[test]
    fn addresses_that_are_refused_or_turned() {
        // Options of ssh in disguise, and passwords.
        assert_eq!(Address::parse("sftp://-oProxyCommand=x@h/"), None);
        assert_eq!(Address::parse("sftp://ola@-oProxyCommand=x/"), None);
        assert_eq!(Address::parse("-oProxyCommand=x@h:docs"), None);
        assert_eq!(Address::parse("ftp://ola:tajne@nas/"), None);
        assert!(Address::has_password("ftp://ola:tajne@nas/"));
        assert!(Address::has_password("ola:tajne@nas:docs"));
        assert!(!Address::has_password("ola@nas:docs"));
        assert!(!Address::has_password("sftp://nas:2222/srv"));
        // A home folder mount's name is read back as the home folder.
        let home = Address::parse("sftp://ola@nas/~/docs").expect("address");
        assert_eq!(home.path, "docs");
        assert_eq!(Address::parse("sftp://ola@nas/~").expect("address").path, "");
        assert_eq!(Address::parse("smb://nas/~x").expect("address").path, "/~x");
        // Two folders of one server are two mounts.
        assert_eq!(
            home_in("sftp> pwd\nRemote working directory: /home/ola\n"),
            Some("/home/ola")
        );
        assert_eq!(home_in("Connection closed"), None);
        let a = Address::parse("sftp://nas/srv/www").expect("address");
        let b = Address::parse("sftp://nas/home/ola").expect("address");
        assert_ne!(mount_name(&a), mount_name(&b));
        assert_eq!(mount_name(&home), "ola@nas~_docs");
        assert_eq!(mount_name(&Address::parse("nas:").expect("address")), "nas");
    }
}
