//! The "Sets of programs" page: the sets of the live image's installer (`dist/sets`), for a
//! system that is installed already. Debian and Ubuntu only: the sets are packages of theirs.
//!
//! Installing runs `jantar-metapackage-installer install --log ID` through pkexec. It writes
//! what it does to a file, which this page follows, and locks another one meanwhile: the
//! window can be closed, and a new one shows how far it is. Removing opens a terminal: apt
//! lists there what would go, and asks.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use iced::widget::{button, column, container, image, progress_bar, row, rule, text};
use iced::{Element, Length as ILength, Task};
use jantar_config::{Color, Lang};
use jantar_xdg::icons::Icons;
use rustix::fs::{FlockOperation, flock};

use crate::tr::{Msg, tr};

const INSTALLER: &str = "jantar-metapackage-installer";
/// What gets the sets on a system without them.
const GET: &str = "sudo apt-get install jantar-metapackage-installer";
const ICON: u32 = 36;
/// Between two looks at the log while something is being installed.
const TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct Set {
    id: String,
    order: i64,
    name: String,
    description: String,
    packages: String,
    download: i64,
    disk: i64,
    installed: bool,
    icon: Option<image::Handle>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Vec<Set>),
    Reload,
    Install(String),
    Remove(String),
    Tick,
    /// Run in a terminal the command that gets the sets.
    Get,
}

/// Where the installation is.
#[derive(Debug, Clone, Default, PartialEq)]
enum Stage {
    /// The window for the administrator's password.
    #[default]
    Password,
    /// The lists of packages, the set's repositories.
    Preparing,
    Downloading,
    Installing,
}

/// The log of the installer, read as it grows.
#[derive(Debug, Default)]
struct Log {
    read: u64,
    /// A line without its end yet.
    rest: String,
    set: Option<String>,
    stage: Stage,
    /// 0 to 1.
    done: f32,
    /// How it ended: true = everything is installed.
    end: Option<bool>,
    /// The last complaint of the installer or of apt.
    error: Option<String>,
}

#[derive(Default)]
struct Running {
    /// None: started by an earlier window.
    child: Option<Child>,
    log: Log,
}

enum Outcome {
    Done,
    Failed(Option<String>),
    NoPkexec,
}

#[derive(Default)]
pub struct SetsPage {
    sets: Vec<Set>,
    loaded: bool,
    running: Option<Running>,
    outcome: Option<Outcome>,
}

fn sets_dir() -> PathBuf {
    std::env::var_os("JANTAR_SETS_DIR").map_or_else(|| "/usr/share/jantar/sets".into(), PathBuf::from)
}

fn state_file(name: &str) -> PathBuf {
    let dir = std::env::var_os("JANTAR_SETS_STATE");
    dir.map_or_else(|| "/var/lib/jantar-metapackage-installer".into(), PathBuf::from)
        .join(name)
}

/// The sets are for this system: it has them, or its package manager could get them.
pub fn supported() -> bool {
    sets_dir().is_dir() || Path::new("/usr/bin/apt-get").exists()
}

/// One-colour icons in `color`, all of one kind: Adwaita, the default theme, has no colour
/// ones. None: not in the theme; the set goes without.
fn set_icon(icons: &mut Icons, name: &str, color: Color) -> Option<image::Handle> {
    // Not every theme has these two under the usual names.
    let other = match name {
        "applications-office" => "x-office-document-symbolic",
        "applications-development" => "utilities-terminal-symbolic",
        _ => "",
    };
    let path = icons
        .lookup(&format!("{name}-symbolic"), ICON, 2)
        .or_else(|| icons.lookup(other, ICON, 2))?;
    let pixmap = jantar_xdg::icons::render(&path, ICON * 2)?;
    let pixels: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| [color.r, color.g, color.b, p.alpha()])
        .collect();
    Some(image::Handle::from_rgba(pixmap.width(), pixmap.height(), pixels))
}

fn load(lang: Lang, accent: Color) -> Vec<Set> {
    let installed = installed_sets();
    let mut icons = Icons::new();
    let mut sets: Vec<Set> = std::fs::read_dir(sets_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let id = path.file_stem()?.to_str()?.to_owned();
            if path.extension()? != "toml" || !valid(&id) {
                return None;
            }
            let table = std::fs::read_to_string(&path).ok()?.parse::<toml::Table>().ok()?;
            let mut set = read_set(&id, &table, lang)?;
            set.installed = installed.contains(&id);
            set.icon = table
                .get("icon")
                .and_then(|i| i.as_str())
                .and_then(|name| set_icon(&mut icons, name, accent));
            Some(set)
        })
        .collect();
    sets.sort_by(|a, b| (a.order, &a.id).cmp(&(b.order, &b.id)));
    sets
}

