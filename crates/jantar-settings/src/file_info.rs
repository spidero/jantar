//! `jantar-settings --file PATH`: a small window with a file's properties (the desktop's
//! "Properties"), where the program that opens files of its type can be changed. The
//! choice goes to `~/.config/mimeapps.list`, read by xdg-open (the desktop opens files
//! with it) and by every other desktop.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use iced::widget::{button, checkbox, column, container, image, pick_list, row, rule, scrollable, text};
use iced::{Element, Length, Task};
use jantar_config::Lang;
use jantar_xdg::apps::{self, App};
use jantar_xdg::defaults;

use crate::tr::{Msg, tr};

/// Most entries counted in a folder (its size is then "at least").
const COUNT_LIMIT: u64 = 200_000;

/// A program in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    id: String,
    name: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    /// A folder counted: entries, bytes, whether the count stopped at the limit.
    Counted(u64, u64, bool),
    Pick(Choice),
    ShowAll(bool),
    SetDefault,
    Open,
    Close,
}

pub struct FileInfo {
    lang: Lang,
    path: PathBuf,
    name: String,
    mime: String,
    is_dir: bool,
    /// The link's target, for a symbolic link.
    link: Option<PathBuf>,
    size: Option<u64>,
    /// A folder's entries and bytes, once counted.
    contents: Option<(u64, u64, bool)>,
    modified: String,
    perms: String,
    icon: Option<image::Handle>,
    apps: Vec<App>,
    /// The programs that say they open this type.
    fitting: Vec<Choice>,
    show_all: bool,
    current: Option<Choice>,
    picked: Option<Choice>,
    note: Option<String>,
    error: Option<String>,
}

/// Run the window for `path`.
pub fn run(path: PathBuf, lang: Lang) -> ExitCode {
    let path = std::path::absolute(&path).unwrap_or(path);
    if std::fs::symlink_metadata(&path).is_err() {
        eprintln!(
            "jantar-settings: {}",
            tr(lang, Msg::FileMissing).replace("{}", &path.display().to_string())
        );
        return ExitCode::FAILURE;
    }
    // The larger text of the accessibility page.
    let scale = jantar_config::default_path()
        .and_then(|p| jantar_config::load(&p).ok())
        .map_or(1.0, |l| l.config.accessibility.text_scale.get() as f32 / 100.0);
    let window = iced::window::Settings {
        size: iced::Size::new(540.0, 560.0),
        min_size: Some(iced::Size::new(420.0, 380.0)),
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "jantar-file-info".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = iced::application(
        move || FileInfo::boot(path.clone(), lang),
        FileInfo::update,
        FileInfo::view,
    )
    .title(FileInfo::title)
    .scale_factor(move |_| scale)
    .window(window)
    .run();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-settings: {e}");
            ExitCode::FAILURE
        }
    }
}

