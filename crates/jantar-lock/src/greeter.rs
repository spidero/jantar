//! What the login screen offers: the computer's users, the installed Wayland sessions and
//! what was chosen the last time.

use std::path::{Path, PathBuf};

use jantar_xdg::entry::DesktopEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// The full name, or the login name.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The desktop file's name without `.desktop`.
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    /// For `XDG_CURRENT_DESKTOP`.
    pub desktops: Vec<String>,
}

impl Session {
    /// What a login manager sets for a session, `KEY=value`.
    pub fn env(&self) -> Vec<String> {
        let mut env = vec![
            "XDG_SESSION_TYPE=wayland".to_owned(),
            format!("XDG_SESSION_DESKTOP={}", self.id),
            format!("DESKTOP_SESSION={}", self.id),
        ];
        if !self.desktops.is_empty() {
            env.push(format!("XDG_CURRENT_DESKTOP={}", self.desktops.join(":")));
        }
        env
    }
}

/// People's accounts in the text of /etc/passwd: ids in `range`, a shell that lets them in.
pub fn users(passwd: &str, range: std::ops::RangeInclusive<u32>) -> Vec<User> {
    let mut found: Vec<(u32, User)> = passwd
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            let [name, _, uid, _, gecos, _, shell] = f[..] else {
                return None;
            };
            let uid = uid.parse().ok().filter(|u| range.contains(u))?;
            if shell.ends_with("/nologin") || shell.ends_with("/false") {
                return None;
            }
            let full = gecos.split(',').next().unwrap_or_default().trim();
            Some((
                uid,
                User {
                    name: name.to_owned(),
                    label: if full.is_empty() { name } else { full }.to_owned(),
                },
            ))
        })
        .collect();
    found.sort_by_key(|(uid, _)| *uid);
    found.into_iter().map(|(_, u)| u).collect()
}

/// UID_MIN and UID_MAX of the text of /etc/login.defs.
pub fn uid_range(defs: &str) -> std::ops::RangeInclusive<u32> {
    let value = |key: &str, default: u32| {
        defs.lines()
            .filter_map(|l| {
                let mut words = l.split_whitespace();
                (words.next() == Some(key)).then(|| words.next()?.parse().ok())?
            })
            .next()
            .unwrap_or(default)
    };
    value("UID_MIN", 1000)..=value("UID_MAX", 60000)
}

/// The Wayland sessions in `dirs` (the first directory with a name wins), Jantar's first.
/// X11 sessions are not offered: greetd starts no X server.
pub fn sessions(dirs: &[PathBuf], lang: &str, installed: &dyn Fn(&str) -> bool) -> Vec<Session> {
    let mut found: Vec<Session> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(dir) else {
            continue;
        };
        for path in files.flatten().map(|f| f.path()) {
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let Some(id) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                continue;
            };
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(entry) = DesktopEntry::load(&path, lang) else {
                continue;
            };
            if entry.hidden || !entry.try_exec.is_empty() && !installed(&entry.try_exec) {
                continue;
            }
            let Some(command) = entry.command(&path) else {
                continue;
            };
            found.push(Session {
                id,
                name: entry.name,
                command,
                desktops: entry.desktop_names,
            });
        }
    }
    found.sort_by_key(|s| (s.id != "jantar", s.name.to_lowercase()));
    found
}

/// Where sessions are installed.
pub fn session_dirs() -> Vec<PathBuf> {
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in data.split(':').chain(["/usr/local/share", "/usr/share"]) {
        let dir = Path::new(d).join("wayland-sessions");
        if !d.is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Whether `program` (a name in PATH, or a path) can be run.
pub fn installed(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return runs(Path::new(program));
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| runs(&d.join(program))))
}

/// Who logged in last, and into which session each user did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Last {
    pub user: Option<String>,
    pub sessions: Vec<(String, String)>,
}

impl Last {
    /// `$XDG_STATE_HOME/jantar/greeter` of the account the login screen runs as.
    pub fn path() -> Option<PathBuf> {
        let var = |name| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let state = var("XDG_STATE_HOME").or_else(|| Some(var("HOME")?.join(".local/state")))?;
        Some(state.join("jantar/greeter"))
    }

