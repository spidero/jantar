//! XDG base directories.

use std::path::PathBuf;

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

/// `$XDG_STATE_HOME`, else `~/.local/state`.
pub fn state_home() -> Option<PathBuf> {
    env_dir("XDG_STATE_HOME").or_else(|| Some(home()?.join(".local/state")))
}

/// `~/.icons` (old place, still searched by the icon theme spec).
pub fn home_icons() -> Option<PathBuf> {
    Some(home()?.join(".icons"))
}

/// Directories with Jantar's Lua plugins (`<name>.lua`), the user's first.
pub fn plugin_dirs() -> Vec<PathBuf> {
    all_data_dirs()
        .into_iter()
        .map(|d| d.join("jantar/plugins"))
        .collect()
}

/// The file of plugin `name`: the first `<name>.lua` in [`plugin_dirs`].
pub fn find_plugin(name: &str) -> Option<PathBuf> {
    if !is_plugin_name(name) {
        return None;
    }
    plugin_dirs()
        .into_iter()
        .map(|d| d.join(format!("{name}.lua")))
        .find(|p| p.is_file())
}

/// Names of the installed plugins, sorted, without duplicates.
pub fn list_plugins() -> Vec<String> {
    let mut names: Vec<String> = plugin_dirs()
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.strip_suffix(".lua")?.to_owned();
            is_plugin_name(&name).then_some(name)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A plugin name: 1-64 ASCII letters, digits, `-` and `_` (the same rule as
/// `jantar_config::is_plugin_name`, which this crate does not depend on). Nothing outside
/// the plugin directories, and only names the shell loads are offered.
fn is_plugin_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
