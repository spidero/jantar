//! A copy of the desktop in one file: `jantar.toml`, the user's plugins with their data,
//! the wallpaper picture and a list of the installed programs. Written and brought back by
//! the "Desktop copy" page and `jantar-settings --export` / `--import`.
//!
//! The file is a `.tar.gz` anyone can look into:
//!   manifest.toml            format, Jantar version, date, what was left out
//!   jantar.toml              without passwords and keys (`jantar_config::secrets`)
//!   programs.toml            [[program]] id, name, source, package
//!   plugins/<name>/…         also plugins/<name>.lua
//!   plugin-data/<name>/…
//!   wallpapers/<path below the home directory>
//!
//! Bringing one back trusts nothing in it: only plain files with these names are taken, in
//! limited sizes, and the settings must be valid before anything is changed. What was here
//! before is saved first.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use jantar_config::Config;
use jantar_config::edit::ConfigDoc;
use jantar_config::secrets::{self, KeyPath};

const FORMAT: i64 = 1;
const MANIFEST: &str = "manifest.toml";
const CONFIG: &str = "jantar.toml";
const PROGRAMS: &str = "programs.toml";

/// Limits, for writing and for reading: far above any real desktop.
const MAX_TEXT: u64 = 4 << 20;
const MAX_PICTURE: u64 = 64 << 20;
const MAX_FOLDER: u64 = 64 << 20;
const MAX_TOTAL: u64 = 512 << 20;
const MAX_FILES: usize = 20_000;
/// Copies of the state before a restore that are kept.
const KEPT: usize = 5;

/// Where things are; the tests have their own.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    /// `jantar.toml`.
    pub config: PathBuf,
    /// `~/.local/share/jantar`.
    pub data: PathBuf,
    /// `~/.local/state/jantar`.
    pub state: PathBuf,
}

impl Places {
    pub fn new() -> Result<Self, String> {
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
        let (Some(home), Some(config), Some(data), Some(state)) = (
            home,
            jantar_config::default_path(),
            jantar_xdg::dirs::data_home(),
            jantar_xdg::dirs::state_home(),
        ) else {
            return Err("HOME is not set".into());
        };
        Ok(Self {
            home: home.into(),
            config,
            data: data.join("jantar"),
            state: state.join("jantar"),
        })
    }
}

/// A program of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Desktop file ID.
    pub id: String,
    pub name: String,
    /// `deb`, `rpm`, `arch`, `flatpak`, `snap`; empty = the user's own.
    pub source: String,
    pub package: String,
}

/// What was written.
#[derive(Debug, Clone)]
pub struct Saved {
    pub file: PathBuf,
    /// Settings left out because they hold a password or a key.
    pub secrets: Vec<String>,
    /// Too large to copy.
    pub skipped: Vec<String>,
}

/// What a copy holds, before it is brought back.
#[derive(Debug, Clone, Default)]
pub struct Contents {
    pub file: PathBuf,
    pub version: String,
    pub created: String,
    pub plugins: Vec<String>,
    pub pictures: usize,
    /// It turns on the kiosk mode, which stays off here.
    pub kiosk: bool,
    /// Programs it lists that are not installed here.
    pub missing: Vec<Program>,
    config: String,
    left_out: Vec<KeyPath>,
}

#[derive(Debug, Clone)]
pub struct Restored {
    pub config: Config,
    /// The copy of what was here before.
    pub before: PathBuf,
}

// ---- writing ----

/// Write a copy to a new file in `dir`.
pub fn export(places: &Places, dir: &Path, programs: &[Program]) -> Result<Saved, String> {
    let day = now("%Y-%m-%d");
    write_new(places, dir, &format!("jantar-{day}"), programs, true)
}

fn write_new(
    places: &Places,
    dir: &Path,
    name: &str,
    programs: &[Program],
    without_secrets: bool,
) -> Result<Saved, String> {
    let (file, out) = new_file(dir, name)?;
    let result = write_to(places, out, programs, without_secrets);
    match result {
        Ok((secrets, skipped)) => Ok(Saved {
            file,
            secrets,
            skipped,
        }),
        Err(e) => {
            let _ = fs::remove_file(&file);
            Err(e)
        }
    }
}

fn now(format: &str) -> String {
    jantar_config::time::format(format, &jantar_config::time::now()).unwrap_or_default()
}

