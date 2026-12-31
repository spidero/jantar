//! Desktop entries (`.desktop` files): what to show and what to run.

use std::path::Path;

use crate::ini::{KeyFile, unescape};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Application,
    Link,
    Directory,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DesktopEntry {
    pub kind: Kind,
    pub name: String,
    pub icon: String,
    pub exec: String,
    pub url: String,
    pub terminal: bool,
    /// Hidden or NoDisplay: not shown in menus.
    pub hidden: bool,
    pub generic_name: String,
    pub comment: String,
    /// Search words (`Keywords`, localized).
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    /// Desktops (`XDG_CURRENT_DESKTOP` names) the entry is limited to / hidden in.
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    /// In a login session's entry: what the session puts in `XDG_CURRENT_DESKTOP`.
    pub desktop_names: Vec<String>,
    /// A program that must exist for the entry to be shown.
    pub try_exec: String,
    /// Working directory to start the program in.
    pub path: String,
    /// The window class (X11) or app id (Wayland) of its windows, when it differs from
    /// the desktop file name.
    pub startup_wm_class: String,
    /// File types and link schemes it opens (`MimeType`).
    pub mime_types: Vec<String>,
}

impl DesktopEntry {
    /// Read `path` with names in language `lang` (`pl_PL.UTF-8`); None when it is not a
    /// usable desktop entry.
    pub fn load(path: &Path, lang: &str) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(path).ok()?, lang)
    }

    pub fn parse(text: &str, lang: &str) -> Option<Self> {
        let file = KeyFile::parse(text);
        let g = file.group("Desktop Entry")?;
        let kind = match g.get("Type")? {
            "Application" => Kind::Application,
            "Link" => Kind::Link,
            "Directory" => Kind::Directory,
            _ => return None,
        };
        let s = |k: &str| g.get(k).map(unescape).unwrap_or_default();
        Some(Self {
            kind,
            name: unescape(g.localized("Name", lang)?),
            icon: g.localized("Icon", lang).map(unescape).unwrap_or_default(),
            exec: s("Exec"),
            url: s("URL"),
            terminal: g.bool("Terminal"),
            hidden: g.bool("Hidden") || g.bool("NoDisplay"),
            generic_name: g.localized("GenericName", lang).map(unescape).unwrap_or_default(),
            comment: g.localized("Comment", lang).map(unescape).unwrap_or_default(),
            keywords: list(g.localized("Keywords", lang)),
            categories: list(g.get("Categories")),
            only_show_in: list(g.get("OnlyShowIn")),
            not_show_in: list(g.get("NotShowIn")),
            desktop_names: list(g.get("DesktopNames")),
            try_exec: s("TryExec"),
            path: s("Path"),
            startup_wm_class: s("StartupWMClass"),
            mime_types: list(g.get("MimeType")),
        })
    }

    /// Whether the entry is meant for a session whose `XDG_CURRENT_DESKTOP` lists `desktops`.
    pub fn shown_in(&self, desktops: &[&str]) -> bool {
        let any = |list: &[String]| {
            list.iter()
                .any(|d| desktops.iter().any(|c| c.eq_ignore_ascii_case(d)))
        };
        (self.only_show_in.is_empty() || any(&self.only_show_in)) && !any(&self.not_show_in)
    }

    /// The program and its arguments from `Exec`, field codes expanded (`%f`/`%u` and
    /// friends dropped: nothing is opened with it; `%c` the name, `%k` the file).
    pub fn command(&self, file: &Path) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for arg in split_exec(&self.exec)? {
            match arg.as_str() {
                "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
                _ => self.expand(&arg, file, &mut out),
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// One argument of `Exec` other than a file code: `%i` the icon (two arguments or
    /// none), `%c` the name and `%k` the desktop file inside it, `%%` a percent sign.
    fn expand(&self, arg: &str, file: &Path, out: &mut Vec<String>) {
        if arg == "%i" {
            if !self.icon.is_empty() {
                out.push("--icon".into());
                out.push(self.icon.clone());
            }
            return;
        }
        let mut s = String::new();
        let mut chars = arg.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                s.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => s.push('%'),
                Some('c') => s.push_str(&self.name),
                Some('k') => s.push_str(&file.to_string_lossy()),
                _ => {}
            }
        }
        out.push(s);
    }

    /// The command that opens `files` with it: `%f` the first file, `%F` all of them,
    /// `%u`/`%U` the same as `file://` links; with none of these the files go at the end
    /// (as KDE does, so that `gimp` given by hand still gets its file).
    pub fn command_with(&self, desktop: &Path, files: &[&Path]) -> Option<Vec<String>> {
        let mut out = Vec::new();
        let mut placed = false;
        let uri = |f: &&Path| crate::files::to_uri(f);
        let path = |f: &&Path| f.to_string_lossy().into_owned();
        for arg in split_exec(&self.exec)? {
            match arg.as_str() {
                "%f" => {
                    out.extend(files.first().map(path));
                    placed = true;
                }
                "%F" => {
                    out.extend(files.iter().map(path));
                    placed = true;
                }
                "%u" => {
                    out.extend(files.first().map(uri));
                    placed = true;
                }
                "%U" => {
                    out.extend(files.iter().map(uri));
                    placed = true;
                }
                "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
                _ => self.expand(&arg, desktop, &mut out),
            }
        }
        if out.is_empty() {
            return None;
        }
        if !placed {
            out.extend(files.iter().map(path));
        }
        Some(out)
    }
}