impl FileInfo {
    fn boot(path: PathBuf, lang: Lang) -> (Self, Task<Message>) {
        let meta = std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path));
        let link = std::fs::read_link(&path).ok();
        let is_dir = meta.as_ref().is_ok_and(std::fs::Metadata::is_dir);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let db = jantar_xdg::mime::MimeDb::load();
        let mime = if is_dir {
            "inode/directory".to_string()
        } else {
            // Only a regular file is read (a FIFO's reading would wait for a writer).
            let regular = meta.as_ref().is_ok_and(std::fs::Metadata::is_file);
            db.for_name(&name).map(str::to_owned).unwrap_or_else(|| {
                if regular {
                    plain_or_binary(&path)
                } else {
                    "inode/x-special"
                }
                .to_owned()
            })
        };
        let icon = icon(&db, &path, &mime);
        let modified = meta
            .as_ref()
            .ok()
            .and_then(|m| m.modified().ok())
            .map(when)
            .unwrap_or_default();
        let perms = meta
            .as_ref()
            .map(|m| perms_text(m.permissions().mode(), m.uid()))
            .unwrap_or_default();
        let size = meta
            .as_ref()
            .ok()
            .filter(|m| !m.is_dir())
            .map(std::fs::Metadata::len);
        let lang_code = std::env::var("LANG").unwrap_or_default();
        let apps = apps::scan(&lang_code);
        let fitting = fitting(&apps, &mime);
        let dirs = apps::dirs();
        let installed =
            |id: &str| apps.iter().any(|a| a.id == id) || dirs.iter().any(|d| d.join(id).is_file());
        let current = defaults::opener_for(&mime, installed).map(|id| choice_for(&apps, &id));
        let info = Self {
            lang,
            name,
            is_dir,
            link,
            size,
            contents: None,
            modified,
            perms,
            icon,
            show_all: fitting.is_empty(),
            fitting,
            picked: current.clone(),
            current,
            apps,
            mime,
            note: None,
            error: None,
            path: path.clone(),
        };
        let task = if is_dir {
            Task::perform(async move { count(&path) }, |(n, bytes, more)| {
                Message::Counted(n, bytes, more)
            })
        } else {
            Task::none()
        };
        (info, task)
    }

    fn title(&self) -> String {
        format!("{} — {}", tr(self.lang, Msg::FileProps), self.name)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Counted(n, bytes, more) => self.contents = Some((n, bytes, more)),
            Message::Pick(c) => {
                self.picked = Some(c);
                self.note = None;
            }
            Message::ShowAll(on) => self.show_all = on,
            Message::SetDefault => {
                let Some(c) = self.picked.clone() else {
                    return Task::none();
                };
                match defaults::set_default(&[&self.mime], &c.id) {
                    Ok(()) => {
                        self.error = None;
                        self.note = Some(
                            tr(self.lang, Msg::FileDefaultSet)
                                .replace("{type}", &self.kind())
                                .replace("{app}", &c.name),
                        );
                        self.current = Some(c);
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
            Message::Open => match self.open() {
                Ok(()) => return iced::exit(),
                Err(e) => self.error = Some(e),
            },
            Message::Close => return iced::exit(),
        }
        Task::none()
    }

    /// Open the file with the picked program.
    fn open(&self) -> Result<(), String> {
        let Some(c) = self.picked.as_ref() else {
            return Ok(());
        };
        let app = self
            .apps
            .iter()
            .find(|a| a.id == c.id)
            .cloned()
            .or_else(|| apps::by_id(&c.id, &std::env::var("LANG").unwrap_or_default()))
            .ok_or_else(|| c.id.clone())?;
        let cmd = app
            .entry
            .command_with(&app.file, &[self.path.as_path()])
            .and_then(|cmd| jantar_xdg::terminal::command_for(cmd, app.entry.terminal))
            .ok_or_else(|| format!("{}: Exec", c.id))?;
        let (program, args) = cmd.split_first().ok_or_else(|| format!("{}: Exec", c.id))?;
        std::process::Command::new(program)
            .args(args)
            .current_dir(self.path.parent().unwrap_or(Path::new("/")))
            .spawn()
            .map(drop)
            .map_err(|e| format!("{program}: {e}"))
    }

    /// The type as people know it: the extension, else the MIME type.
    fn kind(&self) -> String {
        match self.name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && !self.is_dir => {
                format!(".{}", ext.to_lowercase())
            }
            _ => self.mime.clone(),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let lang = self.lang;
        let t = |m| tr(lang, m);
        let line = |label: Msg, value: String| {
            row![
                text(t(label)).width(130).style(text::secondary),
                text(value).width(Length::Fill),
            ]
            .spacing(12)
        };
        let head = row![
            match &self.icon {
                Some(h) => Element::from(image(h.clone()).width(48).height(48)),
                None => Element::from(text("")),
            },
            text(self.name.clone()).size(20).width(Length::Fill),
        ]
        .spacing(14)
        .align_y(iced::Center);
        let mut facts = column![line(Msg::FileType, format!("{} ({})", self.kind(), self.mime))].spacing(8);
        if let Some(target) = &self.link {
            facts = facts.push(line(Msg::FileLinkTo, target.display().to_string()));
        }
        facts = facts.push(line(
            Msg::FileWhere,
            self.path
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        ));
        if let Some(size) = self.size {
            facts = facts.push(line(Msg::FileSize, size_text(size)));
        } else if self.is_dir {
            let value = match self.contents {
                None => t(Msg::FileCounting).to_string(),
                Some((n, bytes, more)) => {
                    let s = t(Msg::FileItems)
                        .replace("{n}", &n.to_string())
                        .replace("{size}", &size_text(bytes));
                    if more { format!("≥ {s}") } else { s }
                }
            };
            facts = facts.push(line(Msg::FileContents, value));
        }
        if !self.modified.is_empty() {
            facts = facts.push(line(Msg::FileModified, self.modified.clone()));
        }
        if !self.perms.is_empty() {
            facts = facts.push(line(Msg::FilePerms, self.perms.clone()));
        }

        let mut choices = if self.show_all {
            let mut all: Vec<Choice> = self
                .apps
                .iter()
                .filter(|a| !a.entry.hidden && !a.entry.exec.is_empty())
                .map(|a| Choice {
                    id: a.id.clone(),
                    name: a.entry.name.clone(),
                })
                .collect();
            all.sort_by_key(|c| c.name.to_lowercase());
            all
        } else {
            self.fitting.clone()
        };
        for c in [&self.current, &self.picked].into_iter().flatten() {
            if !choices.contains(c) {
                choices.insert(0, c.clone());
            }
        }
        let default_line = match &self.current {
            Some(c) => t(Msg::FileIsDefault)
                .replace("{type}", &self.kind())
                .replace("{app}", &c.name),
            None => t(Msg::FileNoDefault).to_string(),
        };
        let is_current = self.picked.is_some() && self.picked == self.current;
        let mut set = button(text(t(Msg::FileSetDefault)));
        if self.picked.is_some() && !is_current {
            set = set.on_press(Message::SetDefault);
        }
        let mut open = button(text(t(Msg::FileOpen)));
        if self.picked.is_some() {
            open = open.on_press(Message::Open);
        }
        let mut programs = column![
            text(t(Msg::FileOpenWith)).size(16),
            text(default_line).size(13).style(text::secondary),
            row![
                pick_list(choices, self.picked.clone(), Message::Pick)
                    .placeholder(t(Msg::FileNoDefault))
                    .width(Length::Fill),
                set,
            ]
            .spacing(10)
            .align_y(iced::Center),
            checkbox(self.show_all)
                .label(t(Msg::FileShowAll))
                .on_toggle(Message::ShowAll),
        ]
        .spacing(10);
        if let Some(n) = &self.note {
            programs = programs.push(text(n.clone()).style(text::success));
        }
        if let Some(e) = &self.error {
            programs = programs.push(text(e.clone()).style(text::danger));
        }
        let buttons = row![
            iced::widget::space::horizontal(),
            open,
            button(text(t(Msg::FileClose))).on_press(Message::Close),
        ]
        .spacing(10);
        let body = column![head, rule::horizontal(1), facts, rule::horizontal(1), programs].spacing(16);
        container(column![scrollable(body).spacing(10).height(Length::Fill), buttons].spacing(12))
            .padding(20)
            .into()
    }
}

/// The programs that open `mime` (or a type it is a kind of: `text/*`), by name.
fn fitting(all: &[App], mime: &str) -> Vec<Choice> {
    let group = mime
        .split('/')
        .next()
        .map(|g| format!("{g}/*"))
        .unwrap_or_default();
    let mut list: Vec<Choice> = all
        .iter()
        .filter(|a| a.entry.mime_types.iter().any(|t| t == mime || *t == group))
        .map(|a| Choice {
            id: a.id.clone(),
            name: a.entry.name.clone(),
        })
        .collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    list.dedup();
    list
}

fn choice_for(apps: &[App], id: &str) -> Choice {
    let name = apps
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.entry.name.clone())
        .or_else(|| apps::by_id(id, &std::env::var("LANG").unwrap_or_default()).map(|a| a.entry.name))
        .unwrap_or_else(|| id.trim_end_matches(".desktop").to_string());
    Choice {
        id: id.to_string(),
        name,
    }
}

