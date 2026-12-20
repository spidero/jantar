//! Installed applications: the desktop entries in `applications/` of the XDG data
//! directories, as menus show them (Desktop Menu and Desktop Entry specifications).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::dirs;
use crate::entry::{DesktopEntry, Kind};

/// Main categories of the Desktop Menu specification, merged where menus usually merge
/// them (audio and video: multimedia), in menu order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Office,
    Graphics,
    Internet,
    Multimedia,
    Development,
    Games,
    Education,
    Science,
    Utilities,
    System,
    Settings,
    Other,
}

impl Category {
    pub const ALL: [Category; 12] = [
        Category::Office,
        Category::Graphics,
        Category::Internet,
        Category::Multimedia,
        Category::Development,
        Category::Games,
        Category::Education,
        Category::Science,
        Category::Utilities,
        Category::System,
        Category::Settings,
        Category::Other,
    ];

    /// The category of an entry with `Categories=` values `cats`: the first main category
    /// listed (entries list theirs first; additional ones like `Qt` or `GTK` are skipped).
    pub fn of(cats: &[String]) -> Self {
        cats.iter()
            .find_map(|c| {
                Some(match c.as_str() {
                    "Office" => Category::Office,
                    "Graphics" => Category::Graphics,
                    "Network" => Category::Internet,
                    "AudioVideo" | "Audio" | "Video" => Category::Multimedia,
                    "Development" => Category::Development,
                    "Game" => Category::Games,
                    "Education" => Category::Education,
                    "Science" => Category::Science,
                    "Utility" => Category::Utilities,
                    "System" => Category::System,
                    "Settings" => Category::Settings,
                    _ => return None,
                })
            })
            .unwrap_or(Category::Other)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// Desktop file ID: the path below `applications/` with `/` turned into `-`
    /// (`org.gnome.Nautilus.desktop`, `kde-kate.desktop`).
    pub id: String,
    pub file: PathBuf,
    pub entry: DesktopEntry,
    pub category: Category,
    /// Name, generic name, keywords and the program, folded for searching.
    words: String,
    /// File name of the program it runs (`firefox`), for matching windows.
    program: String,
    name_folded: String,
}

impl App {
    /// The command to start it (field codes expanded, no files).
    pub fn command(&self) -> Option<Vec<String>> {
        self.entry.command(&self.file)
    }
}

/// `applications/` directories, most important first (where a desktop file ID is found
/// first, that file counts; a user's copy hides the system one).
pub fn dirs() -> Vec<PathBuf> {
    dirs::all_data_dirs()
        .into_iter()
        .map(|d| d.join("applications"))
        .collect()
}

/// The desktops of this session (`XDG_CURRENT_DESKTOP`, e.g. `jantar:wlroots`).
pub fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// All applications to show in a menu for language `lang` (`pl_PL.UTF-8`), sorted by name.
pub fn scan(lang: &str) -> Vec<App> {
    let desktops = current_desktops();
    let desktops: Vec<&str> = desktops.iter().map(String::as_str).collect();
    scan_dirs(&dirs(), lang, &desktops)
}

/// The application with desktop file ID `id`, also one kept out of menus (NoDisplay, like
/// the entries file managers write for a typed command), for showing it as a default.
pub fn by_id(id: &str, lang: &str) -> Option<App> {
    let file = dirs().into_iter().map(|d| d.join(id)).find(|p| p.is_file())?;
    let entry = DesktopEntry::load(&file, lang)?;
    (entry.kind == Kind::Application && !entry.exec.is_empty()).then(|| App::new(id.to_string(), file, entry))
}

pub fn scan_dirs(dirs: &[PathBuf], lang: &str, desktops: &[&str]) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        collect(dir, dir, &mut HashSet::new(), &mut files);
        // Sorted, so that which of two clashing IDs wins does not depend on the file system.
        files.sort();
        for (id, file) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            // A hidden entry still takes its ID (that is how users hide system entries).
            let Some(entry) = DesktopEntry::load(&file, lang) else {
                continue;
            };
            if entry.kind != Kind::Application || entry.hidden || !entry.shown_in(desktops) {
                continue;
            }
            if !entry.try_exec.is_empty() && !program_exists(&entry.try_exec) {
                continue;
            }
            apps.push(App::new(id, file, entry));
        }
    }
    apps.sort_by(|a, b| a.name_folded.cmp(&b.name_folded));
    apps
}

impl App {
    fn new(id: String, file: PathBuf, entry: DesktopEntry) -> Self {
        let program = entry
            .command(&file)
            .and_then(|c| c.into_iter().next())
            .map(|p| p.rsplit('/').next().unwrap_or_default().to_string())
            .unwrap_or_default();
        let words = fold(&format!(
            "{} {} {} {}",
            entry.name,
            entry.generic_name,
            entry.keywords.join(" "),
            program
        ));
        Self {
            id,
            file,
            category: Category::of(&entry.categories),
            name_folded: fold(&entry.name),
            entry,
            words,
            program,
        }
    }
}

