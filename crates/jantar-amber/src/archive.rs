//! Archives as folders, built in as ZIP is in Total Commander: ZIP and tar (plain, gz,
//! bz2, xz, zst) by Rust libraries, 7z and RAR through the programs `7z` and `unrar`
//! (`rar` for packing) when they are installed.
//!
//! Listing, extracting, packing, and adding to or removing from a ZIP. What is taken
//! out lands only under the target folder: names with ".." are refused, a leading "/"
//! is dropped, and nothing is written through a link.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use crate::ops::{Worker, interrupted};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Plain,
    Gz,
    Bz2,
    Xz,
    Zst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar(Codec),
    SevenZip,
    Rar,
}

/// Names that are archives, longest first where one ends another.
const SUFFIXES: &[(&str, Format)] = &[
    (".zip", Format::Zip),
    (".tar", Format::Tar(Codec::Plain)),
    (".tar.gz", Format::Tar(Codec::Gz)),
    (".tgz", Format::Tar(Codec::Gz)),
    (".tar.bz2", Format::Tar(Codec::Bz2)),
    (".tbz2", Format::Tar(Codec::Bz2)),
    (".tbz", Format::Tar(Codec::Bz2)),
    (".tar.xz", Format::Tar(Codec::Xz)),
    (".txz", Format::Tar(Codec::Xz)),
    (".tar.zst", Format::Tar(Codec::Zst)),
    (".tzst", Format::Tar(Codec::Zst)),
    (".7z", Format::SevenZip),
    (".rar", Format::Rar),
];

/// The archive a file name says (by its ending, case ignored).
pub fn format_of(name: &str) -> Option<Format> {
    let lower = name.to_lowercase();
    SUFFIXES
        .iter()
        .find(|(s, _)| lower.len() > s.len() && lower.ends_with(s))
        .map(|&(_, f)| f)
}

/// The endings a new archive can be given (Alt+F5), with what makes them.
pub fn pack_endings(tools: &Tools) -> Vec<&'static str> {
    let mut out = vec![".zip", ".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tar"];
    if tools.sevenzip.is_some() {
        out.push(".7z");
    }
    if tools.rar.is_some() {
        out.push(".rar");
    }
    out
}

impl Format {
    /// Entries can be added and removed (only a ZIP; the rest is read and made whole).
    pub fn writable(self) -> bool {
        self == Self::Zip
    }
}

/// The programs for 7z and RAR (`[amber.archivers]`), found or not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tools {
    pub sevenzip: Option<PathBuf>,
    pub unrar: Option<PathBuf>,
    pub rar: Option<PathBuf>,
}

impl Tools {
    pub fn find(settings: &jantar_config::AmberArchivers) -> Self {
        Self {
            sevenzip: settings.sevenzip_path(),
            unrar: settings.unrar_path(),
            rar: settings.rar_path(),
        }
    }

    /// Whether `format` can be read here (7z and RAR need their programs).
    pub fn can_read(&self, format: Format) -> bool {
        match format {
            Format::SevenZip => self.sevenzip.is_some(),
            Format::Rar => self.unrar.is_some() || self.sevenzip.is_some(),
            _ => true,
        }
    }
}

/// One entry of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its path inside, "a/b/c" (no leading or trailing "/").
    pub path: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    /// Unix seconds.
    pub mtime: i64,
}

/// A name from an archive as "a/b/c": a leading "/" and "./" dropped, empty parts
/// skipped. `None` for a name with ".." (never shown nor taken out) or nothing left.
pub fn normalize(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// `path` lies at or under `dir` ("" is the root, holding all).
pub fn under(path: &str, dir: &str) -> bool {
    dir.is_empty() || path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

/// `base` and `name` as one inner path.
pub fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else {
        format!("{base}/{name}")
    }
}

/// The list of `file`. Stopping (`stop`) ends it with an error.
pub fn list(file: &Path, format: Format, tools: &Tools, stop: &AtomicBool) -> io::Result<Vec<Item>> {
    let items = match format {
        Format::Zip => list_zip(file)?,
        Format::Tar(codec) => list_tar(file, codec, stop)?,
        Format::SevenZip => list_7z(file, tools)?,
        Format::Rar => match &tools.unrar {
            Some(unrar) => parse_unrar(&output(Command::new(unrar).args(["lt", "-p-", "--"]).arg(file))?),
            None => list_7z(file, tools)?,
        },
    };
    Ok(items)
}

fn list_zip(file: &Path) -> io::Result<Vec<Item>> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(file)?)).map_err(io::Error::other)?;
    let mut out = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(io::Error::other)?;
        let Some(path) = entry.name().ok().as_deref().and_then(normalize) else {
            continue;
        };
        out.push(Item {
            path,
            dir: entry.is_dir(),
            link: entry.is_symlink(),
            size: entry.size(),
            mtime: from_zip_time(entry.last_modified()),
        });
    }
    Ok(out)
}

fn list_tar(file: &Path, codec: Codec, stop: &AtomicBool) -> io::Result<Vec<Item>> {
    let mut tar = tar::Archive::new(decoder(File::open(file)?, codec)?);
    let mut out = Vec::new();
    for entry in tar.entries()? {
        if stop.load(Ordering::Relaxed) {
            return Err(interrupted());
        }
        let entry = entry?;
        let h = entry.header();
        let kind = h.entry_type();
        let (dir, link) = (kind.is_dir(), kind.is_symlink());
        if !(dir
            || link
            || kind.is_file()
            || kind.is_hard_link()
            || kind.is_gnu_sparse()
            || kind.is_contiguous())
        {
            continue;
        }
        let Some(path) = normalize(&String::from_utf8_lossy(&entry.path_bytes())) else {
            continue;
        };
        out.push(Item {
            path,
            dir,
            link,
            size: if dir || link { 0 } else { h.size().unwrap_or(0) },
            mtime: h.mtime().map_or(0, |t| t as i64),
        });
    }
    Ok(out)
}

