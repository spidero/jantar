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
    /// Why it is not started, if it is not.
    pub skip: Option<Skip>,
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
    for dir in dirs {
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
            out.push(classify(id, file, &text, desktops, installed));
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
        skip: None,
    };
    let keys = KeyFile::parse(text);
    let Some(group) = keys.group("Desktop Entry") else {
        a.skip = Some(Skip::Unusable);
        return a;
    };
    // `Hidden` alone: `NoDisplay` hides from menus, not from autostart.
    let off = |k: &str| {
        group
            .get(k)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
    };
    if group.bool("Hidden") || off("X-GNOME-Autostart-enabled") {
        a.skip = Some(Skip::Disabled);
        return a;
    }
    // A name is required by DesktopEntry but not by the autostart spec.
    let entry = DesktopEntry::parse(text, "").or_else(|| {
        let named = text.replacen("[Desktop Entry]", "[Desktop Entry]\nName=autostart", 1);
        DesktopEntry::parse(&named, "")
    });
    let Some(entry) = entry.filter(|e| e.kind == Kind::Application) else {
        a.skip = Some(Skip::Unusable);
        return a;
    };
    if !entry.shown_in(desktops) {
        a.skip = Some(Skip::OtherDesktop);
        return a;
    }
    if !entry.try_exec.is_empty() && !installed(&entry.try_exec) {
        a.skip = Some(Skip::NotInstalled);
        return a;
    }
    let Some(command) = entry.command(&a.file) else {
        a.skip = Some(Skip::Unusable);
        return a;
    };
    let program = Path::new(&command[0])
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if REPLACED_BY_JANTAR.contains(&program.as_str()) {
        a.skip = Some(Skip::Replaced);
        return a;
    }
    if !installed(&command[0]) {
        a.skip = Some(Skip::NotInstalled);
        return a;
    }
    a.command = command;
    a.dir = (!entry.path.is_empty()).then(|| PathBuf::from(&entry.path));
    a.terminal = entry.terminal;
    a
}

/// Polkit authentication agents, most fitting first: the one that asks for the
/// administrator password when a program needs it. `{libexec}` stands for the
/// directories such agents are installed in.
pub const POLKIT_AGENTS: [&str; 6] = [
    "{libexec}/polkit-kde-authentication-agent-1",
    "{libexec}/polkit-gnome-authentication-agent-1",
    // Debian and Ubuntu (policykit-1-gnome).
    "/usr/lib/policykit-1-gnome/polkit-gnome-authentication-agent-1",
    "{libexec}/polkit-mate-authentication-agent-1",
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