/// A file that was not there yet: `<name>.tar.gz`, `<name>-2.tar.gz`… Only for the user's
/// eyes: commands and plugin data may tell more than one thinks.
fn new_file(dir: &Path, name: &str) -> Result<(PathBuf, File), String> {
    for n in 1..1000 {
        let file = dir.join(match n {
            1 => format!("{name}.tar.gz"),
            n => format!("{name}-{n}.tar.gz"),
        });
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
        {
            Ok(f) => return Ok((file, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(at(&file, e)),
        }
    }
    Err(format!("{}: no free name", dir.display()))
}

fn at(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

type Tar = tar::Builder<flate2::write::GzEncoder<io::BufWriter<File>>>;

fn write_to(
    places: &Places,
    out: File,
    programs: &[Program],
    without_secrets: bool,
) -> Result<(Vec<String>, Vec<String>), String> {
    let text = match fs::read_to_string(&places.config) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            format!("version = {}\n", jantar_config::SCHEMA_VERSION)
        }
        Err(e) => return Err(at(&places.config, e)),
    };
    let config = jantar_config::parse(&text)
        .map_err(|e| at(&places.config, e))?
        .config;
    let (text, left_out) = if without_secrets {
        secrets::without_secrets(&text)?
    } else {
        (text, Vec::new())
    };

    let gz = flate2::write::GzEncoder::new(io::BufWriter::new(out), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    let mut skipped = Vec::new();
    let io = |e: io::Error| e.to_string();
    add_text(&mut tar, MANIFEST, &manifest(&left_out)).map_err(io)?;
    add_text(&mut tar, CONFIG, &text).map_err(io)?;
    if !programs.is_empty() {
        add_text(&mut tar, PROGRAMS, &programs_text(programs)).map_err(io)?;
    }
    for part in ["plugins", "plugin-data"] {
        for (name, path) in named_entries(&places.data.join(part), part == "plugins") {
            let mut files = Vec::new();
            let size = files_below(&path, Path::new(&name), &mut files);
            if size > MAX_FOLDER {
                skipped.push(format!("{part}/{name}"));
                continue;
            }
            for (inner, path) in files {
                add_file(&mut tar, &Path::new(part).join(inner), &path).map_err(|e| at(&path, e))?;
            }
        }
    }
    for (inner, path) in pictures(places, &config) {
        match fs::metadata(&path) {
            Ok(m) if m.len() > MAX_PICTURE => skipped.push(jantar_config::portable_path(&path)),
            Ok(_) => {
                add_file(&mut tar, &Path::new("wallpapers").join(inner), &path).map_err(|e| at(&path, e))?
            }
            // The setting points at a picture that is gone: nothing to copy.
            Err(_) => {}
        }
    }
    let mut out = tar.into_inner().and_then(|gz| gz.finish()).map_err(io)?;
    out.flush().map_err(io)?;
    out.get_ref().sync_all().map_err(io)?;
    Ok((left_out.iter().map(shown).collect(), skipped))
}

/// `plugins.mail.password`, `keys.custom[2].command`.
fn shown(path: &KeyPath) -> String {
    let mut out = String::new();
    for key in path {
        match key.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
            Some(n) => out.push_str(&format!("[{}]", n + 1)),
            None => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(key);
            }
        }
    }
    out
}

fn manifest(left_out: &[KeyPath]) -> String {
    let mut t = toml::Table::new();
    t.insert("format".into(), FORMAT.into());
    t.insert("jantar".into(), env!("CARGO_PKG_VERSION").into());
    let created = now("%Y-%m-%d %H:%M");
    t.insert("created".into(), created.into());
    let paths: Vec<toml::Value> = left_out.iter().map(|p| p.clone().into()).collect();
    t.insert("left_out".into(), paths.into());
    t.to_string()
}

fn programs_text(programs: &[Program]) -> String {
    let list: Vec<toml::Value> = programs
        .iter()
        .map(|p| {
            let mut t = toml::Table::new();
            for (key, value) in [
                ("id", &p.id),
                ("name", &p.name),
                ("source", &p.source),
                ("package", &p.package),
            ] {
                if !value.is_empty() {
                    t.insert(key.into(), value.as_str().into());
                }
            }
            t.into()
        })
        .collect();
    let mut t = toml::Table::new();
    t.insert("program".into(), list.into());
    t.to_string()
}

fn add_text(tar: &mut Tar, name: &str, text: &str) -> io::Result<()> {
    add(tar, Path::new(name), text.len() as u64, 0o600, text.as_bytes())
}