fn list_7z(file: &Path, tools: &Tools) -> io::Result<Vec<Item>> {
    let Some(sevenzip) = &tools.sevenzip else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "7z"));
    };
    Ok(parse_7z(&output(
        Command::new(sevenzip).args(["l", "-slt", "-ba", "--"]).arg(file),
    )?))
}

/// The list `7z l -slt -ba` prints: blocks of "Key = value" lines.
fn parse_7z(text: &str) -> Vec<Item> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut path = None;
        let (mut dir, mut link, mut size, mut mtime) = (false, false, 0, 0);
        for line in block.lines() {
            let Some((key, value)) = line.split_once(" = ").or_else(|| line.split_once(" =")) else {
                continue;
            };
            match key.trim() {
                "Path" => path = normalize(value),
                "Size" => size = value.trim().parse().unwrap_or(0),
                "Modified" => mtime = local_time(value),
                "Folder" => dir |= value.trim() == "+",
                "Attributes" => {
                    dir |= value.starts_with('D');
                    link |= value
                        .split_whitespace()
                        .nth(1)
                        .is_some_and(|m| m.starts_with('l'));
                }
                _ => {}
            }
        }
        if let Some(path) = path {
            out.push(Item {
                path,
                dir,
                link,
                size: if dir { 0 } else { size },
                mtime,
            });
        }
    }
    out
}

/// The list `unrar lt` prints: "Name:", "Type:", "Size:", "mtime:" for each entry.
fn parse_unrar(text: &str) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut current: Option<Item> = None;
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(": ") else {
            continue;
        };
        match key {
            "Name" => {
                out.extend(current.take());
                current = normalize(value).map(|path| Item {
                    path,
                    dir: false,
                    link: false,
                    size: 0,
                    mtime: 0,
                });
            }
            "Type" if let Some(item) = &mut current => {
                item.dir = value.starts_with("Directory");
                item.link = value.contains("link");
            }
            "Size" if let Some(item) = &mut current => item.size = value.trim().parse().unwrap_or(0),
            "mtime" if let Some(item) = &mut current => item.mtime = local_time(value),
            _ => {}
        }
    }
    out.extend(current);
    out
}

/// "2026-12-19 16:46:58[.,fraction]" in local time, as Unix seconds (0 when unreadable).
fn local_time(text: &str) -> i64 {
    let text = text.trim();
    text.get(..19)
        .and_then(|t| jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", t).ok())
        .and_then(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).ok())
        .map_or(0, |z| z.timestamp().as_second())
}

/// A ZIP time (local, no zone) as Unix seconds.
fn from_zip_time(t: Option<zip::DateTime>) -> i64 {
    t.and_then(|d| {
        jiff::civil::DateTime::new(
            d.year() as i16,
            d.month() as i8,
            d.day() as i8,
            d.hour() as i8,
            d.minute() as i8,
            d.second() as i8,
            0,
        )
        .ok()
    })
    .and_then(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).ok())
    .map_or(0, |z| z.timestamp().as_second())
}

fn to_zip_time(time: Option<SystemTime>) -> zip::DateTime {
    time.and_then(|t| jiff::Timestamp::try_from(t).ok())
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).datetime())
        .and_then(|d| {
            zip::DateTime::from_date_and_time(
                d.year() as u16,
                d.month() as u8,
                d.day() as u8,
                d.hour() as u8,
                d.minute() as u8,
                d.second() as u8,
            )
            .ok()
        })
        .unwrap_or_default()
}

fn decoder(file: File, codec: Codec) -> io::Result<Box<dyn Read>> {
    let r = BufReader::with_capacity(1 << 16, file);
    Ok(match codec {
        Codec::Plain => Box::new(r),
        Codec::Gz => Box::new(flate2::bufread::MultiGzDecoder::new(r)),
        Codec::Bz2 => Box::new(bzip2::bufread::MultiBzDecoder::new(r)),
        Codec::Xz => Box::new(lzma_rust2::XzReader::new(r, true)),
        Codec::Zst => Box::new(ruzstd::decoding::StreamingDecoder::new(r).map_err(io::Error::other)?),
    })
}

/// Run a program for its output (stdin closed: a password question fails at once).
fn output(cmd: &mut Command) -> io::Result<String> {
    let out = cmd.stdin(Stdio::null()).output()?;
    // 7z: 1 is a warning, the list is whole.
    if !out.status.success() && out.status.code() != Some(1) {
        return Err(io::Error::other(tool_error(&out.stderr, &out.stdout)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn tool_error(stderr: &[u8], stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(if stderr.trim_ascii().is_empty() {
        stdout
    } else {
        stderr
    });
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(2)..].join(" ")
}

/// Run a program until it ends, killed when the operation is cancelled.
fn run(w: &mut Worker, cmd: &mut Command) -> io::Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(e) = &mut stderr {
            let _ = e.read_to_end(&mut text);
        }
        text
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if w.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(interrupted());
        }
        w.tick(false);
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = reader.join().unwrap_or_default();
    if status.success() || status.code() == Some(1) {
        Ok(())
    } else {
        Err(io::Error::other(tool_error(&text, &[])))
    }
}

/// What to take out of an archive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    /// Inner paths, each with all inside it; empty = everything.
    pub wanted: Vec<String>,
    /// The folder of the archive they are named from (the panel's), "" for its root.
    pub base: String,
}