/// As the script insists: nothing else is given to it.
fn valid(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn read_set(id: &str, table: &toml::Table, lang: Lang) -> Option<Set> {
    let words = |key: &str| {
        let texts = table.get(key)?.as_table()?;
        let own = texts.get(lang_code(lang)).or_else(|| texts.get("en"))?;
        own.as_str().map(str::to_owned)
    };
    let number = |key: &str| table.get(key).and_then(|v| v.as_integer()).unwrap_or(0);
    let packages: Vec<&str> = table
        .get("packages")?
        .as_array()?
        .iter()
        .filter_map(|p| p.as_str())
        .collect();
    Some(Set {
        id: id.to_owned(),
        order: number("order"),
        name: words("name")?,
        description: words("description")?,
        packages: packages.join(", "),
        download: number("download"),
        disk: number("disk"),
        installed: false,
        icon: None,
    })
}

fn lang_code(lang: Lang) -> &'static str {
    match lang {
        Lang::Pl => "pl",
        Lang::En => "en",
        Lang::De => "de",
        Lang::Es => "es",
        Lang::Lt => "lt",
        Lang::Lv => "lv",
        Lang::Et => "et",
        Lang::Nb => "nb",
        Lang::Fr => "fr",
    }
}

fn installed_sets() -> HashSet<String> {
    let out = Command::new("dpkg-query")
        .args([
            "-W",
            "-f",
            "${Package} ${db:Status-Status}\\n",
            "jantar-metapackage-*",
        ])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    text.unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("jantar-metapackage-")?.strip_suffix(" installed"))
        .map(str::to_owned)
        .collect()
}

/// The installer holds its lock.
fn is_running() -> bool {
    File::open(state_file("lock"))
        .is_ok_and(|f| flock(&f, FlockOperation::NonBlockingLockShared) == Err(rustix::io::Errno::WOULDBLOCK))
}

fn in_terminal(args: &[&str]) {
    let child = Command::new("jantar-term")
        .arg("-e")
        .args(args)
        .stdin(Stdio::null())
        .spawn();
    match child {
        // Waited for in the background, not to leave a zombie.
        Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
        Err(e) => eprintln!("jantar-settings: jantar-term: {e}"),
    }
}

impl Log {
    /// Read what was added to the file.
    fn follow(&mut self, path: &Path) {
        let Ok(mut file) = File::open(path) else { return };
        // Shorter than what was read: another installation began.
        if file.metadata().is_ok_and(|m| m.len() < self.read) {
            *self = Self::default();
        }
        let mut new = Vec::new();
        let start = file.seek(SeekFrom::Start(self.read));
        if start.is_err() || file.read_to_end(&mut new).is_err() {
            return;
        }
        self.read += new.len() as u64;
        self.rest.push_str(&String::from_utf8_lossy(&new));
        while let Some(end) = self.rest.find('\n') {
            let line: String = self.rest.drain(..=end).collect();
            self.line(line.trim_end());
        }
    }

    fn line(&mut self, line: &str) {
        if self.stage == Stage::Password {
            self.stage = Stage::Preparing;
        }
        if let Some(set) = line.strip_prefix("== jantar-metapackage-") {
            self.set = Some(set.to_owned());
        } else if line == "== done" {
            self.end = Some(true);
        } else if line.starts_with("== failed:") {
            self.end = Some(false);
        } else if let Some(said) = line
            .strip_prefix("jantar-metapackage-installer: ")
            .or_else(|| line.strip_prefix("E: "))
        {
            // "not installed: ID" at the end only repeats which set it was.
            if self.error.is_none() || !said.starts_with("not installed:") {
                self.error = Some(said.to_owned());
            }
        } else if self.set.is_some() {
            // apt's status lines: kind:item:percent:text. The lists come before the set.
            let part = |rest: &str| rest.split(':').nth(1).and_then(|p| p.parse::<f32>().ok());
            if let Some(p) = line.strip_prefix("dlstatus:").and_then(part) {
                (self.stage, self.done) = (Stage::Downloading, p / 200.0);
            } else if let Some(p) = line.strip_prefix("pmstatus:").and_then(part) {
                (self.stage, self.done) = (Stage::Installing, 0.5 + p / 200.0);
            }
        }
    }
}

impl SetsPage {
    pub fn load(&self, lang: Lang, accent: Color) -> Task<Message> {
        Task::perform(async move { load(lang, accent) }, Message::Loaded)
    }

    fn tick() -> Task<Message> {
        Task::perform(async { std::thread::sleep(TICK) }, |()| Message::Tick)
    }