fn add_file(tar: &mut Tar, name: &Path, path: &Path) -> io::Result<()> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    let mode = if meta.permissions().mode() & 0o100 != 0 {
        0o700
    } else {
        0o600
    };
    // A file that grows meanwhile must not break the archive; one that shrinks is padded.
    let data = file.chain(io::repeat(0)).take(meta.len());
    add(tar, name, meta.len(), mode, data)
}

fn add(tar: &mut Tar, name: &Path, size: u64, mode: u32, data: impl Read) -> io::Result<()> {
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Regular);
    h.set_size(size);
    h.set_mode(mode);
    h.set_mtime(jiff::Timestamp::now().as_second().max(0) as u64);
    tar.append_data(&mut h, name, data)
}

/// The plugins (or their data) in `dir`: the name in the archive and the path.
fn named_entries(dir: &Path, scripts: bool) -> Vec<(String, PathBuf)> {
    let mut list: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            allowed_name(&name, scripts).then(|| (name, e.path()))
        })
        .collect();
    list.sort();
    list
}

/// `<plugin>`, or `<plugin>.lua` among the plugins.
fn allowed_name(name: &str, scripts: bool) -> bool {
    let plugin = if scripts {
        name.strip_suffix(".lua").unwrap_or(name)
    } else {
        name
    };
    jantar_config::is_plugin_name(plugin)
}

/// The plain files at and below `path` (links inside are not followed; the plugin itself
/// may be a link to where its author works on it). Returns their size together.
fn files_below(path: &Path, name: &Path, files: &mut Vec<(PathBuf, PathBuf)>) -> u64 {
    let Ok(meta) = fs::metadata(path) else { return 0 };
    if meta.is_file() {
        files.push((name.to_owned(), path.to_owned()));
        return meta.len();
    }
    let mut size = 0;
    for e in fs::read_dir(path).into_iter().flatten().flatten() {
        // `.git` and the like do not belong to a plugin.
        let hidden = e.file_name().as_encoded_bytes().starts_with(b".");
        let Ok(kind) = e.file_type() else { continue };
        if hidden || !(kind.is_file() || kind.is_dir()) || files.len() >= MAX_FILES {
            continue;
        }
        size += files_below(&e.path(), &name.join(e.file_name()), files);
        if size > MAX_FOLDER {
            break;
        }
    }
    size
}

/// The single pictures the wallpaper settings name, below the home directory: the path
/// there and the full path. Pictures elsewhere belong to packages.
fn pictures(places: &Places, config: &Config) -> BTreeMap<PathBuf, PathBuf> {
    let w = &config.wallpaper;
    let dir = places.config.parent().unwrap_or(&places.home);
    std::iter::once(w.image.as_str())
        .chain(w.monitors.values().map(|m| m.image.as_str()))
        .filter_map(|value| {
            // `~` by hand: the tests have a home of their own.
            let path = match value.strip_prefix("~/") {
                Some(rest) => places.home.join(rest),
                None => jantar_config::resolve_path(value, dir)?,
            };
            let inner = path.strip_prefix(&places.home).ok()?.to_owned();
            (plain(&inner) && is_picture(&inner)).then_some((inner, path))
        })
        .collect()
}

fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| jantar_config::IMAGE_EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

