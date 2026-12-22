//! The plugin catalog: plugins from the reviewed `spidero/jantar-plugins` repository,
//! published next to the package repositories (`<site>/plugins/`).
//!
//! - `index.json` lists the plugins with their files and SHA-256 sums; `index.json.sig` is
//!   its detached signature, made with the packages' key and checked by `gpgv` against
//!   `/usr/share/jantar/jantar.gpg` (installed with Jantar).
//! - A plugin's files are at `<name>/<version>/<file>`. Each is checked against the signed
//!   index before anything is written to the plugin directory.
//! - Plugins go to `~/.local/share/jantar/plugins/<name>/`, with a `.catalog` file that
//!   records the version: a user's own plugin of the same name is never replaced.
//!
//! Downloads run `curl` (https only); `file://` catalogs are for tests. The environment
//! may name another catalog (`JANTAR_PLUGIN_CATALOG`) and key (`JANTAR_PLUGIN_KEYRING`):
//! whoever sets the environment can run programs anyway. Blocking: call it from a thread.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::dirs;
use crate::json::{self, Json};
use crate::sha256;

/// The published catalog.
pub const URL: &str = "https://spidero.github.io/jantar/plugins/";
/// The key that signs it (the package repositories' key), from a package or from
/// `tools/install.sh`.
pub const KEYRINGS: [&str; 2] = [
    "/usr/share/jantar/jantar.gpg",
    "/usr/local/share/jantar/jantar.gpg",
];
/// The index format this code reads.
const FORMAT: f64 = 1.0;
const MAX_INDEX: u64 = 1 << 20;
const MAX_SIG: u64 = 16 << 10;
/// One plugin file (scripts, manifest, a screenshot).
const MAX_FILE: u64 = 1 << 20;
const MAX_FILES: usize = 16;
/// Marks a plugin installed from the catalog, with its version.
const MARK: &str = ".catalog";

/// A text in several languages: (language code, text).
pub type Texts = Vec<(String, String)>;

/// The text for language `code`, else English, else the first.
pub fn text<'a>(texts: &'a Texts, code: &str) -> &'a str {
    texts
        .iter()
        .find(|(l, _)| l == code)
        .or_else(|| texts.iter().find(|(l, _)| l == "en"))
        .or_else(|| texts.first())
        .map_or("", |(_, t)| t)
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// A plugin of the catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub version: String,
    pub title: Texts,
    pub description: Texts,
    pub author: String,
    pub license: String,
    pub icon: Option<String>,
    /// "panel", "desktop", "amber".
    pub places: Vec<String>,
    /// The group lists show it under ("system", "information", …); empty: none.
    pub category: String,
    /// Programs it runs.
    pub requires: Vec<String>,
    pub files: Vec<File>,
}

impl Entry {
    /// Required programs not found in PATH.
    pub fn missing(&self) -> Vec<&str> {
        self.requires
            .iter()
            .map(String::as_str)
            .filter(|p| !in_path(p))
            .collect()
    }

    pub fn has_screenshot(&self) -> bool {
        self.files.iter().any(|f| f.path == "screenshot.png")
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    pub plugins: Vec<Entry>,
}

impl Index {
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.plugins.iter().find(|e| e.name == name)
    }
}

pub struct Catalog {
    /// Ends with '/'.
    base: String,
    keyring: PathBuf,
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new()
    }
}

