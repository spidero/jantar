//! Default applications (freedesktop "MIME applications associations"): which program opens
//! a file type or link scheme, read from the `mimeapps.list` files and set in the user's
//! own `$XDG_CONFIG_HOME/mimeapps.list`.

use std::path::{Path, PathBuf};

use crate::dirs;
use crate::ini::KeyFile;

const DEFAULTS: &str = "Default Applications";

/// The `mimeapps.list` files, most important first: the user's (desktop-specific, then
/// plain), the system's configuration, then the ones in the data directories (with the
/// older `defaults.list`).
fn lists() -> Vec<PathBuf> {
    let desktops = crate::apps::current_desktops();
    let mut config = Vec::new();
    config.extend(dirs::config_home());
    config.extend(config_dirs());
    let mut out = Vec::new();
    for dir in &config {
        for d in &desktops {
            out.push(dir.join(format!("{}-mimeapps.list", d.to_lowercase())));
        }
        out.push(dir.join("mimeapps.list"));
    }
    for dir in crate::apps::dirs() {
        for d in &desktops {
            out.push(dir.join(format!("{}-mimeapps.list", d.to_lowercase())));
        }
        out.push(dir.join("mimeapps.list"));
        out.push(dir.join("defaults.list"));
    }
    out
}

/// `$XDG_CONFIG_DIRS` (`/etc/xdg` when unset).
fn config_dirs() -> Vec<PathBuf> {
    let dirs = std::env::var("XDG_CONFIG_DIRS").unwrap_or_default();
    let dirs: Vec<PathBuf> = dirs
        .split(':')
        .filter(|d| d.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    if dirs.is_empty() {
        vec![PathBuf::from("/etc/xdg")]
    } else {
        dirs
    }
}

/// The user's own list, where changes go.
pub fn user_list() -> Option<PathBuf> {
    dirs::config_home().map(|d| d.join("mimeapps.list"))
}

/// The desktop file ID of the default application for `mime`, if one of the lists names
/// an installed one (`installed` tells which IDs are).
pub fn default_for(mime: &str, installed: impl Fn(&str) -> bool) -> Option<String> {
    let texts: Vec<String> = lists()
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect();
    default_in(&texts, mime, installed)
}

/// `default_for` over the lists' texts, most important first.
pub fn default_in(texts: &[String], mime: &str, installed: impl Fn(&str) -> bool) -> Option<String> {
    texts.iter().find_map(|text| {
        let file = KeyFile::parse(text);
        let ids = file.group(DEFAULTS)?.get(mime)?;
        ids.split(';')
            .map(str::trim)
            .find(|id| !id.is_empty() && installed(id))
            .map(str::to_string)
    })
}

/// The program that opens `mime` when nothing is chosen for it: the default of the
/// lists, else the first installed one `mimeinfo.cache` names for it (as `xdg-mime` and
/// GLib do).
pub fn opener_for(mime: &str, installed: impl Fn(&str) -> bool) -> Option<String> {
    default_for(mime, &installed).or_else(|| {
        crate::apps::dirs()
            .iter()
            .filter_map(|d| std::fs::read_to_string(d.join("mimeinfo.cache")).ok())
            .find_map(|text| cached(&text, mime, &installed))
    })
}

/// The first installed program a `mimeinfo.cache` text names for `mime`.
pub fn cached(text: &str, mime: &str, installed: impl Fn(&str) -> bool) -> Option<String> {
    let ids = KeyFile::parse(text).group("MIME Cache")?.get(mime)?.to_string();
    ids.split(';')
        .map(str::trim)
        .find(|id| !id.is_empty() && installed(id))
        .map(str::to_string)
}

/// Make `id` the default for every type in `mimes` in the user's list (other lines and
/// groups stay as they are).
pub fn set_default(mimes: &[&str], id: &str) -> std::io::Result<()> {
    let path = user_list().ok_or_else(|| std::io::Error::other("no home directory"))?;
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let new = with_default(&old, mimes, id);
    write_atomically(&path, &new)
}

fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("list.new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// `text` with `mime=id;` for each of `mimes` in `[Default Applications]`: an existing key
/// is replaced where it is, missing ones go at the end of the group (made when missing).
pub fn with_default(text: &str, mimes: &[&str], id: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let header = format!("[{DEFAULTS}]");
    let start = match lines.iter().position(|l| l.trim() == header) {
        Some(i) => i,
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(header);
            lines.len() - 1
        }
    };
    // The group ends before the next header (or at the end); blank lines at its end stay after it.
    let mut end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| start + 1 + i);
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    for mime in mimes {
        let line = format!("{mime}={id};");
        let found = lines[start + 1..end]
            .iter()
            .position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == *mime));
        match found {
            Some(i) => lines[start + 1 + i] = line,
            None => {
                lines.insert(end, line);
                end += 1;
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_installed_default_wins() {
        let user = "[Default Applications]\ntext/html=gone.desktop;firefox.desktop;\n".to_string();
        let system =
            "[Default Applications]\ntext/html=chromium.desktop\ntext/plain=gedit.desktop\n".to_string();
        let texts = [user, system];
        let installed = |id: &str| id != "gone.desktop";
        assert_eq!(
            default_in(&texts, "text/html", installed).as_deref(),
            Some("firefox.desktop")
        );
        assert_eq!(
            default_in(&texts, "text/plain", installed).as_deref(),
            Some("gedit.desktop")
        );
        assert_eq!(default_in(&texts, "image/png", installed), None);
    }

    #[test]
    fn setting_keeps_the_rest() {
        let old = "[Added Associations]\ntext/plain=kate.desktop;\n\n[Default Applications]\n\
                   text/html=chromium.desktop;\nimage/png=eog.desktop;\n\n[Removed Associations]\n";
        let new = with_default(old, &["text/html", "x-scheme-handler/http"], "firefox.desktop");
        assert_eq!(
            new,
            "[Added Associations]\ntext/plain=kate.desktop;\n\n[Default Applications]\n\
             text/html=firefox.desktop;\nimage/png=eog.desktop;\nx-scheme-handler/http=firefox.desktop;\n\n\
             [Removed Associations]\n"
        );
        assert_eq!(
            with_default("", &["inode/directory"], "amber.desktop"),
            "[Default Applications]\ninode/directory=amber.desktop;\n"
        );
        assert_eq!(
            with_default("[Added Associations]\na/b=c.desktop;\n", &["a/b"], "d.desktop"),
            "[Added Associations]\na/b=c.desktop;\n\n[Default Applications]\na/b=d.desktop;\n"
        );
    }

    #[test]
    fn from_the_cache() {
        let text = "[MIME Cache]\nimage/png=gone.desktop;eog.desktop;gimp.desktop;\n";
        let have = |id: &str| id != "gone.desktop";
        assert_eq!(cached(text, "image/png", have).as_deref(), Some("eog.desktop"));
        assert_eq!(cached(text, "image/gif", have), None);
    }
}