/// Only names: no `..`, no root.
fn plain(path: &Path) -> bool {
    path.components().next().is_some() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

// ---- reading ----

/// Read the archive once, handing every file that belongs in a copy to `each`.
fn read(
    file: &Path,
    mut each: impl FnMut(&Path, &mut dyn Read, u64, u32) -> Result<(), String>,
) -> Result<(), String> {
    let damaged = |e: io::Error| format!("{}: not a copy of a Jantar desktop ({e})", file.display());
    let input = File::open(file).map_err(|e| at(file, e))?;
    // The limit also ends an archive made to unpack without end.
    let gz = flate2::read::GzDecoder::new(io::BufReader::new(input)).take(MAX_TOTAL);
    let mut tar = tar::Archive::new(gz);
    for (n, entry) in tar.entries().map_err(damaged)?.enumerate() {
        let mut entry = entry.map_err(damaged)?;
        if n >= MAX_FILES {
            return Err(format!("{}: too many files", file.display()));
        }
        let name = entry.path().map_err(damaged)?.into_owned();
        if entry.header().entry_type() != tar::EntryType::Regular || !plain(&name) {
            continue;
        }
        let size = entry.size();
        let mode = entry.header().mode().unwrap_or(0o600);
        each(&name, &mut entry, size, mode)?;
    }
    Ok(())
}

fn read_text(name: &Path, data: &mut dyn Read, size: u64) -> Result<String, String> {
    if size > MAX_TEXT {
        return Err(format!("{}: too large", name.display()));
    }
    let mut text = String::new();
    data.read_to_string(&mut text).map_err(|e| at(name, e))?;
    Ok(text)
}

/// The first two parts of a name: `plugins/<name>/…` → ("plugins", "<name>").
fn parts(name: &Path) -> (Option<&str>, Option<&str>) {
    let mut c = name.components().map(|c| c.as_os_str().to_str());
    (c.next().flatten(), c.next().flatten())
}

/// What the copy in `file` holds; an error when it is not one, or its settings are not
/// valid here. `installed`: desktop file IDs of the programs here.
pub fn look(file: &Path, installed: &HashSet<String>) -> Result<Contents, String> {
    let (mut manifest, mut config, mut programs) = (None, None, None);
    let mut plugins = BTreeSet::new();
    let mut pictures = 0;
    read(file, |name, data, size, _| {
        match parts(name) {
            (Some(MANIFEST), None) => manifest = Some(read_text(name, data, size)?),
            (Some(CONFIG), None) => config = Some(read_text(name, data, size)?),
            (Some(PROGRAMS), None) => programs = Some(read_text(name, data, size)?),
            (Some("plugins"), Some(p)) if allowed_name(p, true) => {
                plugins.insert(p.strip_suffix(".lua").unwrap_or(p).to_owned());
            }
            (Some("wallpapers"), Some(_)) => pictures += 1,
            _ => {}
        }
        Ok(())
    })?;
    let wrong = || format!("{}: not a copy of a Jantar desktop", file.display());
    let (Some(manifest), Some(config)) = (manifest, config) else {
        return Err(wrong());
    };
    let manifest: toml::Table = manifest.parse().map_err(|_| wrong())?;
    let text = |key: &str| {
        let t = manifest.get(key).and_then(|v| v.as_str()).unwrap_or_default();
        t.chars().filter(|c| !c.is_control()).take(40).collect::<String>()
    };
    let version = text("jantar");
    if manifest.get("format").and_then(|f| f.as_integer()) != Some(FORMAT) {
        return Err(format!("{}: made by another Jantar ({version})", file.display()));
    }
    let parsed = jantar_config::parse(&config).map_err(|e| format!("{CONFIG} (Jantar {version}): {e}"))?;
    let left_out = manifest
        .get("left_out")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|p| {
            p.as_array()?
                .iter()
                .map(|k| k.as_str().map(str::to_owned))
                .collect()
        })
        .collect();
    let missing = programs
        .map(|t| read_programs(&t))
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !installed.contains(&p.id))
        .collect();
    Ok(Contents {
        file: file.to_owned(),
        version,
        created: text("created"),
        plugins: plugins.into_iter().collect(),
        pictures,
        kiosk: parsed.config.kiosk.enabled,
        missing,
        config,
        left_out,
    })
}

fn read_programs(text: &str) -> Vec<Program> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let list = table.get("program").and_then(|p| p.as_array());
    list.into_iter()
        .flatten()
        .filter_map(|p| {
            let get = |key: &str| {
                let t = p.get(key).and_then(|v| v.as_str()).unwrap_or_default();
                t.chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect::<String>()
            };
            let p = Program {
                id: get("id"),
                name: get("name"),
                source: get("source"),
                package: get("package"),
            };
            (!p.id.is_empty() && !p.name.is_empty()).then_some(p)
        })
        .collect()
}