impl Catalog {
    pub fn new() -> Self {
        let mut base = std::env::var("JANTAR_PLUGIN_CATALOG")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| URL.to_owned());
        if !base.ends_with('/') {
            base.push('/');
        }
        let keyring = std::env::var_os("JANTAR_PLUGIN_KEYRING")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                let found = KEYRINGS.iter().find(|k| Path::new(k).is_file());
                PathBuf::from(found.unwrap_or(&KEYRINGS[0]))
            });
        Self { base, keyring }
    }

    /// The URL of a plugin's file (e.g. its screenshot).
    pub fn file_url(&self, entry: &Entry, file: &str) -> String {
        format!("{}{}/{}/{}", self.base, entry.name, entry.version, file)
    }

    /// Download the index and check its signature.
    pub fn index(&self) -> Result<Index, String> {
        let data = self.get("index.json", MAX_INDEX)?;
        let sig = self.get("index.json.sig", MAX_SIG)?;
        verify(&self.keyring, &data, &sig)?;
        let text = String::from_utf8(data).map_err(|_| "the index is not UTF-8".to_owned())?;
        parse_index(&text)
    }

    /// Download one file of `entry` and check it against the index.
    pub fn file(&self, entry: &Entry, file: &File) -> Result<Vec<u8>, String> {
        let rel = format!("{}/{}/{}", entry.name, entry.version, file.path);
        let data = self.get(&rel, file.size)?;
        if data.len() as u64 != file.size || sha256::hex(&data) != file.sha256 {
            return Err(format!("{rel}: the file does not match the signed index"));
        }
        Ok(data)
    }

    /// Install `entry` (or update it) into the user's plugin directory. Every file is
    /// downloaded and checked first; the plugin's folder is then replaced as a whole.
    pub fn install(&self, entry: &Entry) -> Result<PathBuf, String> {
        let root = user_dir().ok_or("no home directory")?;
        std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
        let target = root.join(&entry.name);
        // Never over (or in front of) the user's own plugin: a folder of theirs, or a
        // `<name>.lua`, which a catalog folder of the same name would hide.
        let own = match origin(&root, &entry.name) {
            Some(Origin::Catalog(_)) => false,
            Some(Origin::Own) => true,
            Some(Origin::System) | None => target.exists(),
        };
        if own {
            return Err(format!(
                "{}: your own plugin of this name is there; remove or rename it first",
                root.join(&entry.name).display()
            ));
        }
        let pid = std::process::id();
        let tmp = root.join(format!(".install-{}-{pid}", entry.name));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let fill = || -> Result<(), String> {
            for f in entry.files.iter().filter(|f| f.path != "screenshot.png") {
                let data = self.file(entry, f)?;
                std::fs::write(tmp.join(&f.path), data).map_err(|e| format!("{}: {e}", f.path))?;
            }
            std::fs::write(tmp.join(MARK), format!("version = \"{}\"\n", entry.version))
                .map_err(|e| e.to_string())
        };
        if let Err(e) = fill() {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let old = root.join(format!(".old-{}-{pid}", entry.name));
        let had_old = target.exists();
        if had_old && let Err(e) = std::fs::rename(&target, &old) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("{}: {e}", target.display()));
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            if had_old {
                let _ = std::fs::rename(&old, &target);
            }
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("{}: {e}", target.display()));
        }
        if had_old {
            let _ = std::fs::remove_dir_all(&old);
        }
        Ok(target)
    }

    fn get(&self, rel: &str, max: u64) -> Result<Vec<u8>, String> {
        let url = format!("{}{rel}", self.base);
        if let Some(path) = url.strip_prefix("file://") {
            let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            return if data.len() as u64 > max {
                Err(format!("{rel}: too large"))
            } else {
                Ok(data)
            };
        }
        if !url.starts_with("https://") {
            return Err(format!("{url}: only https:// catalogs are allowed"));
        }
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "3",
                "--max-time",
                "30",
                "--max-filesize",
                &max.to_string(),
                "--",
                &url,
            ])
            .output()
            .map_err(|e| format!("curl: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("{url}: {}", err.trim()));
        }
        if out.stdout.len() as u64 > max {
            return Err(format!("{rel}: too large"));
        }
        Ok(out.stdout)
    }
}