    pub fn update(&mut self, m: Message, lang: Lang, accent: Color) -> Task<Message> {
        match m {
            Message::Loaded(sets) => {
                self.sets = sets;
                self.loaded = true;
                // Started by a window that is closed now.
                if self.running.is_none() && is_running() {
                    self.running = Some(Running::default());
                    return Self::tick();
                }
            }
            Message::Reload => return self.load(lang, accent),
            Message::Install(id) => {
                if self.running.is_some() || !valid(&id) {
                    return Task::none();
                }
                self.outcome = None;
                let child = Command::new("pkexec")
                    .arg(program())
                    .args(["install", "--log", &id])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .spawn();
                match child {
                    Ok(child) => {
                        self.running = Some(Running {
                            child: Some(child),
                            log: Log::default(),
                        });
                        return Self::tick();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        self.outcome = Some(Outcome::NoPkexec);
                    }
                    Err(e) => self.outcome = Some(Outcome::Failed(Some(format!("pkexec: {e}")))),
                }
            }
            Message::Tick => return self.look(lang, accent),
            Message::Remove(id) => {
                if valid(&id) {
                    let command = format!("sudo {INSTALLER} remove {id}; printf '\\n[Enter] '; read -r _");
                    in_terminal(&["sh", "-c", &command]);
                }
            }
            Message::Get => in_terminal(&["sh", "-c", &format!("{GET}; printf '\\n[Enter] '; read -r _")]),
        }
        Task::none()
    }

    /// How far the installation is.
    fn look(&mut self, lang: Lang, accent: Color) -> Task<Message> {
        let Some(running) = &mut self.running else {
            return Task::none();
        };
        let locked = is_running();
        let ended = match &mut running.child {
            Some(child) => match child.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some(status.code()),
                Err(_) => Some(None),
            },
            None => (!locked).then_some(None),
        };
        // The log is an earlier installation's until this one holds the lock.
        if locked
            || ended == Some(Some(0))
            || (ended.is_some() && running.log.read > 0)
            || running.child.is_none()
        {
            running.log.follow(&state_file("log"));
        }
        let Some(code) = ended else {
            return Self::tick();
        };
        let log = std::mem::take(&mut running.log);
        self.running = None;
        self.outcome = match code {
            // The password window was closed.
            Some(126) if log.read == 0 => None,
            Some(0) => Some(Outcome::Done),
            None if log.end == Some(true) => Some(Outcome::Done),
            _ => Some(Outcome::Failed(log.error)),
        };
        self.load(lang, accent)
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let small = |words: String| text(words).size(12).style(text::secondary);
        let mut page = column![
            row![
                text(t(Msg::Sets)).size(22).width(ILength::Fill),
                button(text(t(Msg::Refresh)))
                    .style(button::secondary)
                    .on_press_maybe(self.running.is_none().then_some(Message::Reload)),
            ]
            .align_y(iced::Center),
            rule::horizontal(1),
        ]
        .spacing(16);
        if self.loaded && self.sets.is_empty() {
            return page
                .push(text(t(Msg::SetsGet)))
                .push(text(GET).size(13).font(iced::Font::MONOSPACE))
                .push(button(text(t(Msg::Install))).on_press(Message::Get))
                .into();
        }
        page = page.push(small(t(Msg::SetsHelp).into()));
        page = match &self.outcome {
            Some(Outcome::Done) => page.push(text(t(Msg::SetsDone)).style(text::success)),
            Some(Outcome::NoPkexec) => page.push(text(t(Msg::TimeNoPkexec)).style(text::danger)),
            Some(Outcome::Failed(why)) => {
                let why = why.as_ref().map(|w| text(w.clone()).size(13));
                page.push(
                    column![text(t(Msg::SetsFailed)).style(text::danger)]
                        .push(why)
                        .spacing(4),
                )
            }
            None => page,
        };
        if let Some(r) = &self.running {
            page = page.push(self.progress(&r.log, lang));
        }
        for set in &self.sets {
            page = page.push(self.card(set, lang));
        }
        page.into()
    }

    fn progress<'a>(&self, log: &Log, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let name = log
            .set
            .as_ref()
            .and_then(|id| self.sets.iter().find(|s| s.id == *id))
            .map_or(String::new(), |s| format!("{}: ", s.name));
        let stage = match log.stage {
            Stage::Password => Msg::SetsPassword,
            Stage::Preparing => Msg::SetsPreparing,
            Stage::Downloading => Msg::SetsDownloading,
            Stage::Installing => Msg::Installing,
        };
        let mut words = column![text(format!("{name}{}", t(stage)))].spacing(8);
        if log.stage != Stage::Password {
            words = words
                .push(progress_bar(0.0..=1.0, log.done).girth(8))
                .push(text(t(Msg::SetsGoesOn)).size(12).style(text::secondary));
        }
        words.into()
    }

    fn card<'a>(&'a self, set: &'a Set, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let small = |words: String| text(words).size(12).style(text::secondary);
        let icon: Element<'a, Message> = match &set.icon {
            Some(handle) => image(handle.clone()).width(ICON).height(ICON).into(),
            None => container(text("")).width(ICON).height(ICON).into(),
        };
        let free = self.running.is_none();
        let act: Element<'a, Message> = if set.installed {
            button(text(t(Msg::Remove)))
                .style(button::secondary)
                .on_press_maybe(free.then(|| Message::Remove(set.id.clone())))
                .into()
        } else {
            button(text(t(Msg::Install)))
                .on_press_maybe(free.then(|| Message::Install(set.id.clone())))
                .into()
        };
        let state = if set.installed {
            text(t(Msg::SetsInstalled)).size(12).style(text::success)
        } else {
            let needs = t(Msg::SetsNeeds)
                .replacen("{}", &megabytes(set.download, lang), 1)
                .replacen("{}", &megabytes(set.disk, lang), 1);
            small(needs)
        };
        let words = column![
            text(&set.name),
            text(&set.description).size(13),
            small(set.packages.clone()),
            state,
        ]
        .spacing(4)
        .width(ILength::Fill);
        container(row![icon, words, act].spacing(12).align_y(iced::Center))
            .padding(12)
            .width(ILength::Fill)
            .style(container::bordered_box)
            .into()
    }
}