/// Bring the copy back: its settings, plugins, plugin data and pictures replace what is
/// here (a picture that exists stays). What was here is saved first.
pub fn restore(places: &Places, contents: &Contents, programs: &[Program]) -> Result<Restored, String> {
    let current = fs::read_to_string(&places.config).unwrap_or_default();
    let kiosk_here = jantar_config::parse(&current).is_ok_and(|l| l.config.kiosk.enabled);
    let text = secrets::keep_secrets(&contents.config, &current, &contents.left_out)?;
    let mut doc = ConfigDoc::from_text(&places.config, &text)?;
    // A copy must not lock anyone out of the computer: the kiosk is turned on on its page.
    if contents.kiosk && !kiosk_here {
        doc.set(&["kiosk", "enabled"], false);
    }
    let config = doc.config()?;
    let wanted = pictures(places, &config);

    private_dir(&places.state)?;
    let stamp = now("%Y-%m-%d-%H%M%S");
    let before = write_new(
        places,
        &places.state,
        &format!("before-restore-{stamp}"),
        programs,
        false,
    )?
    .file;
    forget_old(&places.state);

    // Unpacked beside the plugins, so that they change by renaming only.
    let staging = places.data.join(format!(".restore-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    private_dir(&staging)?;
    let result = unpack(places, contents, &staging, &wanted)
        .and_then(|()| swap(places, &staging))
        .and_then(|()| put_pictures(&staging, &wanted))
        .and_then(|()| doc.replace(&doc.text()));
    let _ = fs::remove_dir_all(&staging);
    let config = result?;
    Ok(Restored { config, before })
}

fn private_dir(dir: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| at(dir, e))
}

fn unpack(
    places: &Places,
    contents: &Contents,
    staging: &Path,
    wanted: &BTreeMap<PathBuf, PathBuf>,
) -> Result<(), String> {
    let mut sizes: BTreeMap<PathBuf, u64> = BTreeMap::new();
    read(&contents.file, |name, data, size, mode| {
        let limit = match parts(name) {
            (Some(part @ ("plugins" | "plugin-data")), Some(p)) if allowed_name(p, part == "plugins") => {
                let sum = sizes.entry(Path::new(part).join(p)).or_default();
                *sum += size;
                *sum <= MAX_FOLDER
            }
            (Some("wallpapers"), Some(_)) => {
                let inner = name.strip_prefix("wallpapers").unwrap_or(name);
                let Some(target) = wanted.get(inner) else {
                    return Ok(());
                };
                if target.exists() {
                    return Ok(());
                }
                size <= MAX_PICTURE
            }
            _ => return Ok(()),
        };
        if !limit {
            return Err(format!("{}: too large", name.display()));
        }
        let path = staging.join(name);
        private_dir(path.parent().unwrap_or(&places.data))?;
        let mode = if mode & 0o100 != 0 { 0o755 } else { 0o644 };
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&path)
            .map_err(|e| at(name, e))?;
        io::copy(data, &mut out).map_err(|e| at(name, e))?;
        Ok(())
    })
}

/// Put the unpacked plugins and their data in place; on an error the old ones come back.
fn swap(places: &Places, staging: &Path) -> Result<(), String> {
    let old = staging.join("old");
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut put = || -> Result<(), String> {
        for part in ["plugins", "plugin-data"] {
            private_dir(&places.data.join(part))?;
            private_dir(&old.join(part))?;
            for (name, new) in named_entries(&staging.join(part), part == "plugins") {
                let target = places.data.join(part).join(&name);
                let mut kept = None;
                if fs::symlink_metadata(&target).is_ok() {
                    let aside = old.join(part).join(&name);
                    fs::rename(&target, &aside).map_err(|e| at(&target, e))?;
                    kept = Some(aside);
                }
                done.push((target.clone(), kept));
                fs::rename(&new, &target).map_err(|e| at(&target, e))?;
            }
        }
        Ok(())
    };
    let result = put();
    if result.is_err() {
        for (target, kept) in done.into_iter().rev() {
            let _ = fs::remove_dir_all(&target).or_else(|_| fs::remove_file(&target));
            if let Some(kept) = kept {
                let _ = fs::rename(kept, &target);
            }
        }
    }
    result
}

fn put_pictures(staging: &Path, wanted: &BTreeMap<PathBuf, PathBuf>) -> Result<(), String> {
    for (inner, target) in wanted {
        let new = staging.join("wallpapers").join(inner);
        if !new.is_file() {
            continue;
        }
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(|e| at(dir, e))?;
        }
        // Possibly another disk: a copy, never over a file that is there.
        let mut out = match OpenOptions::new().write(true).create_new(true).open(target) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(at(target, e)),
        };
        File::open(&new)
            .and_then(|mut f| io::copy(&mut f, &mut out))
            .map_err(|e| at(target, e))?;
    }
    Ok(())
}

/// Only the latest copies made before a restore stay.
fn forget_old(state: &Path) {
    let mut files: Vec<PathBuf> = fs::read_dir(state)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("before-restore-") && name.ends_with(".tar.gz")
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    let extra = files.len().saturating_sub(KEPT);
    for f in &files[..extra] {
        let _ = fs::remove_file(f);
    }
}