/// Check `data` against the detached signature `sig` with `gpgv`.
fn verify(keyring: &Path, data: &[u8], sig: &[u8]) -> Result<(), String> {
    if !keyring.is_file() {
        return Err(format!("{}: the catalog's key is missing", keyring.display()));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = std::env::temp_dir().join(format!("jantar-catalog-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let result = (|| {
        let (d, s) = (dir.join("index.json"), dir.join("index.json.sig"));
        std::fs::write(&d, data).map_err(|e| e.to_string())?;
        std::fs::write(&s, sig).map_err(|e| e.to_string())?;
        let out = Command::new("gpgv")
            .arg("--homedir")
            .arg(&dir)
            .arg("--keyring")
            .arg(keyring)
            .arg(&s)
            .arg(&d)
            .output()
            .map_err(|e| format!("gpgv: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(format!("the catalog's signature is not valid: {}", err.trim()))
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn texts(v: Option<&Json>) -> Texts {
    match v {
        Some(Json::String(s)) => vec![("en".to_owned(), s.clone())],
        Some(o) => o
            .as_object()
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect(),
        None => Vec::new(),
    }
}

fn strings(v: Option<&Json>) -> Vec<String> {
    v.map_or(&[][..], Json::as_array)
        .iter()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

/// A file name in a plugin: no directories, no hidden files.
fn file_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn version_ok(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && !v.starts_with('.')
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

fn entry(v: &Json) -> Result<Entry, String> {
    let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
    let name = s("name");
    if !dirs::is_plugin_name(&name) {
        return Err(format!("a plugin with a wrong name {name:?}"));
    }
    let version = s("version");
    if !version_ok(&version) {
        return Err(format!("{name}: a wrong version {version:?}"));
    }
    let mut files = Vec::new();
    for f in v.get("files").map_or(&[][..], Json::as_array) {
        let path = f.get("path").and_then(Json::as_str).unwrap_or("");
        let sha = f.get("sha256").and_then(Json::as_str).unwrap_or("");
        let size = f.get("size").and_then(Json::as_f64).unwrap_or(-1.0);
        if !file_name_ok(path)
            || sha.len() != 64
            || !sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !(0.0..=MAX_FILE as f64).contains(&size)
            || files.iter().any(|x: &File| x.path == path)
        {
            return Err(format!("{name}: a wrong file entry {path:?}"));
        }
        files.push(File {
            path: path.to_owned(),
            sha256: sha.to_owned(),
            size: size as u64,
        });
    }
    if files.len() > MAX_FILES
        || !["plugin.lua", "plugin.toml"]
            .iter()
            .all(|n| files.iter().any(|f| f.path == *n))
    {
        return Err(format!(
            "{name}: needs plugin.lua and plugin.toml (and at most {MAX_FILES} files)"
        ));
    }
    Ok(Entry {
        name,
        version,
        title: texts(v.get("title")),
        description: texts(v.get("description")),
        author: s("author"),
        license: s("license"),
        icon: v.get("icon").and_then(Json::as_str).map(str::to_owned),
        places: strings(v.get("places")),
        category: s("category"),
        requires: strings(v.get("requires")),
        files,
    })
}

/// Read an index. Wrong entries are left out (and logged); a newer format is an error.
pub fn parse_index(text: &str) -> Result<Index, String> {
    let root = json::parse(text).map_err(|e| format!("index.json: {e}"))?;
    match root.get("format").and_then(Json::as_f64) {
        Some(f) if f == FORMAT => {}
        Some(f) if f > FORMAT => return Err("the catalog needs a newer Jantar".to_owned()),
        _ => return Err("index.json: no known format".to_owned()),
    }
    let mut plugins: Vec<Entry> = Vec::new();
    for v in root.get("plugins").map_or(&[][..], Json::as_array) {
        match entry(v) {
            Ok(e) if plugins.iter().any(|p| p.name == e.name) => log::warn!("catalog: {} twice", e.name),
            Ok(e) => plugins.push(e),
            Err(e) => log::warn!("catalog: {e}"),
        }
    }
    Ok(Index { plugins })
}

/// Where a plugin comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// From the catalog, this version.
    Catalog(String),
    /// The user's own (in their plugin directory).
    Own,
    /// Installed with Jantar or by the administrator.
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub origin: Origin,
    /// Its script.
    pub path: PathBuf,
}

/// The user's plugin directory (`~/.local/share/jantar/plugins`).
pub fn user_dir() -> Option<PathBuf> {
    dirs::data_home().map(|d| d.join("jantar/plugins"))
}

/// The origin of plugin `name` in the user's directory `root`, if it is there.
fn origin(root: &Path, name: &str) -> Option<Origin> {
    let dir = root.join(name);
    if dir.join("plugin.lua").is_file() {
        let mark = std::fs::read_to_string(dir.join(MARK)).ok();
        return Some(match mark {
            Some(m) => Origin::Catalog(
                m.trim()
                    .strip_prefix("version = ")
                    .unwrap_or("")
                    .trim_matches('"')
                    .to_owned(),
            ),
            None => Origin::Own,
        });
    }
    root.join(format!("{name}.lua")).is_file().then_some(Origin::Own)
}

/// Every plugin the shell would find, with where it comes from.
pub fn installed() -> Vec<Installed> {
    let root = user_dir();
    dirs::list_plugins()
        .into_iter()
        .filter_map(|name| {
            let path = dirs::find_plugin(&name)?;
            let origin = root
                .as_ref()
                .filter(|r| path.starts_with(r))
                .and_then(|r| origin(r, &name))
                .unwrap_or(Origin::System);
            Some(Installed { name, origin, path })
        })
        .collect()
}

/// Remove plugin `name` from the user's directory (a system plugin cannot be removed): a
/// catalog plugin is deleted, the user's own goes to the Trash.
pub fn remove(name: &str) -> Result<(), String> {
    if !dirs::is_plugin_name(name) {
        return Err(format!("{name:?} is not a plugin name"));
    }
    let root = user_dir().ok_or("no home directory")?;
    let (dir, file) = (root.join(name), root.join(format!("{name}.lua")));
    // A plugin from the catalog can be installed again; the user's own code goes to the
    // Trash, so a slip of the mouse loses nothing.
    let path = match origin(&root, name) {
        Some(Origin::Catalog(_)) => {
            return std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()));
        }
        Some(Origin::Own) if dir.join("plugin.lua").is_file() => dir,
        Some(Origin::Own) => file,
        Some(Origin::System) | None => return Err(format!("{name}: not in {}", root.display())),
    };
    crate::trash::put(&path)
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Is `program` an executable in PATH?
fn in_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|d| {
            std::fs::metadata(d.join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> String {
        format!(
            r#"{{"path": "{path}", "sha256": "{}", "size": 3}}"#,
            "a".repeat(64)
        )
    }

    #[test]
    fn an_index_is_read_and_checked() {
        let good = format!(
            r#"{{"name": "memory", "version": "1.0.0", "title": {{"en": "Memory", "pl": "Pamięć"}},
                "places": ["panel", "desktop"], "category": "system", "requires": [], "files": [{}, {}]}}"#,
            file("plugin.lua"),
            file("plugin.toml")
        );
        let bad = [
            format!(
                r#"{{"name": "../x", "version": "1", "files": [{}, {}]}}"#,
                file("plugin.lua"),
                file("plugin.toml")
            ),
            format!(
                r#"{{"name": "a", "version": "../1", "files": [{}, {}]}}"#,
                file("plugin.lua"),
                file("plugin.toml")
            ),
            format!(
                r#"{{"name": "b", "version": "1", "files": [{}, {}]}}"#,
                file("plugin.lua"),
                file("../plugin.toml")
            ),
            format!(
                r#"{{"name": "c", "version": "1", "files": [{}, {}]}}"#,
                file("plugin.lua"),
                file(".catalog")
            ),
            format!(
                r#"{{"name": "d", "version": "1", "files": [{}]}}"#,
                file("plugin.lua")
            ),
        ];
        let text = format!(r#"{{"format": 1, "plugins": [{good}, {}]}}"#, bad.join(", "));
        let index = parse_index(&text).expect("an index");
        assert_eq!(index.plugins.len(), 1, "{index:?}");
        let m = index.get("memory").expect("memory");
        assert_eq!(text_of(m, "pl"), "Pamięć");
        assert_eq!(text_of(m, "de"), "Memory");
        assert_eq!(m.places, ["panel", "desktop"]);
        assert_eq!(m.category, "system");
        assert!(parse_index(r#"{"format": 2, "plugins": []}"#).is_err());
        assert!(parse_index(r#"{"plugins": []}"#).is_err());
    }

    fn text_of<'a>(e: &'a Entry, code: &str) -> &'a str {
        text(&e.title, code)
    }
}