/// A `;`-separated list (`\;` is a literal semicolon), empty items dropped.
fn list(value: Option<&str>) -> Vec<String> {
    let Some(value) = value else { return Vec::new() };
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(';') => cur.push(';'),
                Some(n) => {
                    cur.push('\\');
                    cur.push(n);
                }
                None => cur.push('\\'),
            },
            ';' => out.push(unescape(std::mem::take(&mut cur).trim())),
            _ => cur.push(c),
        }
    }
    out.push(unescape(cur.trim()));
    out.retain(|s| !s.is_empty());
    out
}

/// Split an `Exec` value into arguments: spaces separate, double quotes group, and inside
/// quotes `\"`, `` \` ``, `\$` and `\\` stand for the character.
/// Words of a command line: spaces split, double quotes group (a backslash inside them
/// keeps the next character). None when a quote is left open.
pub fn split_args(line: &str) -> Option<Vec<String>> {
    split_exec(line)
}

fn split_exec(exec: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            '\\' if quoted => cur.push(chars.next()?),
            ' ' | '\t' if !quoted => {
                if has || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            _ => cur.push(c),
        }
    }
    if quoted {
        return None;
    }
    if has || !cur.is_empty() {
        args.push(cur);
    }
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_shortcut() {
        let e = DesktopEntry::parse(
            "[Desktop Entry]\nName=Hacknet\nComment=Play this game on Steam\nExec=steam steam://rungameid/365450\nIcon=steam_icon_365450\nTerminal=false\nType=Application\nCategories=Game;\n",
            "pl_PL.UTF-8",
        )
        .expect("entry");
        assert_eq!(e.name, "Hacknet");
        assert_eq!(e.icon, "steam_icon_365450");
        assert_eq!(
            e.command(Path::new("/d/x.desktop")).expect("cmd"),
            vec!["steam", "steam://rungameid/365450"]
        );
    }

    #[test]
    fn exec_quoting_and_field_codes() {
        let e = DesktopEntry::parse(
            "[Desktop Entry]\nType=Application\nName=Ed\nName[pl]=Edytor\nIcon=ed\nExec=\"/opt/my app/ed\" --title=%c %i %U 100%%\n",
            "pl",
        )
        .expect("entry");
        assert_eq!(
            e.command(Path::new("/x.desktop")).expect("cmd"),
            vec!["/opt/my app/ed", "--title=Edytor", "--icon", "ed", "100%"]
        );
        assert_eq!(split_exec("a \"b"), None);
        assert_eq!(list(Some("Audio;Video;;a\\;b;")), vec!["Audio", "Video", "a;b"]);
        assert!(DesktopEntry::parse("[Desktop Entry]\nType=Service\nName=x\n", "").is_none());
    }

    #[test]
    fn opening_files() {
        let e = |exec: &str| {
            DesktopEntry::parse(
                &format!("[Desktop Entry]\nType=Application\nName=X\nExec={exec}\n"),
                "",
            )
            .expect("entry")
        };
        let d = Path::new("/a/x.desktop");
        let (one, two) = (Path::new("/t/a b.png"), Path::new("/t/c.png"));
        assert_eq!(
            e("viewer --new %F").command_with(d, &[one, two]),
            Some(vec![
                "viewer".into(),
                "--new".into(),
                "/t/a b.png".into(),
                "/t/c.png".into()
            ])
        );
        assert_eq!(
            e("web %u").command_with(d, &[one]),
            Some(vec!["web".into(), "file:///t/a%20b.png".into()])
        );
        assert_eq!(
            e("gimp").command_with(d, &[one]),
            Some(vec!["gimp".into(), "/t/a b.png".into()])
        );
        assert_eq!(
            e("\"my app\" %f %i").command_with(d, &[one]),
            Some(vec!["my app".into(), "/t/a b.png".into()])
        );
        assert_eq!(e("%f").command_with(d, &[]), None);
    }
}