// ---- programs ----

/// The programs of the menu with the packages they come from.
pub fn installed_programs() -> Vec<Program> {
    let lang = std::env::var("LANG").unwrap_or_default();
    let mut list: Vec<(PathBuf, Program)> = jantar_xdg::apps::scan(&lang)
        .into_iter()
        .map(|a| {
            let (source, package) = store_package(&a.file, &a.id);
            let p = Program {
                id: a.id,
                name: a.entry.name,
                source: source.into(),
                package,
            };
            (a.file, p)
        })
        .collect();
    let files: Vec<&Path> = list
        .iter()
        .filter(|(f, p)| p.source.is_empty() && f.starts_with("/usr"))
        .map(|(f, _)| f.as_path())
        .collect();
    if !files.is_empty()
        && let Some((source, owners)) = owners(&files)
    {
        for (f, p) in &mut list {
            if let Some(package) = owners.get(f.as_path()) {
                p.source = source.into();
                p.package.clone_from(package);
            }
        }
    }
    list.into_iter().map(|(_, p)| p).collect()
}

/// Flatpak and Snap tell it by where the desktop file is.
fn store_package(file: &Path, id: &str) -> (&'static str, String) {
    let path = file.to_string_lossy();
    if path.contains("/flatpak/exports/") {
        return ("flatpak", id.trim_end_matches(".desktop").to_owned());
    }
    if path.starts_with("/var/lib/snapd/")
        && let Some((snap, _)) = id.split_once('_')
    {
        return ("snap", snap.to_owned());
    }
    ("", String::new())
}

/// Ask the system's package manager who owns the files.
fn owners(files: &[&Path]) -> Option<(&'static str, BTreeMap<PathBuf, String>)> {
    let ask = |program: &str, args: &[&str]| -> Option<String> {
        let out = Command::new(program)
            .args(args)
            .args(files)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        // The status is an error as soon as one file belongs to nobody.
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (!text.trim().is_empty()).then_some(text)
    };
    if let Some(text) = ask("dpkg-query", &["-S"]) {
        return Some(("deb", dpkg_owners(&text)));
    }
    if let Some(text) = ask("pacman", &["-Qo"]) {
        return Some(("arch", pacman_owners(&text)));
    }
    // One line a file, in order; a file of nobody gives a sentence with spaces.
    let text = ask("rpm", &["-qf", "--qf", "%{NAME}\\n"])?;
    let owners = files
        .iter()
        .zip(text.lines())
        .filter(|(_, name)| !name.contains(' '))
        .map(|(f, name)| (f.to_path_buf(), name.to_owned()))
        .collect();
    Some(("rpm", owners))
}

/// `foot: /usr/share/applications/foot.desktop`, `libc6:amd64, x: /path`.
fn dpkg_owners(text: &str) -> BTreeMap<PathBuf, String> {
    text.lines()
        .filter_map(|line| {
            let (packages, path) = line.split_once(": ")?;
            let first = packages.split(',').next()?.trim();
            let name = first.split(':').next()?;
            (!name.contains(' ')).then(|| (path.into(), name.to_owned()))
        })
        .collect()
}

/// `/usr/share/applications/foot.desktop is owned by foot 1.25.0-1`.
fn pacman_owners(text: &str) -> BTreeMap<PathBuf, String> {
    text.lines()
        .filter_map(|line| {
            let (path, rest) = line.split_once(" is owned by ")?;
            Some((path.into(), rest.split_whitespace().next()?.to_owned()))
        })
        .collect()
}

/// This system's packages.
pub fn system_source() -> &'static str {
    let here = |p: &str| Path::new(p).exists();
    if here("/usr/bin/apt-get") {
        "deb"
    } else if here("/usr/bin/pacman") {
        "arch"
    } else if here("/usr/bin/dnf") {
        "rpm"
    } else {
        ""
    }
}

/// The commands that install the missing programs which come from the same kind of
/// packages as this system's, or from a store.
pub fn install_commands(missing: &[Program], system: &str) -> Vec<String> {
    [
        ("deb", "sudo apt install"),
        ("arch", "sudo pacman -S --needed"),
        ("rpm", "sudo dnf install"),
        ("flatpak", "flatpak install flathub"),
        ("snap", "sudo snap install"),
    ]
    .into_iter()
    .filter(|(source, _)| matches!(*source, "flatpak" | "snap") || *source == system)
    .filter_map(|(source, command)| {
        let names: BTreeSet<&str> = missing
            .iter()
            .filter(|p| p.source == source && safe_package(&p.package))
            .map(|p| p.package.as_str())
            .collect();
        (!names.is_empty()).then(|| format!("{command} {}", names.into_iter().collect::<Vec<_>>().join(" ")))
    })
    .collect()
}

