//! What is on the desktop: the system icons ("Computer", "Trash") and the entries of the
//! XDG desktop directory (folders first, then files, by name; hidden files left out).

use std::path::{Path, PathBuf};

use jantar_config::{Lang, SystemIcon};
use jantar_xdg::entry::{DesktopEntry, Kind};
use jantar_xdg::mime::MimeDb;

use crate::tr::{Msg, tr};

/// What double-clicking an item does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// The file manager at the top of the file system.
    Computer,
    /// The file manager in the trash.
    Trash,
    /// A file or folder, with the application for its type.
    Path(PathBuf),
    /// A desktop entry that may not run yet (see [`trusted`]): asks before it does.
    Untrusted(PathBuf),
    /// A desktop entry's program: arguments from its Exec, whether it runs in a terminal
    /// (`Terminal=true`), its working directory (`Path=`).
    Command {
        args: Vec<String>,
        terminal: bool,
        dir: Option<PathBuf>,
    },
    /// A desktop entry of type Link.
    Url(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Stable key for the saved position: the file name, or "/computer" and "/trash"
    /// (a file name cannot contain "/", so the two never clash with a file).
    pub id: String,
    pub label: String,
    /// Icon names to try, best first.
    pub icons: Vec<String>,
    pub open: Open,
}

impl Item {
    pub fn is_trash(&self) -> bool {
        self.open == Open::Trash
    }
}

/// The items to show, system icons first.
pub fn scan(dir: Option<&Path>, system: &[SystemIcon], lang: Lang, mime: &MimeDb) -> Vec<Item> {
    let mut items: Vec<Item> = system
        .iter()
        .map(|s| match s {
            SystemIcon::Computer => Item {
                id: "/computer".into(),
                label: tr(lang, Msg::Computer).into(),
                icons: vec!["computer".into(), "user-home".into()],
                open: Open::Computer,
            },
            SystemIcon::Trash => Item {
                id: "/trash".into(),
                label: tr(lang, Msg::Trash).into(),
                icons: vec![trash_icon().into()],
                open: Open::Trash,
            },
        })
        .collect();
    let Some(dir) = dir else {
        return items;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return items;
    };
    let locale = locale();
    let mut found: Vec<(bool, String, Item)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let is_dir = path.is_dir();
            let entry = !is_dir && name.ends_with(".desktop");
            let item = (entry && trusted(&path))
                .then(|| entry_item(&path, &name, &locale))
                .flatten()
                .unwrap_or_else(|| Item {
                    label: name.clone(),
                    icons: mime.icon_names(&path),
                    // Never handed to xdg-open: its handler is whatever the system has
                    // (Xfce's "add to panel", an IDE), not a way to start the program.
                    open: if entry {
                        Open::Untrusted(path.clone())
                    } else {
                        Open::Path(path.clone())
                    },
                    id: name.clone(),
                });
            Some((!is_dir, item.label.to_lowercase(), item))
        })
        .collect();
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    items.extend(found.into_iter().map(|(.., item)| item));
    items
}

pub fn entry_item(path: &Path, name: &str, locale: &str) -> Option<Item> {
    let e = DesktopEntry::load(path, locale)?;
    let open = match e.kind {
        Kind::Application => Open::Command {
            args: e.command(path)?,
            terminal: e.terminal,
            dir: (!e.path.is_empty()).then(|| PathBuf::from(&e.path)),
        },
        Kind::Link => Open::Url(e.url.clone()),
        Kind::Directory => return None,
    };
    let fallback = match e.kind {
        Kind::Link => "text-html",
        _ => "application-x-executable",
    };
    Some(Item {
        id: name.to_string(),
        label: e.name,
        icons: vec![e.icon, fallback.into()],
        open,
    })
}

/// Whether a desktop entry may run its command: executable and owned by the user (as in
/// KDE and Xfce). Anything else dropped on the desktop, like a downloaded `.desktop`
/// file, shows as a plain file under its file name, without its claimed name and icon.
pub fn trusted(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .is_ok_and(|m| m.uid() == rustix::process::getuid().as_raw() && m.mode() & 0o100 != 0)
}

/// `user-trash-full` or `user-trash`.
pub fn trash_icon() -> &'static str {
    if jantar_xdg::trash::is_empty() {
        "user-trash"
    } else {
        "user-trash-full"
    }
}

/// The locale for names in desktop entries (`pl_PL.UTF-8`).
pub fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default()
}