/// A file no name tells: text when its start reads as UTF-8 without NULs.
fn plain_or_binary(path: &Path) -> &'static str {
    use std::io::Read;
    let mut buf = [0u8; 4096];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut buf))
        .unwrap_or(0);
    let head = &buf[..n];
    let text = !head.contains(&0)
        && match std::str::from_utf8(head) {
            Ok(_) => true,
            // A character cut at the end of the buffer.
            Err(e) => e.error_len().is_none(),
        };
    if text {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

fn icon(db: &jantar_xdg::mime::MimeDb, path: &Path, mime: &str) -> Option<image::Handle> {
    let mut names = if mime == "inode/directory" {
        vec!["folder".to_string()]
    } else {
        db.icon_names(path)
    };
    names.push("text-x-generic".into());
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut icons = jantar_xdg::icons::Icons::new();
    let file = icons.lookup_any(&refs, 48, 2)?;
    let pixmap = jantar_xdg::icons::render(&file, 96)?;
    // tiny-skia keeps premultiplied pixels; iced takes straight alpha.
    let pixels: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Some(image::Handle::from_rgba(pixmap.width(), pixmap.height(), pixels))
}

/// Entries and bytes below `dir` (links not followed), at most [`COUNT_LIMIT`] entries.
fn count(dir: &Path) -> (u64, u64, bool) {
    let mut stack = vec![dir.to_path_buf()];
    let (mut n, mut bytes) = (0u64, 0u64);
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            n += 1;
            if n > COUNT_LIMIT {
                return (n - 1, bytes, true);
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else {
                bytes += m.len();
            }
        }
    }
    (n, bytes, false)
}