/// The command is pasted into a terminal: nothing but a package's name goes in it.
fn safe_package(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Desk {
        root: PathBuf,
        places: Places,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn desk(name: &str) -> Desk {
        let root = std::env::temp_dir().join(format!("jantar-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        let places = Places {
            config: home.join(".config/jantar/jantar.toml"),
            data: home.join(".local/share/jantar"),
            state: home.join(".local/state/jantar"),
            home,
        };
        for d in [
            places.config.parent().expect("dir").to_owned(),
            places.data.clone(),
            root.join("out"),
        ] {
            fs::create_dir_all(d).expect("mkdir");
        }
        Desk { root, places }
    }

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().expect("dir")).expect("mkdir");
        fs::write(path, text).expect("write");
    }

    fn get(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    const TOML: &str = "version = 1\n[wallpaper]\nimage = \"~/Pictures/a.jpg\"\n[kiosk]\nenabled = true\ncommand = \"foot\"\n\
                        [plugins.mail]\npassword = \"abc\"\nhost = \"x\"\n";

    fn full(name: &str) -> (Desk, Saved) {
        let d = desk(name);
        let p = &d.places;
        put(p.config.clone(), TOML);
        put(p.home.join("Pictures/a.jpg"), "picture");
        put(p.data.join("plugins/mail/plugin.lua"), "new code");
        put(p.data.join("plugins/mail/.git/config"), "no");
        put(p.data.join("plugins/one.lua"), "one");
        put(p.data.join("plugin-data/mail/main"), "data");
        std::os::unix::fs::symlink("/etc/passwd", p.data.join("plugins/mail/link")).expect("link");
        let programs = [Program {
            id: "foot.desktop".into(),
            name: "Foot".into(),
            source: "deb".into(),
            package: "foot".into(),
        }];
        let saved = export(p, &d.root.join("out"), &programs).expect("export");
        (d, saved)
    }

    #[test]
    fn a_copy_moves_to_another_computer() {
        let (a, saved) = full("move-a");
        assert_eq!(saved.secrets, ["plugins.mail.password"]);
        assert!(saved.skipped.is_empty());
        let mode = fs::metadata(&saved.file).expect("file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // A second copy on the same day has a name of its own.
        let second = export(&a.places, &a.root.join("out"), &[]).expect("export");
        assert_ne!(second.file, saved.file);

        let b = desk("move-b");
        let p = &b.places;
        put(
            p.config.clone(),
            "version = 1\n[clock]\n".replace("[clock]\n", "").as_str(),
        );
        put(p.data.join("plugins/mail/plugin.lua"), "old code");
        put(p.data.join("plugins/mail/old.txt"), "old");
        put(p.data.join("plugins/mine/plugin.lua"), "mine");
        let c = look(&saved.file, &HashSet::new()).expect("look");
        assert_eq!(c.plugins, ["mail", "one"]);
        assert_eq!((c.pictures, c.kiosk, c.missing.len()), (1, true, 1));
        assert_eq!(install_commands(&c.missing, "deb"), ["sudo apt install foot"]);
        assert!(install_commands(&c.missing, "arch").is_empty());

        let r = restore(p, &c, &[]).expect("restore");
        assert!(!r.config.kiosk.enabled, "the kiosk stays off");
        assert!(!get(p.config.clone()).contains("abc"));
        assert_eq!(get(p.home.join("Pictures/a.jpg")), "picture");
        assert_eq!(get(p.data.join("plugins/mail/plugin.lua")), "new code");
        assert_eq!(get(p.data.join("plugins/one.lua")), "one");
        assert_eq!(get(p.data.join("plugin-data/mail/main")), "data");
        assert!(!p.data.join("plugins/mail/old.txt").exists());
        assert!(!p.data.join("plugins/mail/.git").exists());
        assert!(!p.data.join("plugins/mail/link").exists());
        assert_eq!(get(p.data.join("plugins/mine/plugin.lua")), "mine", "others stay");
        let left: Vec<_> = fs::read_dir(&p.data)
            .expect("dir")
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");

        // Back to what was there.
        let c = look(&r.before, &HashSet::new()).expect("look");
        restore(p, &c, &[]).expect("restore");
        assert_eq!(get(p.data.join("plugins/mail/plugin.lua")), "old code");
        assert_eq!(get(p.data.join("plugins/mail/old.txt")), "old");
        assert_eq!(get(p.config.clone()), "version = 1\n");
    }

    #[test]
    fn the_same_computer_keeps_passwords_kiosk_and_pictures() {
        let (d, saved) = full("same");
        let p = &d.places;
        put(p.home.join("Pictures/a.jpg"), "changed");
        let c = look(&saved.file, &HashSet::from(["foot.desktop".to_owned()])).expect("look");
        assert!(c.missing.is_empty());
        let r = restore(p, &c, &[]).expect("restore");
        assert!(r.config.kiosk.enabled);
        assert!(get(p.config.clone()).contains("password = \"abc\""));
        assert_eq!(get(p.home.join("Pictures/a.jpg")), "changed", "never overwritten");
    }

    fn archive(d: &Desk, files: &[(&str, &str)]) -> PathBuf {
        let file = d.root.join("evil.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            io::BufWriter::new(File::create(&file).expect("file")),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(gz);
        for (name, text) in files {
            // Straight into the header: the tar crate refuses to write such names.
            let mut h = tar::Header::new_gnu();
            h.as_gnu_mut().expect("gnu").name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_size(text.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            tar.append(&h, text.as_bytes()).expect("append");
        }
        tar.into_inner().and_then(|g| g.finish()).expect("finish");
        file
    }

    #[test]
    fn a_strange_archive_changes_nothing_else() {
        let d = desk("evil");
        let p = &d.places;
        let good = "format = 1\njantar = \"0.17.0\"\n";
        let toml = "version = 1\n[wallpaper]\nimage = \"~/w.png\"\n";
        let file = archive(
            &d,
            &[
                (MANIFEST, good),
                (CONFIG, toml),
                ("plugins/../../x", "x"),
                ("/abs", "x"),
                ("plugins/a b/plugin.lua", "x"),
                ("wallpapers/.bashrc", "x"),
                ("wallpapers/other.png", "x"),
                ("wallpapers/w.png", "w"),
                ("home/x", "x"),
            ],
        );
        let c = look(&file, &HashSet::new()).expect("look");
        assert!(c.plugins.is_empty());
        restore(p, &c, &[]).expect("restore");
        assert_eq!(get(p.home.join("w.png")), "w");
        for gone in [".bashrc", "other.png", "x", ".local/share/x", ".local/x"] {
            assert!(!p.home.join(gone).exists(), "{gone}");
        }
        assert_eq!(fs::read_dir(p.data.join("plugins")).expect("dir").count(), 0);

        for (files, why) in [
            (vec![(CONFIG, toml)], "not a copy"),
            (
                vec![(MANIFEST, "format = 2\njantar = \"9\"\n"), (CONFIG, toml)],
                "another Jantar",
            ),
            (
                vec![(MANIFEST, good), (CONFIG, "version = 1\n[panel]\nsize = \"x\"\n")],
                CONFIG,
            ),
        ] {
            let e = look(&archive(&d, &files), &HashSet::new()).expect_err("refused");
            assert!(e.contains(why), "{e}");
        }
        put(d.root.join("text"), "hello");
        assert!(look(&d.root.join("text"), &HashSet::new()).is_err());
    }

    #[test]
    fn package_managers_answers() {
        let o = dpkg_owners(
            "foot: /a/foot.desktop\nlibx:amd64, liby: /a/x.desktop\ndiversion by dash from: /bin/sh\n",
        );
        assert_eq!(
            o.get(Path::new("/a/foot.desktop")).map(String::as_str),
            Some("foot")
        );
        assert_eq!(o.get(Path::new("/a/x.desktop")).map(String::as_str), Some("libx"));
        assert_eq!(o.len(), 2);
        let o = pacman_owners("/a/foot.desktop is owned by foot 1.25-1\n");
        assert_eq!(
            o.get(Path::new("/a/foot.desktop")).map(String::as_str),
            Some("foot")
        );
        assert_eq!(
            store_package(
                Path::new("/var/lib/snapd/desktop/applications/a_b.desktop"),
                "a_b.desktop"
            ),
            ("snap", "a".into())
        );
        assert!(!safe_package("a;rm") && !safe_package("-y") && !safe_package(""));
    }
}