/// `(ID, path)` of every `.desktop` file below `dir`. Symlinked directories are followed
/// once each (`seen`: their real paths), so a link to a parent does not loop.
fn collect(root: &Path, dir: &Path, seen: &mut HashSet<PathBuf>, out: &mut Vec<(String, PathBuf)>) {
    let Ok(real) = std::fs::canonicalize(dir) else {
        return;
    };
    if !seen.insert(real) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            collect(root, &path, seen, out);
        } else if path.extension().is_some_and(|x| x == "desktop")
            && let Ok(rel) = path.strip_prefix(root)
        {
            let id = rel.to_string_lossy().replace('/', "-");
            out.push((id, path));
        }
    }
}

/// `TryExec`: an absolute path that is executable, or a name found in `PATH`.
pub fn program_exists(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let executable =
        |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return executable(Path::new(program));
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| executable(&d.join(program))))
}

/// The application whose windows have app id `app_id` (Wayland app id or X11 class).
/// Tried in order: the desktop file name (`org.kde.dolphin` → `org.kde.dolphin.desktop`),
/// `StartupWMClass`, the last part of a reverse-DNS name on either side (`dolphin` and
/// `org.kde.dolphin`), the Snap form `<snap>_<app>`, the program's file name; case is
/// ignored. None for windows without an entry (games, AppImages).
pub fn find_by_app_id<'a>(apps: &'a [App], app_id: &str) -> Option<&'a App> {
    if app_id.is_empty() {
        return None;
    }
    let want = app_id.to_lowercase();
    let last = |s: &str| s.rsplit('.').next().unwrap_or(s).to_string();
    let stem = |a: &App| a.id.strip_suffix(".desktop").unwrap_or(&a.id).to_lowercase();
    let rules: [&dyn Fn(&App) -> bool; 5] = [
        &|a| stem(a) == want,
        &|a| a.entry.startup_wm_class.eq_ignore_ascii_case(app_id),
        // Only when one side is a short name: two reverse-DNS names must match whole
        // (org.gnome.Settings is not org.kde.settings).
        &|a| (!stem(a).contains('.') || !want.contains('.')) && last(&stem(a)) == last(&want),
        &|a| stem(a).rsplit('_').next() == Some(want.as_str()),
        &|a| !a.program.is_empty() && a.program.to_lowercase() == want,
    ];
    rules.iter().find_map(|rule| apps.iter().find(|a| rule(a)))
}

/// Applications matching `query`, best first: every word of the query must match; a
/// match at the start of the name counts most, then at the start of a word of the name,
/// anywhere in the name, at the start of another search word, anywhere. Case and
/// diacritics are ignored ("zdjecia" finds "Zdjęcia").
pub fn search<'a>(apps: &'a [App], query: &str) -> Vec<&'a App> {
    let terms: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    if terms.is_empty() {
        return apps.iter().collect();
    }
    let mut scored: Vec<(u32, &App)> = apps
        .iter()
        .filter_map(|app| {
            let mut total = 0;
            for t in &terms {
                total += score(app, t)?;
            }
            Some((total, app))
        })
        .collect();
    // Stable sort: equal scores stay in name order.
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().map(|(_, a)| a).collect()
}

fn score(app: &App, term: &str) -> Option<u32> {
    let word_start = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(term))
    };
    if app.name_folded.starts_with(term) {
        Some(100)
    } else if word_start(&app.name_folded) {
        Some(80)
    } else if app.name_folded.contains(term) {
        Some(60)
    } else if word_start(&app.words) {
        Some(40)
    } else if app.words.contains(term) {
        Some(20)
    } else {
        None
    }
}