    pub fn load(path: Option<&Path>) -> Self {
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    fn parse(text: &str) -> Self {
        let mut last = Self::default();
        for line in text.lines() {
            let words: Vec<&str> = line.split('\t').collect();
            match words[..] {
                ["user", name] => last.user = Some(name.to_owned()),
                ["session", name, id] => last.sessions.push((name.to_owned(), id.to_owned())),
                _ => {}
            }
        }
        last
    }

    pub fn session_of(&self, user: &str) -> Option<&str> {
        self.sessions
            .iter()
            .find(|(u, _)| u == user)
            .map(|(_, s)| s.as_str())
    }

    pub fn note(&mut self, user: &str, session: &str) {
        self.user = Some(user.to_owned());
        self.sessions.retain(|(u, _)| u != user);
        self.sessions.push((user.to_owned(), session.to_owned()));
    }

    fn text(&self) -> String {
        let mut out = String::new();
        if let Some(u) = &self.user {
            out.push_str(&format!("user\t{u}\n"));
        }
        for (u, s) in &self.sessions {
            out.push_str(&format!("session\t{u}\t{s}\n"));
        }
        out
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_not_services() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n\
            ola:x:1001:1001::/home/ola:/bin/zsh\n\
            ala:x:1000:1000:Ala Nowak,,,:/home/ala:/bin/bash\n\
            ftp:x:1002:1002::/srv:/usr/sbin/nologin\n\
            nobody:x:65534:65534:nobody:/:/bin/sh\nbroken\n";
        let found = users(
            passwd,
            uid_range("# UID_MIN 5\nUID_MIN\t\t 1000\nUID_MAX 60000\n"),
        );
        let labels: Vec<_> = found
            .iter()
            .map(|u| (u.name.as_str(), u.label.as_str()))
            .collect();
        assert_eq!(labels, [("ala", "Ala Nowak"), ("ola", "ola")]);
        assert_eq!(uid_range(""), 1000..=60000);
    }

    #[test]
    fn sessions_that_can_start_jantar_first() {
        let root = std::env::temp_dir().join(format!("jantar-greeter-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        for d in [&a, &b] {
            std::fs::create_dir_all(d).expect("dir");
        }
        let write = |dir: &Path, id: &str, rest: &str| {
            let text = format!("[Desktop Entry]\nType=Application\n{rest}\n");
            std::fs::write(dir.join(format!("{id}.desktop")), text).expect("file");
        };
        write(
            &a,
            "jantar",
            "Name=Jantar\nExec=jantar-session\nDesktopNames=jantar;wlroots",
        );
        write(&b, "jantar", "Name=Older\nExec=old");
        write(&a, "gnome", "Name=GNOME\nExec=gnome-session --wayland");
        write(&b, "gone", "Name=Gone\nExec=gone\nTryExec=gone");
        write(&b, "hidden", "Name=Hidden\nExec=x\nNoDisplay=true");
        let found = sessions(&[a, b], "en", &|p| p != "gone");
        std::fs::remove_dir_all(&root).expect("clean");
        let ids: Vec<_> = found.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["jantar", "gnome"]);
        assert_eq!(found[1].command, ["gnome-session", "--wayland"]);
        assert!(
            found[0]
                .env()
                .contains(&"XDG_CURRENT_DESKTOP=jantar:wlroots".to_owned())
        );
    }

    #[test]
    fn the_last_choice_is_kept_for_each_user() {
        let mut last = Last::parse("user\tala\nsession\tala\tgnome\njunk\n");
        assert_eq!(last.session_of("ala"), Some("gnome"));
        last.note("ola", "jantar");
        last.note("ala", "jantar");
        assert_eq!(Last::parse(&last.text()), last);
        assert_eq!(last.user.as_deref(), Some("ala"));
        assert_eq!(last.session_of("ala"), Some("jantar"));
    }
}