impl Pick {
    /// The name `path` gets under the target, if it is picked.
    fn rel<'p>(&self, path: &'p str) -> Option<&'p str> {
        if !self.wanted.is_empty() && !self.wanted.iter().any(|w| under(path, w)) {
            return None;
        }
        if self.base.is_empty() {
            Some(path)
        } else {
            path.strip_prefix(self.base.as_str())?.strip_prefix('/')
        }
    }
}

/// Make the folders of `rel` under `dest` (`rel` itself too with `last`), refusing
/// to pass through anything that is not a real folder (a link to elsewhere).
fn make_dirs(dest: &Path, rel: &Path, last: bool) -> io::Result<()> {
    let mut at = dest.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    let n = if last {
        parts.len()
    } else {
        parts.len().saturating_sub(1)
    };
    for part in &parts[..n] {
        at.push(part);
        match at.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{}: not a folder", at.display()),
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(&at)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

enum What {
    Dir,
    File { mode: Option<u32> },
    Link(String),
}

/// Write one entry (`rel` under `dest`) from `src`.
fn put(
    w: &mut Worker,
    shown: &Path,
    dest: &Path,
    rel: &str,
    what: What,
    meta: (u64, i64),
    src: &mut dyn Read,
) -> io::Result<()> {
    let Some(clean) = normalize(rel) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a name that leads outside",
        ));
    };
    let rel = Path::new(&clean);
    let to = dest.join(rel);
    w.progress.name = clean.clone();
    w.tick(false);
    match what {
        What::Dir => make_dirs(dest, rel, true),
        What::File { mode } => {
            make_dirs(dest, rel, false)?;
            let Some((to, replace)) = w.claim(shown, meta, &to)? else {
                return Ok(());
            };
            let perms = std::fs::Permissions::from_mode(mode.unwrap_or(0o644) & 0o777);
            let mtime = (meta.1 > 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(meta.1 as u64));
            w.write_from(src, None, &to, replace, Some(perms), mtime)?;
            w.progress.items_done += 1;
            Ok(())
        }
        What::Link(target) => {
            make_dirs(dest, rel, false)?;
            let Some((to, replace)) = w.claim(shown, meta, &to)? else {
                return Ok(());
            };
            if replace {
                std::fs::remove_file(&to)?;
            }
            symlink(target, to)
        }
    }
}

/// Take `pick` out of `file` into `dest`. Errors are noted in the worker; a cancel
/// ends it.
pub fn extract(w: &mut Worker, file: &Path, format: Format, tools: &Tools, pick: &Pick, dest: &Path) {
    let done = match format {
        Format::Zip => extract_zip(w, file, pick, dest),
        Format::Tar(codec) => extract_tar(w, file, codec, pick, dest),
        Format::SevenZip | Format::Rar => extract_tool(w, file, format, tools, pick, dest),
    };
    match done {
        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
        Err(e) => w.error(file, &e),
        Ok(()) => {}
    }
}

/// Note an entry's error; a cancel goes on up.
fn noted(w: &mut Worker, name: &str, done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
        Err(e) => {
            w.note(format!("{name}: {e}"));
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

fn extract_zip(w: &mut Worker, file: &Path, pick: &Pick, dest: &Path) -> io::Result<()> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(file)?)).map_err(io::Error::other)?;
    for i in 0..zip.len() {
        if w.cancelled() {
            return Err(interrupted());
        }
        let shown = zip
            .name_for_index(i)
            .and_then(Result::ok)
            .unwrap_or_default()
            .to_string();
        let mut entry = match zip.by_index(i) {
            Ok(e) => e,
            Err(zip::result::ZipError::UnsupportedArchive(why)) => {
                w.note(format!("{shown}: {why}"));
                continue;
            }
            Err(e) => return Err(io::Error::other(e)),
        };
        let Some(path) = entry.name().ok().map(|n| n.trim_start_matches('/').to_string()) else {
            continue;
        };
        let Some(rel) = normalize(&path)
            .as_deref()
            .and_then(|p| pick.rel(p))
            .map(str::to_string)
        else {
            if normalize(&path).is_none() && pick.wanted.is_empty() {
                w.note(format!("{path}: a name that leads outside"));
            }
            continue;
        };
        let meta = (entry.size(), from_zip_time(entry.last_modified()));
        let what = if entry.is_dir() {
            What::Dir
        } else if entry.is_symlink() {
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            What::Link(target)
        } else {
            What::File {
                mode: entry.unix_mode(),
            }
        };
        let shown = file.join(&path);
        let done = put(w, &shown, dest, &rel, what, meta, &mut entry);
        noted(w, &rel, done)?;
    }
    Ok(())
}

