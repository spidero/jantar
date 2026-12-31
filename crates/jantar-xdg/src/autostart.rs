//! XDG autostart (freedesktop "Desktop Application Autostart"): the desktop entries in
//! `$XDG_CONFIG_HOME/autostart` and `$XDG_CONFIG_DIRS/*/autostart` (`/etc/xdg/autostart`)
//! that a session starts at login. A file in the user's directory replaces the system one
//! with the same name; `Hidden=true` there turns it off.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::entry::{DesktopEntry, Kind};
use crate::ini::KeyFile;

/// Programs that do what Jantar itself does (tray watcher, notifications, screen lock,
/// panels): started next to Jantar they would take its D-Bus names or fight over the
/// screen, so their autostart entries are skipped.
pub const REPLACED_BY_JANTAR: [&str; 16] = [
    "xapp-sn-watcher",
    "snwatcher",
    "xembedsniproxy",
    "notify-osd",
    "xfce4-notifyd",
    "dunst",
    "mako",
    "swaync",
    "mate-notification-daemon",
    "lxqt-notificationd",
    "light-locker",
    "xscreensaver",
    "plasmashell",
    "xfce4-panel",
    "lxpanel",
    "waybar",
];

/// Programs that only work inside their own desktop but whose autostart entries do not say so
/// with `OnlyShowIn`: outside it they do nothing useful, and some leave an empty window behind
/// (KDE's xwaylandvideobridge shows one over the desktop icons). Skipped as another desktop's.
pub const OTHER_DESKTOP_ONLY: [&str; 1] = ["xwaylandvideobridge"];

/// System entries that stay off until the user turns them on (their own copy of the file
/// then runs): system-config-printer, which our packages recommend for adding printers,
/// also brings a tray program that takes 20 MB in every session and printing works without.
pub const OFF_BY_DEFAULT: [&str; 1] = ["print-applet.desktop"];

/// An autostart entry and what to do with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Autostart {
    /// The file name, e.g. `nm-applet.desktop`.
    pub id: String,
    pub file: PathBuf,
    /// The command to run (`Exec` with field codes expanded); empty when skipped.
    pub command: Vec<String>,
    /// `Path=`: the working directory, if any.
    pub dir: Option<PathBuf>,
    /// `Terminal=true`: run in a terminal.
    pub terminal: bool,
    /// `NoDisplay=true`: a service of the session, such as KDE Connect's, not a program with a
    /// window. A polkit agent is not one: it asks for the password in a window.
    pub background: bool,
    /// Why it is not started, if it is not.
    pub skip: Option<Skip>,
    /// Why it would not start even when turned on (any reason but `Disabled`).
    pub blocked: Option<Skip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// `Hidden=true`, or `X-GNOME-Autostart-enabled=false`.
    Disabled,
    /// `OnlyShowIn` / `NotShowIn` leave this desktop out.
    OtherDesktop,
    /// `TryExec` (or the program) is not installed.
    NotInstalled,
    /// Jantar does this itself (`REPLACED_BY_JANTAR`).
    Replaced,
    /// Not an application, or no usable `Exec`.
    Unusable,
}

impl Skip {
    pub fn as_str(self) -> &'static str {
        match self {
            Skip::Disabled => "disabled",
            Skip::OtherDesktop => "other desktop",
            Skip::NotInstalled => "not installed",
            Skip::Replaced => "Jantar does this itself",
            Skip::Unusable => "no program to run",
        }
    }
}

/// The autostart directories, most important first: the user's, then the system's.
pub fn dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = crate::dirs::config_home().into_iter().collect();
    let system = std::env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    out.extend(
        system
            .split(':')
            .filter(|d| d.starts_with('/'))
            .map(PathBuf::from),
    );
    out.into_iter().map(|d| d.join("autostart")).collect()
}

