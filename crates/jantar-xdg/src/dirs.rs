//! XDG base directories.

use std::path::{Path, PathBuf};

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// `$XDG_DATA_HOME`, else `~/.local/share`.
pub fn data_home() -> Option<PathBuf> {
    env_dir("XDG_DATA_HOME").or_else(|| Some(home()?.join(".local/share")))
}

/// `$XDG_DATA_DIRS`, else `/usr/local/share` and `/usr/share`.
pub fn data_dirs() -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_default()
        .split(':')
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect();
    if dirs.is_empty() {
        vec!["/usr/local/share".into(), "/usr/share".into()]
    } else {
        dirs
    }
}

/// `$XDG_DATA_HOME` first, then `$XDG_DATA_DIRS`.
pub fn all_data_dirs() -> Vec<PathBuf> {
    data_home().into_iter().chain(data_dirs()).collect()
}

/// `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config_home() -> Option<PathBuf> {
    env_dir("XDG_CONFIG_HOME").or_else(|| Some(home()?.join(".config")))
}

/// `$XDG_CACHE_HOME`, else `~/.cache`.
pub fn cache_home() -> Option<PathBuf> {
    env_dir("XDG_CACHE_HOME").or_else(|| Some(home()?.join(".cache")))
}

/// `$XDG_STATE_HOME`, else `~/.local/state`.
pub fn state_home() -> Option<PathBuf> {
    env_dir("XDG_STATE_HOME").or_else(|| Some(home()?.join(".local/state")))
}

/// `~/.icons` (old place, still searched by the icon theme spec).
pub fn home_icons() -> Option<PathBuf> {
    Some(home()?.join(".icons"))
}

/// Whether GTK 3 finds the theme `name` in a directory (its built-in ones are in none).
pub fn gtk3_theme_installed(name: &str) -> bool {
    let themes = all_data_dirs().into_iter().map(|d| d.join("themes"));
    home()
        .map(|h| h.join(".themes"))
        .into_iter()
        .chain(themes)
        .any(|d| d.join(name).join("gtk-3.0/gtk.css").is_file())
}

/// Directories with Jantar's Lua plugins (`<name>.lua` or `<name>/plugin.lua`), the user's first.
pub fn plugin_dirs() -> Vec<PathBuf> {
    all_data_dirs()
        .into_iter()
        .map(|d| d.join("jantar/plugins"))
        .collect()
}

/// The script of plugin `name` in `dir`: `<name>/plugin.lua` (with its `plugin.toml`),
/// else `<name>.lua`.
fn plugin_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let folder = dir.join(name).join("plugin.lua");
    if folder.is_file() {
        return Some(folder);
    }
    let file = dir.join(format!("{name}.lua"));
    file.is_file().then_some(file)
}

/// The script of plugin `name`: the first one in [`plugin_dirs`].
pub fn find_plugin(name: &str) -> Option<PathBuf> {
    if !is_plugin_name(name) {
        return None;
    }
    plugin_dirs().iter().find_map(|d| plugin_in(d, name))
}

/// The `plugin.toml` next to a script found by [`find_plugin`] (a folder plugin only).
pub fn plugin_manifest(script: &Path) -> Option<PathBuf> {
    if script.file_name()? != "plugin.lua" {
        return None;
    }
    let m = script.with_file_name("plugin.toml");
    m.is_file().then_some(m)
}

/// Names of the installed plugins, sorted, without duplicates.
pub fn list_plugins() -> Vec<String> {
    let mut names: Vec<String> = plugin_dirs()
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok().map(|r| (d.clone(), r)))
        .flat_map(|(d, r)| {
            r.flatten().filter_map(move |e| {
                let file = e.file_name();
                let file = file.to_str()?;
                let name = file.strip_suffix(".lua").unwrap_or(file);
                (is_plugin_name(name) && plugin_in(&d, name).is_some()).then(|| name.to_owned())
            })
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A plugin name: 1-64 ASCII letters, digits, `-` and `_` (the same rule as
/// `jantar_config::is_plugin_name`, which this crate does not depend on). Nothing outside
/// the plugin directories, and only names the shell loads are offered.
pub(crate) fn is_plugin_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Directories searched for cursor themes, as libXcursor does: `~/.local/share/icons`,
/// `~/.icons`, then `<data dir>/icons` and `/usr/share/pixmaps`.
fn cursor_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = data_home().into_iter().map(|d| d.join("icons")).collect();
    roots.extend(home_icons());
    roots.extend(data_dirs().into_iter().map(|d| d.join("icons")));
    roots.push("/usr/share/pixmaps".into());
    roots
}

/// Names of the installed cursor themes (icon themes with a `cursors` folder), sorted.
pub fn cursor_themes() -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for root in cursor_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path().join("cursors").is_dir()
                && let Some(name) = entry.file_name().to_str()
            {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

/// A cursor theme of this name is installed.
pub fn cursor_theme_installed(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && cursor_roots()
            .iter()
            .any(|r| r.join(name).join("cursors").is_dir())
}