fn extract_tar(w: &mut Worker, file: &Path, codec: Codec, pick: &Pick, dest: &Path) -> io::Result<()> {
    let mut tar = tar::Archive::new(decoder(File::open(file)?, codec)?);
    for entry in tar.entries()? {
        if w.cancelled() {
            return Err(interrupted());
        }
        let mut entry = entry?;
        let raw = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let Some(path) = normalize(&raw) else {
            if pick.wanted.is_empty() {
                w.note(format!("{raw}: a name that leads outside"));
            }
            continue;
        };
        let Some(rel) = pick.rel(&path).map(str::to_string) else {
            continue;
        };
        let h = entry.header();
        let kind = h.entry_type();
        let meta = (h.size().unwrap_or(0), h.mtime().map_or(0, |t| t as i64));
        let mode = h.mode().ok();
        let what = if kind.is_dir() {
            What::Dir
        } else if kind.is_symlink() {
            match entry.link_name_bytes() {
                Some(t) => What::Link(String::from_utf8_lossy(&t).into_owned()),
                None => continue,
            }
        } else if kind.is_hard_link() {
            // A second name of a file taken out before: a copy of it.
            let target = entry
                .link_name_bytes()
                .and_then(|t| normalize(&String::from_utf8_lossy(&t)))
                .and_then(|t| pick.rel(&t).and_then(normalize))
                .map(|t| dest.join(t));
            let done = match target {
                Some(t) if t.symlink_metadata().is_ok_and(|m| m.is_file()) => {
                    File::open(&t).and_then(|mut src| {
                        put(
                            w,
                            &file.join(&path),
                            dest,
                            &rel,
                            What::File { mode },
                            meta,
                            &mut src,
                        )
                    })
                }
                _ => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "a hard link to a file not taken out",
                )),
            };
            noted(w, &rel, done)?;
            continue;
        } else if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
            What::File { mode }
        } else {
            continue;
        };
        let done = put(w, &file.join(&path), dest, &rel, what, meta, &mut entry);
        noted(w, &rel, done)?;
    }
    Ok(())
}

/// 7z and RAR: the program writes into a folder of its own next to the target, and
/// the entries are moved from there (asking about names taken, as moving does).
fn extract_tool(
    w: &mut Worker,
    file: &Path,
    format: Format,
    tools: &Tools,
    pick: &Pick,
    dest: &Path,
) -> io::Result<()> {
    let stage = dest.join(format!(".amber-extract-{}", std::process::id()));
    if stage.symlink_metadata().is_ok() {
        std::fs::remove_dir_all(&stage)?;
    }
    std::fs::create_dir(&stage)?;
    let done = (|| {
        let mut cmd = match (format, &tools.unrar, &tools.sevenzip) {
            (Format::Rar, Some(unrar), _) => {
                let mut c = Command::new(unrar);
                c.args(["x", "-p-", "-o-", "-idq", "-y", "--"]).arg(file);
                for name in &pick.wanted {
                    c.arg(name).arg(format!("{name}/*"));
                }
                c.arg(format!("{}/", stage.display()));
                c
            }
            (_, _, Some(sevenzip)) => {
                let mut c = Command::new(sevenzip);
                c.args(["x", "-y", "-bso0", "-bsp0", "-bd"])
                    .arg(format!("-o{}", stage.display()))
                    .arg("--")
                    .arg(file)
                    .args(&pick.wanted);
                c
            }
            _ => return Err(io::Error::new(io::ErrorKind::NotFound, "7z")),
        };
        w.progress.name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        run(w, &mut cmd)?;
        let from = stage.join(&pick.base);
        let tops: Vec<String> = if pick.wanted.is_empty() {
            std::fs::read_dir(&from)?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        } else {
            pick.wanted
                .iter()
                .filter_map(|n| pick.rel(n).map(str::to_string))
                .collect()
        };
        for name in tops {
            let src = from.join(&name);
            if src.symlink_metadata().is_err() {
                continue;
            }
            let done = w.move_item(&src, &dest.join(&name));
            noted(w, &name, done)?;
            w.progress.items_done += 1;
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&stage);
    done
}

/// The names `items` get in an archive: from their common folder down.
fn names(items: &[PathBuf]) -> (PathBuf, Vec<String>) {
    let base = items
        .first()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let names = items
        .iter()
        .map(|p| match p.strip_prefix(&base) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_string_lossy().into_owned(),
            _ => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
        .collect();
    (base, names)
}

/// A file written next to `out` and renamed to it when whole.
fn part_of(out: &Path) -> PathBuf {
    let name = out.file_name().unwrap_or_default().to_string_lossy();
    out.with_file_name(format!(".{name}.amber-part"))
}

/// Pack `items` into the new archive `out` (made whole beside it, then renamed).
pub fn pack(w: &mut Worker, items: &[PathBuf], out: &Path, format: Format, tools: &Tools) {
    let part = part_of(out);
    let mut total = 0;
    for item in items {
        total += crate::ops::tree_size(item, &AtomicBool::new(false));
    }
    w.progress.bytes_total = total;
    let done = match format {
        Format::Zip => pack_zip(w, items, &part),
        Format::Tar(codec) => pack_tar(w, items, &part, codec),
        Format::SevenZip | Format::Rar => pack_tool(w, items, &part, format, tools),
    }
    .and_then(|()| jantar_xdg::files::rename_new(&part, out));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        if e.kind() != io::ErrorKind::Interrupted {
            w.error(out, &e);
        }
    }
}

/// Files of a tree, parents before what they hold; links not followed.
fn walk(path: &Path, name: String, out: &mut Vec<(PathBuf, String, std::fs::Metadata)>) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    let dir = meta.is_dir();
    out.push((path.to_path_buf(), name.clone(), meta));
    if dir {
        let mut children: Vec<_> = std::fs::read_dir(path)?.flatten().collect();
        children.sort_by_key(|e| e.file_name());
        for c in children {
            walk(&c.path(), join(&name, &c.file_name().to_string_lossy()), out)?;
        }
    }
    Ok(())
}

/// A reader that counts into the progress and stops at a cancel.
struct Counted<'w, 'a, R> {
    inner: R,
    w: &'w mut Worker<'a>,
}

impl<R: Read> Read for Counted<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.w.cancelled() {
            return Err(interrupted());
        }
        let n = self.inner.read(buf)?;
        self.w.progress.bytes_done += n as u64;
        self.w.tick(false);
        Ok(n)
    }
}