/// Every autostart entry of this session (`desktops` from `XDG_CURRENT_DESKTOP`), sorted
/// by file name, with the reason for each one that is not started. `installed` tells
/// whether a program can be run.
pub fn scan(dirs: &[PathBuf], desktops: &[&str], installed: &dyn Fn(&str) -> bool) -> Vec<Autostart> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (n, dir) in dirs.iter().enumerate() {
        let Ok(read) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
            .collect();
        files.sort();
        for file in files {
            let Some(id) = file.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            // The first directory with this name wins, even when its entry is unusable.
            if !seen.insert(id.clone()) {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let mut a = classify(id, file, &text, desktops, installed);
            // The first directory is the user's: a copy there is their choice.
            if n > 0 && a.skip.is_none() && OFF_BY_DEFAULT.contains(&a.id.as_str()) {
                a.command.clear();
                a.skip = Some(Skip::Disabled);
            }
            out.push(a);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// What to do with one autostart file.
pub fn classify(
    id: String,
    file: PathBuf,
    text: &str,
    desktops: &[&str],
    installed: &dyn Fn(&str) -> bool,
) -> Autostart {
    let mut a = Autostart {
        id,
        file,
        command: Vec::new(),
        dir: None,
        terminal: false,
        background: false,
        skip: None,
        blocked: None,
    };
    let keys = KeyFile::parse(text);
    // `Hidden` alone: `NoDisplay` hides from menus, not from autostart.
    let disabled = keys.group("Desktop Entry").is_some_and(|group| {
        let off = |k: &str| {
            group
                .get(k)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
        };
        group.bool("Hidden") || off("X-GNOME-Autostart-enabled")
    });
    match runnable(&a.file, text, desktops, installed) {
        Ok((command, dir, terminal)) if !disabled => {
            a.background = keys.group("Desktop Entry").is_some_and(|g| g.bool("NoDisplay"))
                && !is_polkit_agent(&command);
            a.command = command;
            a.dir = dir;
            a.terminal = terminal;
        }
        Ok(_) => a.skip = Some(Skip::Disabled),
        Err(why) => {
            a.blocked = Some(why);
            a.skip = Some(if disabled { Skip::Disabled } else { why });
        }
    }
    a
}

/// The command, working directory and terminal flag of an entry that would run here
/// (on or off aside), or why it would not.
fn runnable(
    file: &Path,
    text: &str,
    desktops: &[&str],
    installed: &dyn Fn(&str) -> bool,
) -> Result<(Vec<String>, Option<PathBuf>, bool), Skip> {
    if KeyFile::parse(text).group("Desktop Entry").is_none() {
        return Err(Skip::Unusable);
    }
    // A name is required by DesktopEntry but not by the autostart spec.
    let entry = DesktopEntry::parse(text, "").or_else(|| {
        let named = text.replacen("[Desktop Entry]", "[Desktop Entry]\nName=autostart", 1);
        DesktopEntry::parse(&named, "")
    });
    let entry = entry
        .filter(|e| e.kind == Kind::Application)
        .ok_or(Skip::Unusable)?;
    if !entry.shown_in(desktops) {
        return Err(Skip::OtherDesktop);
    }
    if !entry.try_exec.is_empty() && !installed(&entry.try_exec) {
        return Err(Skip::NotInstalled);
    }
    let command = entry.command(file).ok_or(Skip::Unusable)?;
    let program = Path::new(&command[0])
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if REPLACED_BY_JANTAR.contains(&program.as_str()) {
        return Err(Skip::Replaced);
    }
    if OTHER_DESKTOP_ONLY.contains(&program.as_str()) {
        return Err(Skip::OtherDesktop);
    }
    if !installed(&command[0]) {
        return Err(Skip::NotInstalled);
    }
    let dir = (!entry.path.is_empty()).then(|| PathBuf::from(&entry.path));
    Ok((command, dir, entry.terminal))
}

/// Turn the autostart entry `id` on or off for this user (the settings window does this).
/// Off: the user's copy in `user_dir` (the first of [`dirs`]) gets `Hidden=true`, made from
/// the system file `system` when there is no copy yet. On: the copy loses `Hidden` (and
/// a `X-GNOME-Autostart-enabled=false`); a copy that then says nothing more than the
/// system file, which runs by itself, is removed (not one of [`OFF_BY_DEFAULT`]: there the
/// copy is what makes it run).
pub fn set_enabled(user_dir: &Path, system: Option<&Path>, id: &str, on: bool) -> std::io::Result<()> {
    let own = user_dir.join(id);
    let system_text = system.map(std::fs::read_to_string).transpose()?;
    let own_text = std::fs::read_to_string(&own).ok();
    let Some(base) = own_text.or_else(|| system_text.clone()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{id}: no autostart file"),
        ));
    };
    if !on {
        return write_atomic(&own, &set_key(&base, "Hidden", Some("true")));
    }
    let neutral = |t: &str| set_key(&set_key(t, "Hidden", None), GNOME_SWITCH, None);
    if let Some(sys) = system_text
        .as_deref()
        .filter(|t| is_on(t) && !OFF_BY_DEFAULT.contains(&id))
    {
        // A copy that only said `Hidden=true` (as many tools write it), or a full copy of
        // the system file: the system file alone is what the user wants.
        if !has_exec(&base) || neutral(&base) == neutral(sys) {
            return match std::fs::remove_file(&own) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
    }
    // A bare `Hidden=true` copy over a file that is off by itself: start from that file.
    let base = match system_text {
        Some(sys) if !has_exec(&base) => sys,
        _ => base,
    };
    let mut text = set_key(&base, "Hidden", None);
    if desktop_key(&text, GNOME_SWITCH).is_some() {
        text = set_key(&text, GNOME_SWITCH, Some("true"));
    }
    write_atomic(&own, &text)
}

const GNOME_SWITCH: &str = "X-GNOME-Autostart-enabled";

/// The value of `key` in the `[Desktop Entry]` group of a key file.
fn desktop_key(text: &str, key: &str) -> Option<String> {
    KeyFile::parse(text)
        .group("Desktop Entry")?
        .get(key)
        .map(str::to_string)
}

fn has_exec(text: &str) -> bool {
    desktop_key(text, "Exec").is_some()
}

/// Whether an entry is on: no `Hidden=true`, no GNOME switch set to false.
fn is_on(text: &str) -> bool {
    KeyFile::parse(text).group("Desktop Entry").is_some_and(|g| {
        !g.bool("Hidden")
            && !g
                .get(GNOME_SWITCH)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
    })
}

/// Start an installed application at login: a copy of its desktop file `app_file` in
/// `user_dir` named `id` (an existing copy is turned on instead).
pub fn add(user_dir: &Path, app_file: &Path, id: &str) -> std::io::Result<()> {
    let own = user_dir.join(id);
    if own.exists() {
        return set_enabled(user_dir, None, id, true);
    }
    let text = std::fs::read_to_string(app_file)?;
    // Menu-only keys do not stop an autostart copy, but a hidden app would never start.
    write_atomic(&own, &set_key(&text, "Hidden", None))
}

/// Set (`Some`) or remove (`None`) `key` in the `[Desktop Entry]` group of a key file,
/// keeping every other line as it is.
pub fn set_key(text: &str, key: &str, value: Option<&str>) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_group = false;
    let mut header = None;
    let mut done = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_group = t == "[Desktop Entry]";
            if in_group {
                header = Some(out.len());
            }
        } else if in_group && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            if let (Some(v), false) = (value, done) {
                out.push(format!("{key}={v}"));
                done = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    if let (Some(v), false) = (value, done) {
        match header {
            Some(i) => out.insert(i + 1, format!("{key}={v}")),
            None => {
                out.insert(0, format!("{key}={v}"));
                out.insert(0, "[Desktop Entry]".into());
            }
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("desktop.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Polkit authentication agents, most fitting first: the one that asks for the
/// administrator password when a program needs it. `{libexec}` stands for the
/// directories such agents are installed in.
pub const POLKIT_AGENTS: [&str; 7] = [
    "{libexec}/polkit-kde-authentication-agent-1",
    "{libexec}/polkit-gnome-authentication-agent-1",
    // Debian and Ubuntu (policykit-1-gnome).
    "/usr/lib/policykit-1-gnome/polkit-gnome-authentication-agent-1",
    "{libexec}/polkit-mate-authentication-agent-1",
    // Arch Linux (mate-polkit).
    "/usr/lib/mate-polkit/polkit-mate-authentication-agent-1",
    "lxqt-policykit-agent",
    "{libexec}/polkit-gnome/polkit-gnome-authentication-agent-1",
];

/// Whether an autostart command starts a polkit agent.
pub fn is_polkit_agent(command: &[String]) -> bool {
    command.first().is_some_and(|p| {
        let name = Path::new(p)
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        name.contains("polkit") && name.contains("agent") || name == "lxqt-policykit-agent"
    })
}

/// The first installed polkit agent, as a program path or name.
pub fn find_polkit_agent(installed: &dyn Fn(&str) -> bool) -> Option<String> {
    let mut libexec = vec!["/usr/libexec".to_string(), "/usr/lib".to_string()];
    // Debian and Ubuntu: /usr/lib/<triplet>/libexec.
    if let Ok(read) = std::fs::read_dir("/usr/lib") {
        let mut multiarch: Vec<String> = read
            .flatten()
            .map(|e| e.path().join("libexec"))
            .filter(|p| p.is_dir())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        multiarch.sort();
        libexec.extend(multiarch);
    }
    POLKIT_AGENTS.iter().find_map(|agent| {
        if !agent.contains("{libexec}") {
            return installed(agent).then(|| (*agent).to_string());
        }
        libexec
            .iter()
            .map(|dir| agent.replace("{libexec}", dir))
            .find(|p| installed(p))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Autostart {
        let all = |_: &str| true;
        classify(
            "x.desktop".into(),
            PathBuf::from("/x.desktop"),
            text,
            &["jantar", "wlroots"],
            &all,
        )
    }

    #[test]
    fn a_service_without_a_window_is_in_the_background() {
        let of = |rest: &str| run(&format!("[Desktop Entry]\nType=Application\n{rest}\n")).background;
        assert!(of("Exec=/usr/bin/kdeconnectd\nNoDisplay=true"));
        assert!(!of("Exec=nextcloud"));
        // It asks for the password in a window.
        assert!(!of(
            "Exec=/usr/lib/polkit-kde-authentication-agent-1\nNoDisplay=true"
        ));
    }

    #[test]
    fn off_until_turned_on() {
        let base = std::env::temp_dir().join(format!("jantar-autostart-off-{}", std::process::id()));
        let (user, sys) = (base.join("user"), base.join("sys"));
        std::fs::create_dir_all(&user).expect("test files");
        std::fs::create_dir_all(&sys).expect("test files");
        let id = "print-applet.desktop";
        let file = sys.join(id);
        std::fs::write(&file, "[Desktop Entry]\nType=Application\nExec=applet\n").expect("test files");
        let state = || {
            let found = scan(&[user.clone(), sys.clone()], &["jantar"], &|_| true);
            assert_eq!(found.len(), 1);
            (found[0].skip, found[0].command.len())
        };
        assert_eq!(state(), (Some(Skip::Disabled), 0));
        // On, off and on again; the user's copy decides.
        for _ in 0..2 {
            set_enabled(&user, Some(&file), id, true).expect("test files");
            assert_eq!(state(), (None, 1));
            set_enabled(&user, Some(&file), id, false).expect("test files");
            assert_eq!(state(), (Some(Skip::Disabled), 0));
        }
        std::fs::remove_dir_all(&base).expect("test files");
    }

    #[test]
    fn rules() {
        let app = "[Desktop Entry]\nType=Application\nName=Applet\nExec=nm-applet --indicator %u\n";
        let a = run(app);
        assert_eq!(a.skip, None);
        assert_eq!(a.command, ["nm-applet", "--indicator"]);
        // NoDisplay does not matter, Hidden and the GNOME switch do.
        assert_eq!(run(&format!("{app}NoDisplay=true\n")).skip, None);
        assert_eq!(run(&format!("{app}Hidden=true\n")).skip, Some(Skip::Disabled));
        assert_eq!(
            run(&format!("{app}X-GNOME-Autostart-enabled=false\n")).skip,
            Some(Skip::Disabled)
        );
        assert_eq!(
            run(&format!("{app}OnlyShowIn=KDE;\n")).skip,
            Some(Skip::OtherDesktop)
        );
        assert_eq!(run(&format!("{app}OnlyShowIn=GNOME;jantar;\n")).skip, None);
        assert_eq!(
            run(&format!("{app}NotShowIn=wlroots;\n")).skip,
            Some(Skip::OtherDesktop)
        );
        // No name is fine for autostart.
        let a = run("[Desktop Entry]\nType=Application\nExec=/usr/bin/foo\nPath=/tmp\n");
        assert_eq!((a.skip, a.dir), (None, Some(PathBuf::from("/tmp"))));
        // Jantar's own jobs.
        let tray =
            "[Desktop Entry]\nType=Application\nExec=/usr/lib/x86_64-linux-gnu/xapps/xapp-sn-watcher\n";
        assert_eq!(run(tray).skip, Some(Skip::Replaced));
        // Another desktop's helper that does not say so itself.
        let bridge = "[Desktop Entry]\nType=Application\nExec=/usr/bin/xwaylandvideobridge\n";
        assert_eq!(run(bridge).skip, Some(Skip::OtherDesktop));
        assert_eq!(
            run("[Desktop Entry]\nType=Link\nURL=x\n").skip,
            Some(Skip::Unusable)
        );
        assert_eq!(run("garbage").skip, Some(Skip::Unusable));
        // Not installed.
        let none = |_: &str| false;
        let a = classify("x.desktop".into(), "/x".into(), app, &["jantar"], &none);
        assert_eq!(a.skip, Some(Skip::NotInstalled));
    }

    #[test]
    fn the_users_file_replaces_the_systems() {
        let root = std::env::temp_dir().join(format!("jantar-autostart-{}", std::process::id()));
        let (user, system) = (root.join("user"), root.join("system"));
        std::fs::create_dir_all(&user).expect("dir");
        std::fs::create_dir_all(&system).expect("dir");
        let app = |exec: &str| format!("[Desktop Entry]\nType=Application\nName=A\nExec={exec}\n");
        std::fs::write(system.join("a.desktop"), app("a")).expect("write");
        std::fs::write(system.join("b.desktop"), app("b")).expect("write");
        std::fs::write(user.join("a.desktop"), "[Desktop Entry]\nHidden=true\n").expect("write");
        std::fs::write(user.join("c.desktop"), app("c --own")).expect("write");
        std::fs::write(user.join("notes.txt"), "x").expect("write");
        let all = |_: &str| true;
        let found = scan(&[user, system], &["jantar"], &all);
        let summary: Vec<(&str, Option<Skip>)> = found.iter().map(|a| (a.id.as_str(), a.skip)).collect();
        assert_eq!(
            summary,
            [
                ("a.desktop", Some(Skip::Disabled)),
                ("b.desktop", None),
                ("c.desktop", None)
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_would_block_a_disabled_entry() {
        let app = "[Desktop Entry]\nType=Application\nName=A\nExec=a\nHidden=true\n";
        let a = run(app);
        assert_eq!((a.skip, a.blocked), (Some(Skip::Disabled), None));
        assert!(a.command.is_empty());
        let a = run(&format!("{app}OnlyShowIn=KDE;\n"));
        assert_eq!(
            (a.skip, a.blocked),
            (Some(Skip::Disabled), Some(Skip::OtherDesktop))
        );
        let a = run("[Desktop Entry]\nType=Application\nExec=a\nOnlyShowIn=KDE;\n");
        assert_eq!(
            (a.skip, a.blocked),
            (Some(Skip::OtherDesktop), Some(Skip::OtherDesktop))
        );
    }

    #[test]
    fn keys_are_set_in_place() {
        let text = "# c\n[Desktop Entry]\nName=A\nHidden = false\nExec=a\n[Other]\nHidden=x\n";
        assert_eq!(
            set_key(text, "Hidden", Some("true")),
            "# c\n[Desktop Entry]\nName=A\nHidden=true\nExec=a\n[Other]\nHidden=x\n"
        );
        assert_eq!(
            set_key(text, "Hidden", None),
            "# c\n[Desktop Entry]\nName=A\nExec=a\n[Other]\nHidden=x\n"
        );
        assert_eq!(
            set_key("[Desktop Entry]\nExec=a\n", "Hidden", Some("true")),
            "[Desktop Entry]\nHidden=true\nExec=a\n"
        );
    }

    #[test]
    fn turning_entries_on_and_off() {
        let root = std::env::temp_dir().join(format!("jantar-autostart-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (user, system) = (root.join("user"), root.join("system"));
        std::fs::create_dir_all(&system).expect("dir");
        let read = |p: PathBuf| std::fs::read_to_string(p).ok();
        let on = "[Desktop Entry]\nType=Application\nName=A\nExec=a\n";
        std::fs::write(system.join("a.desktop"), on).expect("write");
        let sys_a = system.join("a.desktop");

        // Off: a copy with Hidden=true; on again: the copy goes away.
        set_enabled(&user, Some(&sys_a), "a.desktop", false).expect("off");
        let copy = read(user.join("a.desktop")).expect("copy");
        assert!(copy.contains("Hidden=true") && copy.contains("Exec=a"));
        set_enabled(&user, Some(&sys_a), "a.desktop", true).expect("on");
        assert_eq!(read(user.join("a.desktop")), None);

        // A bare Hidden=true copy written by another tool.
        std::fs::write(user.join("a.desktop"), "[Desktop Entry]\nHidden=true\n").expect("write");
        set_enabled(&user, Some(&sys_a), "a.desktop", true).expect("on");
        assert_eq!(read(user.join("a.desktop")), None);

        // Off in the system file (GNOME switch): turning on needs a copy.
        let off = format!("{on}X-GNOME-Autostart-enabled=false\n");
        std::fs::write(system.join("b.desktop"), &off).expect("write");
        set_enabled(&user, Some(&system.join("b.desktop")), "b.desktop", true).expect("on");
        let copy = read(user.join("b.desktop")).expect("copy");
        assert!(copy.contains("X-GNOME-Autostart-enabled=true"), "{copy}");
        let all = |_: &str| true;
        let found = scan(&[user.clone(), system.clone()], &["jantar"], &all);
        assert!(found.iter().all(|a| a.skip.is_none()), "{found:?}");

        // The user's own entry keeps its file and its changes.
        let apps = root.join("apps");
        std::fs::create_dir_all(&apps).expect("dir");
        std::fs::write(apps.join("c.desktop"), format!("{on}Hidden=true\n")).expect("write");
        add(&user, &apps.join("c.desktop"), "c.desktop").expect("add");
        let found = scan(&[user.clone(), system.clone()], &["jantar"], &all);
        assert!(found.iter().any(|a| a.id == "c.desktop" && a.skip.is_none()));
        set_enabled(&user, None, "c.desktop", false).expect("off");
        set_enabled(&user, None, "c.desktop", true).expect("on");
        let copy = read(user.join("c.desktop")).expect("copy");
        assert!(!copy.contains("Hidden") && copy.contains("Exec=a"), "{copy}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn polkit_agents() {
        assert!(is_polkit_agent(&[
            "/usr/libexec/polkit-mate-authentication-agent-1".into()
        ]));
        assert!(is_polkit_agent(&["lxqt-policykit-agent".into()]));
        assert!(!is_polkit_agent(&["nm-applet".into()]));
        let only_lxqt = |p: &str| p == "lxqt-policykit-agent";
        assert_eq!(
            find_polkit_agent(&only_lxqt).as_deref(),
            Some("lxqt-policykit-agent")
        );
        let mate = |p: &str| p == "/usr/libexec/polkit-mate-authentication-agent-1";
        assert_eq!(
            find_polkit_agent(&mate).as_deref(),
            Some("/usr/libexec/polkit-mate-authentication-agent-1")
        );
        assert_eq!(find_polkit_agent(&|_: &str| false), None);
    }
}