/// `840 MB`, `3.2 GB` (a comma where the language has one).
fn megabytes(mb: i64, lang: Lang) -> String {
    if mb < 1000 {
        return format!("{mb} MB");
    }
    let gb = format!("{:.1} GB", mb as f64 / 1000.0);
    if lang == Lang::En {
        gb
    } else {
        gb.replace('.', ",")
    }
}

/// The installer by its full path: polkit's question is tied to it.
fn program() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join(INSTALLER))
        .find(|p| p.is_file())
        .unwrap_or_else(|| Path::new("/usr/bin").join(INSTALLER))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_sets_are_read() {
        for (id, file) in [
            ("office", include_str!("../../../dist/sets/office.toml")),
            ("games", include_str!("../../../dist/sets/games.toml")),
            ("multimedia", include_str!("../../../dist/sets/multimedia.toml")),
            ("dev", include_str!("../../../dist/sets/dev.toml")),
            ("security", include_str!("../../../dist/sets/security.toml")),
        ] {
            let table = file.parse::<toml::Table>().expect("toml");
            for lang in [Lang::Pl, Lang::En, Lang::Fr] {
                let set = read_set(id, &table, lang).expect("a set");
                assert!(set.order > 0 && set.disk > set.download && !set.packages.is_empty());
            }
        }
        let office = include_str!("../../../dist/sets/office.toml");
        let set = read_set("office", &office.parse().expect("toml"), Lang::Pl).expect("a set");
        assert_eq!(set.name, "Biuro");
    }

    #[test]
    fn the_log_tells_how_far_it_is() {
        let file = std::env::temp_dir().join(format!("jantar-sets-log-{}", std::process::id()));
        let mut log = Log::default();
        std::fs::write(
            &file,
            "dlstatus:1:50.0:lists\nGet:1 http://x\n== jantar-metapackage-off",
        )
        .expect("write");
        log.follow(&file);
        assert_eq!((&log.stage, log.done), (&Stage::Preparing, 0.0));
        let text = std::fs::read_to_string(&file).expect("read");
        std::fs::write(
            &file,
            format!("{text}ice\ndlstatus:3:40.0:Retrieving file 3 of 9\n"),
        )
        .expect("write");
        log.follow(&file);
        assert_eq!(log.set.as_deref(), Some("office"));
        assert_eq!((&log.stage, log.done), (&Stage::Downloading, 0.2));
        log.line("pmstatus:gimp:50.0:Unpacking gimp");
        assert_eq!((&log.stage, log.done), (&Stage::Installing, 0.75));
        log.line("jantar-metapackage-installer: office, not installed: gimp");
        log.line("jantar-metapackage-installer: not installed: office");
        log.line("== failed: office");
        assert_eq!(log.end, Some(false));
        assert_eq!(log.error.as_deref(), Some("office, not installed: gimp"));
        // The next installation writes the file anew.
        std::fs::write(&file, "== done\n").expect("write");
        log.follow(&file);
        assert_eq!((log.end, log.error), (Some(true), None));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn names_and_sizes() {
        assert!(valid("office") && !valid("") && !valid("a;b") && !valid("--log"));
        assert_eq!(megabytes(840, Lang::Pl), "840 MB");
        assert_eq!(megabytes(3200, Lang::Pl), "3,2 GB");
        assert_eq!(megabytes(3200, Lang::En), "3.2 GB");
    }
}