/// "1.4 MB (1 412 345 B)".
fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit + 1 < UNITS.len() {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{bytes} B");
    }
    let short = if v >= 10.0 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        format!("{v:.1} {}", UNITS[unit])
    };
    format!("{short} ({} B)", grouped(bytes))
}

fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// "2026-12-21 15:04", local time.
fn when(t: std::time::SystemTime) -> String {
    jiff::Timestamp::try_from(t)
        .ok()
        .map(|ts| {
            jiff::tz::TimeZone::system()
                .to_datetime(ts)
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// "rw-r--r-- (644)", and the owner when it is not the user.
fn perms_text(mode: u32, uid: u32) -> String {
    let bits = mode & 0o777;
    let mut s = String::new();
    for shift in [6, 3, 0] {
        let b = (bits >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    let mine = own_uid() == uid;
    if mine {
        format!("{s} ({bits:o})")
    } else {
        format!("{s} ({bits:o}), uid {uid}")
    }
}

fn own_uid() -> u32 {
    std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1_412_345), "1.4 MB (1\u{202f}412\u{202f}345 B)");
        assert_eq!(perms_text(0o100644, own_uid()), "rw-r--r-- (644)");
        assert_eq!(
            perms_text(0o40755, u32::MAX - 1),
            format!("rwxr-xr-x (755), uid {}", u32::MAX - 1)
        );
    }

    #[test]
    fn programs_for_a_type() {
        let dir = std::env::temp_dir().join(format!("jantar-file-info-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for (id, mimes) in [
            ("viewer.desktop", "image/png;"),
            ("editor.desktop", "text/*;"),
            ("notes.desktop", "text/plain;"),
        ] {
            let text =
                format!("[Desktop Entry]\nType=Application\nName={id}\nExec=true %f\nMimeType={mimes}\n");
            std::fs::write(dir.join(id), text).expect("write");
        }
        let all = apps::scan_dirs(std::slice::from_ref(&dir), "C", &[]);
        let ids = |m| fitting(&all, m).into_iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids("text/plain"), ["editor.desktop", "notes.desktop"]);
        assert_eq!(ids("image/png"), ["viewer.desktop"]);
        assert!(ids("video/mp4").is_empty());
        let _ = std::fs::remove_dir_all(&dir);

        let file = std::env::temp_dir().join(format!("jantar-file-info-{}.bin", std::process::id()));
        std::fs::write(&file, b"hello\n").expect("write");
        assert_eq!(plain_or_binary(&file), "text/plain");
        std::fs::write(&file, b"\x7fELF\0\0").expect("write");
        assert_eq!(plain_or_binary(&file), "application/octet-stream");
        let _ = std::fs::remove_file(&file);
    }
}