fn zip_options(meta: &std::fs::Metadata) -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(meta.permissions().mode() & 0o777)
        .last_modified_time(to_zip_time(meta.modified().ok()))
        .large_file(meta.len() >= 0xFFFF_FFFF)
}

/// Add one file, folder or link from the disk to a ZIP being written.
fn zip_put<W: Write + io::Seek>(
    w: &mut Worker,
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    name: &str,
    meta: &std::fs::Metadata,
) -> io::Result<()> {
    let options = zip_options(meta);
    w.progress.name = name.to_string();
    if meta.is_dir() {
        zip.add_directory(format!("{name}/"), options)
            .map_err(io::Error::other)
    } else if meta.file_type().is_symlink() {
        let target = std::fs::read_link(path)?;
        zip.add_symlink(name, target.to_string_lossy(), options)
            .map_err(io::Error::other)
    } else if meta.is_file() {
        let mut src = File::open(path)?;
        zip.start_file(name, options).map_err(io::Error::other)?;
        io::copy(&mut Counted { inner: &mut src, w }, zip)?;
        w.progress.items_done += 1;
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "not a regular file or folder",
        ))
    }
}

fn pack_zip(w: &mut Worker, items: &[PathBuf], part: &Path) -> io::Result<()> {
    let (base, names) = names(items);
    let mut zip = zip::ZipWriter::new(BufWriter::new(File::create_new(part)?));
    for name in names {
        let mut tree = Vec::new();
        walk(&base.join(&name), name, &mut tree)?;
        for (path, name, meta) in tree {
            if w.cancelled() {
                return Err(interrupted());
            }
            let done = zip_put(w, &mut zip, &path, &name, &meta);
            noted(w, &name, done)?;
        }
    }
    zip.finish().map_err(io::Error::other)?.flush()
}

fn tar_into<W: Write>(w: &mut Worker, items: &[PathBuf], out: W) -> io::Result<W> {
    let (base, names) = names(items);
    let mut tar = tar::Builder::new(out);
    for name in names {
        let mut tree = Vec::new();
        walk(&base.join(&name), name, &mut tree)?;
        for (path, name, meta) in tree {
            if w.cancelled() {
                return Err(interrupted());
            }
            w.progress.name = name.clone();
            let mut h = tar::Header::new_gnu();
            h.set_metadata(&meta);
            let done = if meta.is_dir() {
                h.set_size(0);
                tar.append_data(&mut h, format!("{name}/"), io::empty())
            } else if meta.file_type().is_symlink() {
                h.set_size(0);
                std::fs::read_link(&path).and_then(|t| tar.append_link(&mut h, &name, t))
            } else if meta.is_file() {
                File::open(&path).and_then(|src| {
                    tar.append_data(
                        &mut h,
                        &name,
                        Counted {
                            inner: src,
                            w: &mut *w,
                        },
                    )?;
                    w.progress.items_done += 1;
                    Ok(())
                })
            } else {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "not a regular file or folder",
                ))
            };
            noted(w, &name, done)?;
        }
    }
    tar.into_inner()
}

fn pack_tar(w: &mut Worker, items: &[PathBuf], part: &Path, codec: Codec) -> io::Result<()> {
    let file = BufWriter::new(File::create_new(part)?);
    match codec {
        Codec::Plain => tar_into(w, items, file)?.flush(),
        Codec::Gz => {
            let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            tar_into(w, items, gz)?.finish()?.flush()
        }
        Codec::Bz2 => {
            let bz = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
            tar_into(w, items, bz)?.finish()?.flush()
        }
        Codec::Xz => {
            let xz = lzma_rust2::XzWriter::new(file, lzma_rust2::XzOptions::with_preset(6))?;
            tar_into(w, items, xz)?.finish()?.flush()
        }
        Codec::Zst => {
            // The zstd encoder reads its input itself: the tar goes to a file first.
            let plain = part.with_extension("amber-tar");
            let done = (|| {
                tar_into(w, items, BufWriter::new(File::create_new(&plain)?))?.flush()?;
                zst(BufReader::new(File::open(&plain)?), file)
            })();
            let _ = std::fs::remove_file(&plain);
            done
        }
    }
}

/// Compress with zstd. The encoder stops the program at an error of reading or
/// writing, so neither ever gives one: an error is kept and returned after.
fn zst(src: impl Read, out: impl Write) -> io::Result<()> {
    struct Src<R>(R, Option<io::Error>);
    impl<R: Read> Read for Src<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.1.is_some() {
                return Ok(0);
            }
            match self.0.read(buf) {
                Ok(n) => Ok(n),
                Err(e) => {
                    self.1 = Some(e);
                    Ok(0)
                }
            }
        }
    }
    struct Out<W>(W, Option<io::Error>);
    impl<W: Write> Write for Out<W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.1.is_none()
                && let Err(e) = self.0.write_all(buf)
            {
                self.1 = Some(e);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut src = Src(src, None);
    let mut out = Out(out, None);
    ruzstd::encoding::compress(&mut src, &mut out, ruzstd::encoding::CompressionLevel::Fastest);
    if let Some(e) = src.1.or(out.1) {
        return Err(e);
    }
    out.0.flush()
}

