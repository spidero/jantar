//! The computer's time server, on the "Date and time" page. timedated only turns the time
//! from the internet on and off; which server is asked is in the files of chrony or
//! systemd-timesyncd, so a script of the package (`dist/time/time-server`) reads them and,
//! through pkexec, changes them.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// How long the service gets to ask a new server before the page looks again.
const FIRST_ANSWERS: Duration = Duration::from_secs(10);
/// pkexec's exit status when the password window was closed.
const DISMISSED: i32 = 126;

/// What the script's `show` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Server {
    /// The one chosen here; empty: only the system's.
    pub own: String,
    pub system: Vec<String>,
    /// The one the clock follows now, when known.
    pub used: Option<String>,
    /// The chosen one has not answered (yet).
    pub silent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The password window was closed.
    Dismissed,
    NoPkexec,
    Other(String),
}

/// The script beside this program (`bin/` and `share/`), or the tests' one.
fn script() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("JANTAR_TIME_SERVER") {
        return Some(path.into());
    }
    let path = std::env::current_exe()
        .ok()?
        .parent()?
        .parent()?
        .join("share/jantar/time-server");
    path.is_file().then_some(path)
}

/// What is set; None: no script, or a time service it does not know.
pub fn read() -> Option<Server> {
    let out = Command::new(script()?)
        .arg("show")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// `read` once a changed service has had time to ask its servers.
pub fn read_later() -> Option<Server> {
    std::thread::sleep(FIRST_ANSWERS);
    read()
}

fn parse(text: &str) -> Option<Server> {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or("")
            .trim()
    };
    (!value("service").is_empty()).then(|| Server {
        own: value("server").to_owned(),
        system: value("system").split_whitespace().map(str::to_owned).collect(),
        used: Some(value("used")).filter(|u| !u.is_empty()).map(str::to_owned),
        silent: value("answers") == "no",
    })
}

/// A server's name or address as typed: the script insists on the same.
pub fn valid(name: &str) -> bool {
    name.len() <= 253
        && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".:-".contains(c))
}

/// Use `server`; empty: only the system's again. Waits for the administrator's password.
pub fn write(server: &str) -> Result<(), Failure> {
    let script = script().ok_or_else(|| Failure::Other("time-server: not installed".into()))?;
    let mut command = Command::new("pkexec");
    command.arg(script);
    if server.is_empty() {
        command.arg("reset");
    } else {
        command.args(["set", server]);
    }
    let out = command.stdin(Stdio::null()).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Failure::NoPkexec
        } else {
            Failure::Other(format!("pkexec: {e}"))
        }
    })?;
    if out.status.success() {
        return Ok(());
    }
    if out.status.code() == Some(DISMISSED) {
        return Err(Failure::Dismissed);
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let last = said.lines().rfind(|l| !l.trim().is_empty());
    Err(Failure::Other(
        last.map_or_else(|| format!("pkexec: {}", out.status), str::to_owned),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_script_says() {
        let s = parse("service=chrony\nserver=ntp.example.org\nsystem=a.org b.org\nused=a.org\nanswers=no\n");
        assert_eq!(
            s,
            Some(Server {
                own: "ntp.example.org".into(),
                system: vec!["a.org".into(), "b.org".into()],
                used: Some("a.org".into()),
                silent: true,
            })
        );
        assert_eq!(parse("service=\n"), None);
        assert_eq!(parse(""), None);
        let bare = parse("service=timesyncd\nserver=\n").expect("known");
        assert_eq!((bare.own.as_str(), bare.used, bare.silent), ("", None, false));
    }

    #[test]
    fn names_and_addresses() {
        for good in [
            "tempus1.gum.gov.pl",
            "192.168.1.1",
            "2001:db8::1",
            "::1",
            "router",
        ] {
            assert!(valid(good), "{good}");
        }
        for bad in [
            "",
            "-x",
            ".pl",
            "a b",
            "a;b",
            "a\nserver b",
            "http://x",
            "ż.pl",
            "$(x)",
        ] {
            assert!(!valid(bad), "{bad:?}");
        }
        assert!(!valid(&"a".repeat(254)));
    }
}