/// Lowercase without diacritics (Latin letters: Polish and the common ones of Western
/// and Central Europe), for comparing.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ą' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ć' | 'ç' | 'č' => 'c',
            'ď' => 'd',
            'ę' | 'è' | 'é' | 'ê' | 'ë' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ł' => 'l',
            'ń' | 'ñ' | 'ň' => 'n',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ř' => 'r',
            'ś' | 'š' => 's',
            'ť' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ů' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn entry(name: &str, extra: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec={}\n{extra}",
            name.to_lowercase()
        )
    }

    #[test]
    fn ids_overrides_and_filters() {
        let tmp = std::env::temp_dir().join(format!("jantar-apps-{}", std::process::id()));
        let (user, system) = (tmp.join("user"), tmp.join("system"));
        write(
            &system,
            "firefox.desktop",
            &entry("Firefox", "Categories=Network;WebBrowser;\n"),
        );
        write(
            &system,
            "kde/kate.desktop",
            &entry("Kate", "Categories=Qt;KDE;Utility;TextEditor;\n"),
        );
        write(&system, "gimp.desktop", &entry("GIMP", "Categories=Graphics;\n"));
        // The user's copy hides the system GIMP.
        write(&user, "gimp.desktop", &entry("GIMP", "Hidden=true\n"));
        write(&system, "kdeonly.desktop", &entry("KdeOnly", "OnlyShowIn=KDE;\n"));
        write(
            &system,
            "notjantar.desktop",
            &entry("NotJantar", "NotShowIn=jantar;\n"),
        );
        write(
            &system,
            "missing.desktop",
            &entry("Missing", "TryExec=/nonexistent/prog\n"),
        );
        write(
            &system,
            "link.desktop",
            "[Desktop Entry]\nType=Link\nName=L\nURL=https://x\n",
        );
        let apps = scan_dirs(&[user, system], "", &["jantar", "wlroots"]);
        let ids: Vec<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["firefox.desktop", "kde-kate.desktop"]);
        assert_eq!(apps[0].category, Category::Internet);
        assert_eq!(apps[1].category, Category::Utilities);
        std::fs::remove_dir_all(tmp).ok();
    }

    #[test]
    fn windows_find_their_applications() {
        let mk = |id: &str, extra: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName={id}\n{extra}");
            App::new(
                id.into(),
                PathBuf::from("/x"),
                DesktopEntry::parse(&text, "").expect("entry"),
            )
        };
        let apps = vec![
            mk("org.kde.dolphin.desktop", "Exec=dolphin %u\n"),
            mk("firefox_firefox.desktop", "Exec=/snap/bin/firefox %u\n"),
            mk("code.desktop", "Exec=/usr/share/code/code\nStartupWMClass=Code\n"),
            mk("foot.desktop", "Exec=foot\n"),
            mk("org.gnome.Nautilus.desktop", "Exec=nautilus --new-window\n"),
        ];
        let find = |app_id: &str| find_by_app_id(&apps, app_id).map(|a| a.id.as_str());
        assert_eq!(find("org.kde.dolphin"), Some("org.kde.dolphin.desktop"));
        assert_eq!(find("dolphin"), Some("org.kde.dolphin.desktop"));
        assert_eq!(find("firefox"), Some("firefox_firefox.desktop"));
        assert_eq!(find("code"), Some("code.desktop"));
        assert_eq!(find("Code"), Some("code.desktop"));
        assert_eq!(find("foot"), Some("foot.desktop"));
        assert_eq!(find("org.gnome.Nautilus"), Some("org.gnome.Nautilus.desktop"));
        assert_eq!(find("steam_app_440"), None);
        assert_eq!(find("org.kde.nautilus"), None);
        assert_eq!(find(""), None);
    }

    #[test]
    fn symlink_loops_end() {
        let tmp = std::env::temp_dir().join(format!("jantar-apps-loop-{}", std::process::id()));
        write(&tmp, "sub/a.desktop", &entry("A", ""));
        std::os::unix::fs::symlink(&tmp, tmp.join("sub/up")).expect("symlink");
        let apps = scan_dirs(std::slice::from_ref(&tmp), "", &[]);
        assert_eq!(apps.len(), 1);
        std::fs::remove_dir_all(tmp).ok();
    }

    #[test]
    fn search_ranks_and_folds() {
        let mk = |name: &str, generic: &str, keywords: &str| {
            let text = format!(
                "[Desktop Entry]\nType=Application\nName={name}\nGenericName={generic}\nKeywords={keywords}\nExec=/usr/bin/{}\n",
                name.to_lowercase().replace(' ', "-")
            );
            App::new(
                format!("{name}.desktop"),
                PathBuf::from("/x"),
                DesktopEntry::parse(&text, "").expect("entry"),
            )
        };
        let apps = vec![
            mk("Files", "File Manager", "folder;explorer;"),
            mk("Firefox", "Web Browser", "internet;www;"),
            mk("Zdjęcia", "Image Viewer", "photo;"),
            mk("Text Editor", "Editor", "notepad;"),
        ];
        let names = |q: &str| {
            search(&apps, q)
                .iter()
                .map(|a| a.entry.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("fi"), vec!["Files", "Firefox"]);
        assert_eq!(names("zdjecia"), vec!["Zdjęcia"]);
        assert_eq!(names("edit"), vec!["Text Editor"]);
        assert_eq!(names("browser"), vec!["Firefox"]);
        assert_eq!(names("web brow"), vec!["Firefox"]);
        assert_eq!(names("www fold"), Vec::<String>::new());
        assert_eq!(names("").len(), 4);
    }
}