fn pack_tool(
    w: &mut Worker,
    items: &[PathBuf],
    part: &Path,
    format: Format,
    tools: &Tools,
) -> io::Result<()> {
    let (base, names) = names(items);
    let mut cmd = match (format, &tools.sevenzip, &tools.rar) {
        (Format::SevenZip, Some(sevenzip), _) => {
            let mut c = Command::new(sevenzip);
            c.args(["a", "-t7z", "-bso0", "-bsp0", "-bd", "--"]);
            c
        }
        (Format::Rar, _, Some(rar)) => {
            let mut c = Command::new(rar);
            c.args(["a", "-r", "-idq", "--"]);
            c
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no program for this archive",
            ));
        }
    };
    cmd.current_dir(&base).arg(part).args(&names);
    run(w, &mut cmd)
}

/// An inner name not taken: "name (2).ext", "name (3).ext"…
fn free_inner(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (dir, file) = name.rsplit_once('/').map_or(("", name), |(d, f)| (d, f));
    let ext = crate::panel::ext(file);
    let stem = if ext.is_empty() {
        file
    } else {
        &file[..file.len() - ext.len() - 1]
    };
    for n in 2.. {
        let candidate = if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        let candidate = join(dir, &candidate);
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

/// Change a ZIP: take out the entries at `remove` (with all inside them) and add
/// `add` from the disk into its folder `base`, asking about names taken (folders are
/// merged). The ZIP is written anew beside it and renamed over it when whole.
pub fn zip_update(w: &mut Worker, file: &Path, remove: &[String], add: &[PathBuf], base: &str) {
    let part = part_of(file);
    let done = zip_rewrite(w, file, &part, remove, add, base);
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        if e.kind() != io::ErrorKind::Interrupted {
            w.error(file, &e);
        }
    }
}

fn zip_rewrite(
    w: &mut Worker,
    file: &Path,
    part: &Path,
    remove: &[String],
    add: &[PathBuf],
    base: &str,
) -> io::Result<()> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(file)?)).map_err(io::Error::other)?;
    // Each entry: its path, and whether it stays.
    let mut have: Vec<(Option<String>, bool, (u64, i64))> = (0..zip.len())
        .map(|i| {
            let e = zip.by_index_raw(i).ok();
            let path = e
                .as_ref()
                .and_then(|e| e.name().ok().as_deref().and_then(normalize));
            let meta = e.map_or((0, 0), |e| (e.size(), from_zip_time(e.last_modified())));
            let keep = !path.as_ref().is_some_and(|p| remove.iter().any(|r| under(p, r)));
            (path, keep, meta)
        })
        .collect();
    // What is added, after the questions.
    let mut plan = Vec::new();
    let mut total = 0;
    let (from_base, names) = names(add);
    for name in names {
        let mut tree = Vec::new();
        walk(&from_base.join(&name), name, &mut tree)?;
        // A renamed folder renames what it holds.
        let mut renamed: Vec<(String, String)> = Vec::new();
        for (path, name, meta) in tree {
            if w.cancelled() {
                return Err(interrupted());
            }
            let mut inner = join(base, &name);
            // What a skipped item holds is skipped too (only that: `under` takes "" for all).
            let skipped = renamed
                .iter()
                .any(|(from, to)| to.is_empty() && under(&inner, from));
            if skipped {
                continue;
            }
            if let Some((from, to)) = renamed
                .iter()
                .find(|(from, to)| !to.is_empty() && under(&inner, from))
            {
                inner = format!("{to}{}", &inner[from.len()..]);
            }
            let taken = |p: &str, have: &[(Option<String>, bool, (u64, i64))]| {
                have.iter().any(|(q, keep, _)| *keep && q.as_deref() == Some(p))
            };
            let existing = have
                .iter()
                .position(|(q, keep, _)| *keep && q.as_deref().is_some_and(|q| q == inner));
            let existing_dir = have
                .iter()
                .any(|(q, keep, _)| *keep && q.as_deref().is_some_and(|q| q != inner && under(q, &inner)));
            if meta.is_dir() && (existing_dir || existing.is_some_and(|i| zip_is_dir(&mut zip, i))) {
                // Folders merge.
                continue;
            }
            if existing.is_some() || existing_dir {
                let shown_to = file.join(&inner);
                let old = existing.map(|i| have[i].2);
                match w.ask_about(&path, &shown_to, (None, old)) {
                    crate::ops::Answer::Cancel => return Err(interrupted()),
                    crate::ops::Answer::Skip => {
                        renamed.push((inner.clone(), String::new()));
                        continue;
                    }
                    crate::ops::Answer::Rename => {
                        let new = free_inner(&inner, |p| {
                            taken(p, &have)
                                || have
                                    .iter()
                                    .any(|(q, k, _)| *k && q.as_deref().is_some_and(|q| under(q, p)))
                        });
                        if meta.is_dir() {
                            renamed.push((inner.clone(), new.clone()));
                        }
                        inner = new;
                    }
                    crate::ops::Answer::Replace => {
                        for h in &mut have {
                            if h.0.as_deref().is_some_and(|q| under(q, &inner)) {
                                h.1 = false;
                            }
                        }
                    }
                }
            }
            if meta.is_file() {
                total += meta.len();
            }
            plan.push((path, inner, meta));
        }
    }
    // Skipped entries are not added.
    w.progress.bytes_total = total;
    w.progress.items_total = plan.len();
    let mut out = zip::ZipWriter::new(BufWriter::new(File::create_new(part)?));
    for (i, (_, keep, _)) in have.iter().enumerate() {
        if *keep {
            let entry = zip.by_index_raw(i).map_err(io::Error::other)?;
            out.raw_copy_file(entry).map_err(io::Error::other)?;
        }
    }
    for (path, inner, meta) in plan {
        if w.cancelled() {
            return Err(interrupted());
        }
        let done = zip_put(w, &mut out, &path, &inner, &meta);
        noted(w, &inner, done)?;
    }
    out.finish().map_err(io::Error::other)?.flush()?;
    if let Ok(meta) = file.metadata() {
        let _ = std::fs::set_permissions(part, meta.permissions());
    }
    std::fs::rename(part, file)
}

fn zip_is_dir<R: Read + io::Seek>(zip: &mut zip::ZipArchive<R>, i: usize) -> bool {
    zip.by_index_raw(i).is_ok_and(|e| e.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{self, Report};
    use std::sync::mpsc;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amber-arc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Run `work` as an operation, answering every conflict with `answer`.
    fn task(answer: ops::Answer, work: impl FnOnce(&mut Worker) + Send + 'static) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        let job = ops::start_task(ops::Kind::Extract, 1, move |r| tx.send(r).expect("send"), work);
        loop {
            match rx.recv().expect("report") {
                Report::Conflict { .. } => job.answer(answer, true),
                Report::Finished { errors } => return errors,
                _ => {}
            }
        }
    }

    fn tree(dir: &Path) {
        std::fs::create_dir_all(dir.join("d/sub")).expect("dirs");
        std::fs::write(dir.join("d/a.txt"), "a").expect("a");
        std::fs::write(dir.join("d/sub/b.txt"), "bb").expect("b");
        std::fs::write(dir.join("top.txt"), "top").expect("top");
        symlink("top.txt", dir.join("link")).expect("link");
    }

    fn paths(items: &[Item]) -> Vec<String> {
        let mut out: Vec<String> = items.iter().map(|i| i.path.clone()).collect();
        out.sort();
        out
    }

    #[test]
    fn formats_and_names() {
        assert_eq!(format_of("a.ZIP"), Some(Format::Zip));
        assert_eq!(format_of("x.tar.gz"), Some(Format::Tar(Codec::Gz)));
        assert_eq!(format_of("x.tzst"), Some(Format::Tar(Codec::Zst)));
        assert_eq!(format_of(".zip"), None);
        assert_eq!(format_of("x.gz"), None);
        assert_eq!(normalize("./a//b/"), Some("a/b".into()));
        assert_eq!(normalize("/etc/passwd"), Some("etc/passwd".into()));
        assert_eq!(normalize("a/../../b"), None);
        assert!(under("a/b", "a") && under("a", "a") && under("x", "") && !under("ab", "a"));
        assert_eq!(free_inner("d/x.txt", |p| p == "d/x (2).txt"), "d/x (3).txt");
        let pick = Pick {
            wanted: vec!["d/sub".into()],
            base: "d".into(),
        };
        assert_eq!(pick.rel("d/sub/b.txt"), Some("sub/b.txt"));
        assert_eq!(pick.rel("d/a.txt"), None);
    }

    #[test]
    fn parsing_the_programs() {
        let text = "Path = d\nSize = 0\nModified = 2026-12-19 16:46:58.35\nAttributes = D drwxrwxr-x\n\n\
                    Path = d/a.txt\nSize = 2\nAttributes = A -rw-rw-r--\n\nPath = l\nSize = 7\nAttributes = A lrwxrwxrwx\n";
        let items = parse_7z(text);
        assert_eq!(items.len(), 3);
        assert!(items[0].dir && !items[1].dir && items[2].link);
        assert_eq!(items[1].size, 2);
        assert!(items[0].mtime > 0);
        let text = "\nArchive: x.rar\n\n        Name: d\n        Type: Directory\n\n        Name: d/a.txt\n        \
                    Type: File\n        Size: 12\n       mtime: 2024-01-02 03:04:05,000000000\n";
        let items = parse_unrar(text);
        assert_eq!(items.len(), 2);
        assert!(items[0].dir && !items[1].dir);
        assert_eq!(items[1].size, 12);
        assert!(items[1].mtime > 0);
    }

    #[test]
    fn packing_listing_and_taking_out() {
        let dir = tmp("pack");
        tree(&dir.join("src"));
        let items = vec![dir.join("src/d"), dir.join("src/top.txt"), dir.join("src/link")];
        let tools = Tools::default();
        let never = AtomicBool::new(false);
        for name in ["t.zip", "t.tar", "t.tar.gz", "t.tar.bz2", "t.tar.xz", "t.tar.zst"] {
            let out = dir.join(name);
            let format = format_of(name).expect("format");
            let (i, o, t) = (items.clone(), out.clone(), tools.clone());
            let errors = task(ops::Answer::Cancel, move |w| pack(w, &i, &o, format, &t));
            assert!(errors.is_empty(), "{name}: {errors:?}");
            let listed = list(&out, format, &tools, &never).expect("list");
            assert_eq!(
                paths(&listed),
                ["d", "d/a.txt", "d/sub", "d/sub/b.txt", "link", "top.txt"],
                "{name}"
            );
            // Only "sub" out of "d", named from "d".
            let dest = dir.join(format!("out-{name}"));
            std::fs::create_dir(&dest).expect("dest");
            let pick = Pick {
                wanted: vec!["d/sub".into()],
                base: "d".into(),
            };
            let (f, d, t) = (out.clone(), dest.clone(), tools.clone());
            let errors = task(ops::Answer::Cancel, move |w| {
                extract(w, &f, format, &t, &pick, &d)
            });
            assert!(errors.is_empty(), "{name}: {errors:?}");
            assert_eq!(
                std::fs::read_to_string(dest.join("sub/b.txt")).expect("b"),
                "bb",
                "{name}"
            );
            assert!(!dest.join("a.txt").exists());
            // All of it; the link stays a link.
            let all = dir.join(format!("all-{name}"));
            std::fs::create_dir(&all).expect("all");
            let (f, d, t) = (out.clone(), all.clone(), tools.clone());
            let errors = task(ops::Answer::Cancel, move |w| {
                extract(w, &f, format, &t, &Pick::default(), &d)
            });
            assert!(errors.is_empty(), "{name}: {errors:?}");
            assert_eq!(
                std::fs::read_link(all.join("link")).expect("link"),
                Path::new("top.txt")
            );
            assert_eq!(std::fs::read_to_string(all.join("d/a.txt")).expect("a"), "a");
            // Again: every name is taken, skipped.
            let (f, d, t) = (out.clone(), all.clone(), tools.clone());
            let errors = task(ops::Answer::Skip, move |w| {
                extract(w, &f, format, &t, &Pick::default(), &d)
            });
            assert!(errors.is_empty(), "{name}: {errors:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_outside_the_target() {
        let dir = tmp("evil");
        // A tar with "../evil" and "/abs", and a link followed by a file through it.
        let out = dir.join("evil.tar");
        {
            let mut b = tar::Builder::new(File::create(&out).expect("tar"));
            let mut add = |name: &[u8], kind: tar::EntryType, link: Option<&str>, data: &[u8]| {
                let mut h = tar::Header::new_old();
                h.as_old_mut().name[..name.len()].copy_from_slice(name);
                h.set_entry_type(kind);
                h.set_size(data.len() as u64);
                h.set_mode(0o644);
                if let Some(l) = link {
                    h.set_link_name(l).expect("link name");
                }
                h.set_cksum();
                b.append(&h, data).expect("append");
            };
            add(b"../evil", tar::EntryType::Regular, None, b"x");
            add(b"/abs", tar::EntryType::Regular, None, b"y");
            add(b"up", tar::EntryType::Symlink, Some(".."), b"");
            add(b"up/through", tar::EntryType::Regular, None, b"z");
            b.finish().expect("finish");
        }
        let dest = dir.join("dest");
        std::fs::create_dir(&dest).expect("dest");
        let (f, d) = (out.clone(), dest.clone());
        let errors = task(ops::Answer::Cancel, move |w| {
            extract(
                w,
                &f,
                Format::Tar(Codec::Plain),
                &Tools::default(),
                &Pick::default(),
                &d,
            )
        });
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(!dir.join("evil").exists() && !dir.join("through").exists());
        assert_eq!(std::fs::read_to_string(dest.join("abs")).expect("abs"), "y");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changing_a_zip() {
        let dir = tmp("update");
        tree(&dir.join("src"));
        let out = dir.join("t.zip");
        let never = AtomicBool::new(false);
        let tools = Tools::default();
        let (i, o) = (vec![dir.join("src/d")], out.clone());
        task(ops::Answer::Cancel, move |w| {
            pack(w, &i, &o, Format::Zip, &Tools::default())
        });
        // Adding "top.txt" into "d", then again with "keep both".
        for answer in [ops::Answer::Cancel, ops::Answer::Rename] {
            let (o, i) = (out.clone(), vec![dir.join("src/top.txt")]);
            let errors = task(answer, move |w| zip_update(w, &o, &[], &i, "d"));
            assert!(errors.is_empty(), "{errors:?}");
        }
        // The folder "d" again: merged, only its files asked about (skipped).
        let (o, i) = (out.clone(), vec![dir.join("src/d")]);
        task(ops::Answer::Skip, move |w| zip_update(w, &o, &[], &i, ""));
        let listed = list(&out, Format::Zip, &tools, &never).expect("list");
        assert_eq!(
            paths(&listed),
            [
                "d",
                "d/a.txt",
                "d/sub",
                "d/sub/b.txt",
                "d/top (2).txt",
                "d/top.txt"
            ]
        );
        // Removing "d/sub" takes what it holds too.
        let o = out.clone();
        task(ops::Answer::Cancel, move |w| {
            zip_update(w, &o, &["d/sub".into()], &[], "")
        });
        let listed = list(&out, Format::Zip, &tools, &never).expect("list");
        assert_eq!(paths(&listed), ["d", "d/a.txt", "d/top (2).txt", "d/top.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seven_zip_when_installed() {
        let tools = Tools {
            sevenzip: jantar_config::AmberArchivers::default().sevenzip_path(),
            ..Tools::default()
        };
        if tools.sevenzip.is_none() {
            return;
        }
        let dir = tmp("7z");
        tree(&dir.join("src"));
        let out = dir.join("t.7z");
        let (i, o, t) = (
            vec![dir.join("src/d"), dir.join("src/top.txt")],
            out.clone(),
            tools.clone(),
        );
        let errors = task(ops::Answer::Cancel, move |w| {
            pack(w, &i, &o, Format::SevenZip, &t)
        });
        assert!(errors.is_empty(), "{errors:?}");
        let listed = list(&out, Format::SevenZip, &tools, &AtomicBool::new(false)).expect("list");
        assert_eq!(
            paths(&listed),
            ["d", "d/a.txt", "d/sub", "d/sub/b.txt", "top.txt"]
        );
        let dest = dir.join("dest");
        std::fs::create_dir(&dest).expect("dest");
        let pick = Pick {
            wanted: vec!["d/sub".into()],
            base: "d".into(),
        };
        let (f, d, t) = (out.clone(), dest.clone(), tools.clone());
        let errors = task(ops::Answer::Cancel, move |w| {
            extract(w, &f, Format::SevenZip, &t, &pick, &d)
        });
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(std::fs::read_to_string(dest.join("sub/b.txt")).expect("b"), "bb");
        assert!(
            std::fs::read_dir(&dest).expect("dest").count() == 1,
            "the stage is gone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
