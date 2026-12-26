//! amber's Lua plugins: columns in the panels (as Total Commander's content plugins)
//! and views of files in the viewer (as its lister plugins).
//!
//! A plugin for amber has `places = ["amber"]` in its plugin.toml, the files it is for
//! (`match`: MIME types or name masks) and its `[[columns]]`. A column shows only when
//! `[amber] columns` names it (`"<plugin>.<column>"`, View > Columns), and a plugin runs
//! only while one of its columns is shown: without them amber starts no Lua at all.
//! A plugin with `preview = true` starts when F3 first opens one of its files and is
//! asked `preview(path, info)`: nil leaves the file to the viewer, else the lines to
//! show (a string, or a list of strings and `{ text = …, style = "head" }`; styles:
//! head, muted, code).
//! A plugin with `details = true` starts when the file under the cursor is one of its
//! files and is asked `details(path, info)`: the lines it adds to the sidebar's details,
//! a list of `{ "what", "text" }` pairs (nil or an empty list: nothing).
//!
//! Each running plugin has a thread of its own with a sandboxed engine (`jantar-lua`),
//! so the window never waits for one. The window asks for the rows it shows; the thread
//! calls `column(id, path, info)` for each and sends the texts back through the window's
//! event loop. Answers are kept by path and modification time.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use jantar_config::plugin_manifest::{Manifest, Place};
use jantar_config::{Config, Lang};
use jantar_lua::mlua::{self, Value};
use jantar_lua::{Done, Engine, Options};
use smithay_client_toolkit::reexports::calloop::channel::Sender;

use crate::ops::Report;
use crate::viewer::{Kind, Line};

/// Files asked for at once may wait for a busy plugin; more are dropped (asked again
/// at the next drawing).
const INBOX: usize = 16;
/// The longest text of a cell (characters).
const MAX_CELL: usize = 80;
/// Answers kept; past this the cache starts over.
const MAX_CACHED: usize = 20_000;
/// Lines of a plugin's view kept (the rest is dropped).
const MAX_PREVIEW_LINES: usize = 20_000;
/// Characters of a line of a plugin's view kept.
const MAX_PREVIEW_LINE: usize = 4000;
/// Lines a plugin adds to the details kept.
const MAX_DETAILS: usize = 30;
/// Files whose details are kept; past this the cache starts over.
const MAX_DETAILS_CACHED: usize = 200;
/// The most `jantar.unpack` gives back by default, and at most.
const UNPACK_DEFAULT: usize = 1 << 20;
const UNPACK_MAX: usize = 4 << 20;

/// Lines of the details: (what, the text).
type Rows = Vec<(String, String)>;

/// A column a plugin adds.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    /// `"<plugin>.<id>"`, as `[amber] columns` names it.
    pub key: String,
    pub plugin: String,
    pub id: String,
    /// Its head in the interface language.
    pub title: String,
    /// Width in characters.
    pub width: u32,
}

/// An installed plugin for amber.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub name: String,
    /// Its name for people (the manifest's title, else the plugin's name).
    pub title: String,
    script: PathBuf,
    matches: Vec<String>,
    pub columns: Vec<Column>,
    /// It shows its files in the viewer.
    pub preview: bool,
    /// It adds lines to the sidebar's details of its files.
    pub details: bool,
    /// Its settings: the manifest's defaults under `[plugins.<name>]`.
    settings: toml::Table,
}

impl Installed {
    /// Whether the plugin is for file `name` of MIME type `mime`.
    fn is_for(&self, name: &str, mime: Option<&str>) -> bool {
        self.matches.is_empty() || self.matches.iter().any(|m| matches(m, name, mime))
    }
}

/// One pattern of `match`: a MIME type (`image/png`, `image/*`) or a name mask (`*.md`).
fn matches(pattern: &str, name: &str, mime: Option<&str>) -> bool {
    if pattern.contains('/') {
        let Some(mime) = mime else { return false };
        match pattern.strip_suffix("/*") {
            Some(group) => mime.split('/').next() == Some(group),
            None => pattern.eq_ignore_ascii_case(mime),
        }
    } else {
        crate::panel::matches_masks(pattern, name)
    }
}

/// The installed plugins for amber, sorted by name.
pub fn installed(config: &Config, lang: Lang) -> Vec<Installed> {
    jantar_xdg::dirs::list_plugins()
        .into_iter()
        .filter_map(|name| {
            let script = jantar_xdg::dirs::find_plugin(&name)?;
            let file = jantar_xdg::dirs::plugin_manifest(&script)?;
            let manifest = match std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|text| Manifest::parse(&text))
            {
                Ok(m) => m,
                Err(e) => {
                    log::warn!("plugin {name}: {}: {e}", file.display());
                    return None;
                }
            };
            if !manifest.shows_on(Place::Amber) {
                return None;
            }
            let own = config
                .plugins
                .get(&name)
                .and_then(|v| v.as_table())
                .cloned()
                .unwrap_or_default();
            let title = manifest.title.get(lang);
            let columns = manifest
                .columns
                .iter()
                .map(|c| Column {
                    key: format!("{name}.{}", c.id),
                    plugin: name.clone(),
                    id: c.id.clone(),
                    title: match c.title.get(lang) {
                        "" => c.id.clone(),
                        t => t.to_owned(),
                    },
                    width: c.width,
                })
                .collect();
            Some(Installed {
                title: if title.is_empty() {
                    name.clone()
                } else {
                    title.to_owned()
                },
                settings: manifest.merged(&own),
                matches: manifest.matches.clone(),
                preview: manifest.preview,
                details: manifest.details,
                script,
                columns,
                name,
            })
        })
        .collect()
}

/// A file a column's text is asked for.
#[derive(Debug, Clone)]
pub struct Ask {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub mime: Option<String>,
    /// The plugin's columns shown (their ids).
    pub ids: Vec<String>,
}

/// What a plugin's thread tells the window.
#[derive(Debug)]
pub enum Answer {
    /// The texts of `path` (as of `mtime`) for the plugin's columns: (id, text; empty
    /// when the plugin had nothing to say).
    Cells {
        plugin: String,
        path: PathBuf,
        mtime: i64,
        cells: Vec<(String, String)>,
    },
    /// The plugin's view of `path`; none: the viewer shows the file as it is.
    Preview {
        plugin: String,
        path: PathBuf,
        lines: Option<Vec<Line>>,
    },
    /// The lines the plugin adds to the details of `path` (as of `mtime`): (what, text).
    Details {
        plugin: String,
        path: PathBuf,
        mtime: i64,
        rows: Vec<(String, String)>,
    },
    /// Lines a plugin added later through `more` (after a command it started ended).
    MoreDetails {
        plugin: String,
        path: PathBuf,
        mtime: i64,
        rows: Vec<(String, String)>,
    },
    /// The plugin was turned off (over a limit, or failing again and again).
    Off { plugin: String },
}

enum Msg {
    Ask(Vec<Ask>),
    Preview(Ask),
    Details(Ask),
    Ran(Done),
    Stop,
}

/// A plugin's thread, as the window sees it.
struct Running {
    inbox: mpsc::SyncSender<Msg>,
    stopped: Arc<AtomicBool>,
    /// What it was started with: a change restarts it.
    plugin: Installed,
    off: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.inbox.try_send(Msg::Stop);
    }
}

/// The plugins' columns of the window: which are shown, the running plugins and their
/// answers.
pub struct Plugins {
    lang: Lang,
    installed: Vec<Installed>,
    /// The columns shown, in `[amber] columns` order (installed ones only).
    shown: Vec<Column>,
    running: HashMap<String, Running>,
    /// Answers: (path, mtime) → (column key → text).
    cache: HashMap<(PathBuf, i64), HashMap<String, String>>,
    /// Asked and not answered yet: (plugin, path, mtime).
    pending: HashSet<(String, PathBuf, i64)>,
    /// The details plugins added: (path, mtime) → (plugin → its lines).
    details: HashMap<(PathBuf, i64), HashMap<String, Rows>>,
    /// Details asked for and not answered yet: (plugin, path, mtime).
    details_pending: HashSet<(String, PathBuf, i64)>,
    reports: Sender<Report>,
}

impl Plugins {
    pub fn new(reports: Sender<Report>, lang: Lang) -> Self {
        Self {
            lang,
            installed: Vec::new(),
            shown: Vec::new(),
            running: HashMap::new(),
            cache: HashMap::new(),
            pending: HashSet::new(),
            details: HashMap::new(),
            details_pending: HashSet::new(),
            reports,
        }
    }

    /// Read the installed plugins again and follow `[amber] columns`: start the plugins
    /// of the columns shown, stop the others.
    pub fn configure(&mut self, config: &Config) {
        self.installed = installed(config, self.lang);
        let all: Vec<&Column> = self.installed.iter().flat_map(|p| &p.columns).collect();
        self.shown = config
            .amber
            .columns
            .iter()
            .filter_map(|key| {
                let found = all.iter().find(|c| c.key == *key);
                if found.is_none() {
                    log::warn!("[amber] columns: no installed plugin has the column {key:?}");
                }
                found.map(|c| (*c).clone())
            })
            .collect();
        let wanted: Vec<&Installed> = self
            .installed
            .iter()
            .filter(|p| self.shown.iter().any(|c| c.plugin == p.name))
            .collect();
        // Plugins stopped or started again: their answers are forgotten, the others'
        // are kept.
        let mut changed: Vec<String> = Vec::new();
        let installed = &self.installed;
        self.running.retain(|name, r| {
            // A plugin whose script or settings changed starts again; one started for
            // the viewer stays while it is the same.
            let same = |p: &&Installed| p.name == *name && **p == r.plugin;
            let keep =
                wanted.iter().any(same) || installed.iter().any(|p| (p.preview || p.details) && same(&p));
            if !keep {
                changed.push(name.clone());
            }
            keep
        });
        for p in wanted {
            if !self.running.contains_key(&p.name) {
                let r = start(p, self.lang, self.reports.clone());
                self.running.insert(p.name.clone(), r);
                changed.push(p.name.clone());
            }
        }
        if !changed.is_empty() {
            let of_changed = |key: &str| {
                key.split_once('.')
                    .is_some_and(|(plugin, _)| changed.iter().any(|c| c == plugin))
            };
            for cells in self.cache.values_mut() {
                cells.retain(|key, _| !of_changed(key));
            }
            self.cache.retain(|_, cells| !cells.is_empty());
            self.pending.retain(|(plugin, _, _)| !changed.contains(plugin));
            for lines in self.details.values_mut() {
                lines.retain(|plugin, _| !changed.contains(plugin));
            }
            self.details_pending
                .retain(|(plugin, _, _)| !changed.contains(plugin));
        }
    }

    /// Every column the installed plugins add (for View > Columns).
    pub fn available(&self) -> impl Iterator<Item = (&Installed, &Column)> {
        self.installed
            .iter()
            .flat_map(|p| p.columns.iter().map(move |c| (p, c)))
    }

    /// The columns shown, in order.
    pub fn shown(&self) -> &[Column] {
        &self.shown
    }

    /// The text of `column` for the file at `path` (as of `mtime`), once answered.
    pub fn cell(&self, path: &Path, mtime: i64, column: &str) -> Option<&str> {
        self.cache
            .get(&(path.to_path_buf(), mtime))
            .and_then(|cells| cells.get(column))
            .map(String::as_str)
    }

    /// Ask for the cells of the files in `files` (path, name, size, mtime) that are
    /// neither answered nor asked for already. `mime` gives a name's type.
    pub fn ask<'a>(
        &mut self,
        files: impl Iterator<Item = (PathBuf, &'a str, u64, i64)>,
        mime: impl Fn(&str) -> Option<String>,
    ) {
        if self.shown.is_empty() {
            return;
        }
        let mut asks: HashMap<String, Vec<Ask>> = HashMap::new();
        for (path, name, size, mtime) in files {
            let cached = self.cache.get(&(path.clone(), mtime));
            let type_of = mime(name);
            for p in &self.installed {
                let Some(r) = self.running.get(&p.name).filter(|r| !r.off) else {
                    continue;
                };
                let ids: Vec<String> = self
                    .shown
                    .iter()
                    .filter(|c| c.plugin == p.name)
                    .filter(|c| !cached.is_some_and(|cells| cells.contains_key(&c.key)))
                    .map(|c| c.id.clone())
                    .collect();
                let key = (p.name.clone(), path.clone(), mtime);
                if ids.is_empty() || self.pending.contains(&key) || !r.plugin.is_for(name, type_of.as_deref())
                {
                    continue;
                }
                self.pending.insert(key);
                asks.entry(p.name.clone()).or_default().push(Ask {
                    path: path.clone(),
                    name: name.to_owned(),
                    size,
                    mtime,
                    mime: type_of.clone(),
                    ids,
                });
            }
        }
        for (name, list) in asks {
            let Some(r) = self.running.get(&name) else {
                continue;
            };
            if r.inbox.try_send(Msg::Ask(list.clone())).is_err() {
                // Busy: asked again at a later drawing.
                for a in list {
                    self.pending.remove(&(name.clone(), a.path, a.mtime));
                }
            }
        }
    }

    /// Ask a plugin with a view of file `name` at `path` for it (starting the plugin
    /// when it is not running): the plugin's (name, title), or None when no plugin
    /// shows such files (or it cannot be asked now).
    pub fn ask_preview(
        &mut self,
        path: &Path,
        name: &str,
        size: u64,
        mtime: i64,
        mime: Option<String>,
    ) -> Option<(String, String)> {
        let p = self.installed.iter().find(|p| {
            p.preview && p.is_for(name, mime.as_deref()) && !self.running.get(&p.name).is_some_and(|r| r.off)
        })?;
        if !self.running.contains_key(&p.name) {
            let r = start(p, self.lang, self.reports.clone());
            self.running.insert(p.name.clone(), r);
        }
        let r = self.running.get(&p.name)?;
        let ask = Ask {
            path: path.to_path_buf(),
            name: name.to_owned(),
            size,
            mtime,
            mime,
            ids: Vec::new(),
        };
        r.inbox.try_send(Msg::Preview(ask)).ok()?;
        Some((p.name.clone(), p.title.clone()))
    }

    /// The lines plugins added to the details of the file at `path` (as of `mtime`), in
    /// the plugins' order; plugins with such files are asked (started when they are not
    /// running) the first time.
    pub fn details(
        &mut self,
        path: &Path,
        name: &str,
        size: u64,
        mtime: i64,
        mime: Option<String>,
    ) -> Vec<(String, String)> {
        let key = (path.to_path_buf(), mtime);
        let mut out = Vec::new();
        for p in &self.installed {
            if !p.details || !p.is_for(name, mime.as_deref()) {
                continue;
            }
            if let Some(lines) = self.details.get(&key).and_then(|d| d.get(&p.name)) {
                out.extend(lines.iter().cloned());
                continue;
            }
            let asked = (p.name.clone(), key.0.clone(), mtime);
            if self.details_pending.contains(&asked) || self.running.get(&p.name).is_some_and(|r| r.off) {
                continue;
            }
            if !self.running.contains_key(&p.name) {
                let r = start(p, self.lang, self.reports.clone());
                self.running.insert(p.name.clone(), r);
            }
            let Some(r) = self.running.get(&p.name) else {
                continue;
            };
            let ask = Ask {
                path: key.0.clone(),
                name: name.to_owned(),
                size,
                mtime,
                mime: mime.clone(),
                ids: Vec::new(),
            };
            // Busy: asked again at a later drawing.
            if r.inbox.try_send(Msg::Details(ask)).is_ok() {
                self.details_pending.insert(asked);
            }
        }
        out
    }

    /// A plugin answered; true when something shown may have changed.
    pub fn answered(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::Cells {
                plugin,
                path,
                mtime,
                cells,
            } => {
                if !self.running.contains_key(&plugin) {
                    return false;
                }
                self.pending.remove(&(plugin.clone(), path.clone(), mtime));
                if self.cache.len() >= MAX_CACHED {
                    self.cache.clear();
                }
                let entry = self.cache.entry((path, mtime)).or_default();
                for (id, text) in cells {
                    entry.insert(format!("{plugin}.{id}"), text);
                }
                true
            }
            Answer::Preview { .. } => true,
            Answer::Details {
                plugin,
                path,
                mtime,
                rows,
            } => {
                if !self
                    .details_pending
                    .remove(&(plugin.clone(), path.clone(), mtime))
                {
                    return false;
                }
                if self.details.len() >= MAX_DETAILS_CACHED {
                    self.details.clear();
                }
                // Lines `more` gave during the call came first: they go after these.
                let slot = self
                    .details
                    .entry((path, mtime))
                    .or_default()
                    .entry(plugin)
                    .or_default();
                let later = std::mem::replace(slot, rows);
                slot.extend(later);
                slot.truncate(MAX_DETAILS);
                true
            }
            Answer::MoreDetails {
                plugin,
                path,
                mtime,
                rows,
            } => {
                let asked = self
                    .details_pending
                    .contains(&(plugin.clone(), path.clone(), mtime));
                let known = self
                    .details
                    .get(&(path.clone(), mtime))
                    .is_some_and(|d| d.contains_key(&plugin));
                // Neither answered nor being asked: the details were forgotten meanwhile.
                if !known && !asked {
                    return false;
                }
                let slot = self
                    .details
                    .entry((path, mtime))
                    .or_default()
                    .entry(plugin)
                    .or_default();
                slot.extend(rows);
                slot.truncate(MAX_DETAILS);
                // `more` during the call: shown with the call's answer.
                known
            }
            Answer::Off { plugin } => {
                if let Some(r) = self.running.get_mut(&plugin) {
                    r.off = true;
                }
                self.pending.retain(|(p, _, _)| *p != plugin);
                self.details_pending.retain(|(p, _, _)| *p != plugin);
                true
            }
        }
    }
}

/// Start `plugin` in a thread of its own.
fn start(plugin: &Installed, lang: Lang, reports: Sender<Report>) -> Running {
    let (inbox, rx) = mpsc::sync_channel(INBOX);
    let stopped = Arc::new(AtomicBool::new(false));
    let own = inbox.clone();
    let (p, flag) = (plugin.clone(), stopped.clone());
    let spawned = std::thread::Builder::new()
        .name(format!("plugin {}", plugin.name))
        .stack_size(jantar_lua::STACK)
        .spawn(move || serve(p, lang, flag, own, &rx, &reports));
    let off = match spawned {
        Ok(_) => false,
        Err(e) => {
            log::error!("plugin {} turned off: no thread ({e})", plugin.name);
            true
        }
    };
    Running {
        inbox,
        stopped,
        plugin: plugin.clone(),
        off,
    }
}

/// How often a waiting plugin thread looks whether it was stopped.
const STOP_CHECK: Duration = Duration::from_millis(500);

/// A plugin's thread: load it, then answer until stopped.
fn serve(
    plugin: Installed,
    lang: Lang,
    stopped: Arc<AtomicBool>,
    own: mpsc::SyncSender<Msg>,
    inbox: &mpsc::Receiver<Msg>,
    reports: &Sender<Report>,
) {
    let name = plugin.name.clone();
    let off = || {
        let _ = reports.send(Report::Plugin(Answer::Off { plugin: name.clone() }));
    };
    let mut options = Options::new(&name, lang);
    // Also read here: the Stop message is lost when the inbox is full, and the thread's
    // own sender (for `done`) keeps the inbox from ever closing.
    let halt = stopped.clone();
    options.stopped = stopped;
    // Programs a plugin starts are amber's children, through `sh -c`.
    options.spawn = Some(Box::new(|command: String| {
        if let Err(e) = std::process::Command::new("/bin/sh")
            .args(["-c", &command])
            .stdin(std::process::Stdio::null())
            .spawn()
        {
            log::warn!("plugin command {command:?} did not start: {e}");
        }
    }));
    options.done = Some(Arc::new(move |done| {
        let _ = own.send(Msg::Ran(done));
    }));
    let mut engine = match Engine::new(options) {
        Ok(e) => e,
        Err(e) => {
            log::error!("plugin {name} turned off: {e}");
            off();
            return;
        }
    };
    if let Err(e) = add_api(engine.lua()) {
        log::error!("plugin {name} turned off: {e}");
        off();
        return;
    }
    let started = std::fs::read_to_string(&plugin.script)
        .map_err(|e| format!("cannot read {}: {e}", plugin.script.display()))
        .and_then(|code| engine.start(&code, &plugin.settings));
    match started {
        Ok(()) => log::info!("plugin {name} loaded"),
        Err(e) => {
            engine.fail(&e);
            off();
            return;
        }
    }
    // An error that turned the plugin off is told once.
    let after = |engine: &mut Engine, r: Result<(), String>| match r {
        Ok(()) => engine.succeeded(),
        Err(e) => {
            if engine.error(&e) {
                off();
            }
        }
    };
    loop {
        if halt.load(Ordering::Relaxed) {
            break;
        }
        let wait = engine.next_timer().map_or(STOP_CHECK, |t| {
            t.saturating_duration_since(Instant::now()).min(STOP_CHECK)
        });
        let msg = inbox.recv_timeout(wait);
        match msg {
            Ok(Msg::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Msg::Ask(asks)) => {
                for a in asks {
                    if engine.failed() {
                        break;
                    }
                    let cells = match cells(&mut engine, &a) {
                        Ok(c) => {
                            engine.succeeded();
                            c
                        }
                        Err(e) => {
                            after(&mut engine, Err(e));
                            // Asked again later only if the plugin is still on.
                            Vec::new()
                        }
                    };
                    let _ = reports.send(Report::Plugin(Answer::Cells {
                        plugin: name.clone(),
                        path: a.path,
                        mtime: a.mtime,
                        cells,
                    }));
                }
            }
            Ok(Msg::Preview(a)) => {
                let lines = if engine.failed() {
                    None
                } else {
                    match preview(&mut engine, &a) {
                        Ok(lines) => {
                            engine.succeeded();
                            lines
                        }
                        Err(e) => {
                            after(&mut engine, Err(e));
                            None
                        }
                    }
                };
                let _ = reports.send(Report::Plugin(Answer::Preview {
                    plugin: name.clone(),
                    path: a.path,
                    lines,
                }));
            }
            Ok(Msg::Details(a)) => {
                let rows = if engine.failed() {
                    Vec::new()
                } else {
                    match details(&mut engine, &a, &name, reports) {
                        Ok(rows) => {
                            engine.succeeded();
                            rows
                        }
                        Err(e) => {
                            after(&mut engine, Err(e));
                            Vec::new()
                        }
                    }
                };
                let _ = reports.send(Report::Plugin(Answer::Details {
                    plugin: name.clone(),
                    path: a.path,
                    mtime: a.mtime,
                    rows,
                }));
            }
            Ok(Msg::Ran(done)) => {
                if let Some(r) = engine.finish(done) {
                    after(&mut engine, r);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        for f in engine.take_due(Instant::now()) {
            if engine.failed() {
                break;
            }
            let r = engine.invoke(&f, ());
            after(&mut engine, r);
        }
    }
    log::debug!("plugin {name} stopped");
}

/// `column(id, path, info)` for each column asked: (id, text).
fn cells(engine: &mut Engine, a: &Ask) -> Result<Vec<(String, String)>, String> {
    let info = info_table(engine.lua(), a).map_err(|e| e.to_string())?;
    let path = a.path.to_string_lossy().into_owned();
    let mut out = Vec::with_capacity(a.ids.len());
    for id in &a.ids {
        let v: Option<Value> = engine.call_with("column", (id.as_str(), path.as_str(), info.clone()))?;
        out.push((id.clone(), cell_text(v.unwrap_or(Value::Nil))));
    }
    Ok(out)
}

/// `preview(path, info)`: the lines to show, or None for the file as it is.
fn preview(engine: &mut Engine, a: &Ask) -> Result<Option<Vec<Line>>, String> {
    let info = info_table(engine.lua(), a).map_err(|e| e.to_string())?;
    let path = a.path.to_string_lossy().into_owned();
    let v: Option<Value> = engine.call_with("preview", (path.as_str(), info))?;
    preview_lines(v.unwrap_or(Value::Nil))
}

/// `details(path, info, more)`: the lines added to the details, (what, text). `more(lines)`
/// adds lines later, e.g. when a command the plugin started (`jantar.run`) has ended.
fn details(
    engine: &mut Engine,
    a: &Ask,
    name: &str,
    reports: &Sender<Report>,
) -> Result<Vec<(String, String)>, String> {
    let info = info_table(engine.lua(), a).map_err(|e| e.to_string())?;
    let path = a.path.to_string_lossy().into_owned();
    let (plugin, file, mtime, tx) = (name.to_owned(), a.path.clone(), a.mtime, reports.clone());
    let more = engine
        .lua()
        .create_function(move |_, lines: Value| {
            let rows = details_rows(lines).map_err(mlua::Error::runtime)?;
            if !rows.is_empty() {
                let _ = tx.send(Report::Plugin(Answer::MoreDetails {
                    plugin: plugin.clone(),
                    path: file.clone(),
                    mtime,
                    rows,
                }));
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    let v: Option<Value> = engine.call_with("details", (path.as_str(), info, more))?;
    details_rows(v.unwrap_or(Value::Nil))
}

/// `jantar.unpack(data, format [, limit])`: `data` (a Lua string) unpacked from xz, zstd
/// or brotli, at most `limit` bytes (1 MiB by default, 4 MiB at most). A stream cut short
/// gives what was unpacked before its end; nothing unpacked gives nil and why.
fn unpack(data: &[u8], format: &str, limit: Option<usize>) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let limit = limit.unwrap_or(UNPACK_DEFAULT).min(UNPACK_MAX);
    let reader: Box<dyn Read + '_> = match format {
        "xz" => Box::new(lzma_rust2::XzReader::new(data, true)),
        "zstd" => Box::new(ruzstd::decoding::StreamingDecoder::new(data).map_err(|e| e.to_string())?),
        "brotli" => Box::new(brotli_decompressor::Decompressor::new(data, 4096)),
        other => return Err(format!("unpack: unknown format {other:?} (xz, zstd, brotli)")),
    };
    let mut out = Vec::new();
    let mut reader = reader.take(limit as u64);
    let mut buf = [0u8; 16384];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if out.is_empty() => return Err(format!("unpack: {e}")),
            Err(_) => break,
        }
    }
    Ok(out)
}

/// amber's own additions to the `jantar` table.
fn add_api(lua: &mlua::Lua) -> mlua::Result<()> {
    let jantar: mlua::Table = lua.globals().get("jantar")?;
    jantar.set(
        "unpack",
        lua.create_function(
            |lua, (data, format, limit): (mlua::LuaString, String, Option<usize>)| match unpack(
                &data.as_bytes(),
                &format,
                limit,
            ) {
                Ok(out) => Ok((Some(lua.create_string(&out)?), None)),
                Err(e) => Ok((None, Some(e))),
            },
        )?,
    )
}

/// What `details` returned as lines: nil, or a list of `{ what, text }` pairs; a pair
/// with an empty text is left out.
fn details_rows(v: Value) -> Result<Vec<(String, String)>, String> {
    let t = match v {
        Value::Nil => return Ok(Vec::new()),
        Value::Table(t) => t,
        other => {
            return Err(format!(
                "details: a list of pairs or nil, not {}",
                other.type_name()
            ));
        }
    };
    let mut rows = Vec::new();
    for item in t.sequence_values::<Value>() {
        let Value::Table(pair) = item.map_err(|e| e.to_string())? else {
            return Err("details: each line is a { what, text } pair".into());
        };
        let what = cell_text(pair.get(1).map_err(|e| e.to_string())?);
        let text = cell_text(pair.get(2).map_err(|e| e.to_string())?);
        if !text.is_empty() && rows.len() < MAX_DETAILS {
            rows.push((what, text));
        }
    }
    Ok(rows)
}

/// What `preview` returned as lines: nil → None; a string; a list of strings and
/// `{ text = …, style = … }` tables.
fn preview_lines(v: Value) -> Result<Option<Vec<Line>>, String> {
    let mut lines = Vec::new();
    let mut push = |kind: Kind, text: &str| {
        for l in text.split('\n') {
            if lines.len() >= MAX_PREVIEW_LINES {
                return;
            }
            let l = l.strip_suffix('\r').unwrap_or(l);
            let text = match l.char_indices().nth(MAX_PREVIEW_LINE) {
                Some((i, _)) => l[..i].to_owned(),
                None => l.to_owned(),
            };
            lines.push(Line { kind, text });
        }
    };
    match v {
        Value::Nil => return Ok(None),
        Value::String(s) => push(Kind::Text, &s.to_string_lossy()),
        Value::Table(t) => {
            for item in t.sequence_values::<Value>() {
                match item.map_err(|e| e.to_string())? {
                    Value::String(s) => push(Kind::Text, &s.to_string_lossy()),
                    Value::Table(l) => {
                        let text: Option<mlua::LuaString> = l.get("text").map_err(|e| e.to_string())?;
                        let style: Option<mlua::LuaString> = l.get("style").map_err(|e| e.to_string())?;
                        let kind = style.map_or(Kind::Text, |s| Kind::from_name(&s.to_string_lossy()));
                        push(kind, &text.map(|t| t.to_string_lossy()).unwrap_or_default());
                    }
                    other => return Err(format!("preview: a line cannot be {}", other.type_name())),
                }
            }
        }
        other => return Err(format!("preview: lines or nil, not {}", other.type_name())),
    }
    Ok(Some(lines))
}

/// The file as the plugin sees it: `{ name, size, mtime, mime }`.
fn info_table(lua: &mlua::Lua, a: &Ask) -> mlua::Result<mlua::Table> {
    let t = lua.create_table()?;
    t.set("name", a.name.as_str())?;
    t.set("size", a.size)?;
    t.set("mtime", a.mtime)?;
    t.set("mime", a.mime.as_deref())?;
    Ok(t)
}

/// What `column` returned as a cell: a string or a number; anything else is empty.
fn cell_text(v: Value) -> String {
    let text = match v {
        Value::String(s) => s.to_string_lossy(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    // One line, not too long.
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(MAX_CELL) {
        Some((i, _)) => line[..i].to_owned(),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_patterns() {
        assert!(matches("image/*", "a.png", Some("image/png")));
        assert!(matches("image/png", "a.png", Some("IMAGE/PNG")));
        assert!(!matches("image/*", "a.txt", Some("text/plain")));
        assert!(!matches("image/*", "a", None));
        assert!(matches("*.MD", "readme.md", None));
        assert!(!matches("*.md", "readme.txt", Some("text/plain")));
    }

    #[test]
    fn cells_are_one_short_line() {
        assert_eq!(cell_text(Value::Integer(42)), "42");
        assert_eq!(cell_text(Value::Nil), "");
        assert_eq!(cell_text(Value::Boolean(true)), "");
        let lua = mlua::Lua::new();
        let s = lua.create_string("first\nsecond").expect("string");
        assert_eq!(cell_text(Value::String(s)), "first");
        let long = lua.create_string("x".repeat(200)).expect("string");
        assert_eq!(cell_text(Value::String(long)).chars().count(), MAX_CELL);
    }

    #[test]
    fn a_plugin_shows_a_file() {
        let mut engine = Engine::new(Options::new("test", Lang::En)).expect("a Lua state");
        engine
            .start(
                r#"return { preview = function(path, info)
                    if info.name == "none.md" then return nil end
                    if info.name == "bad.md" then return 42 end
                    return { { text = "Title", style = "head" }, "one\ntwo", { text = "x = 1", style = "code" }, { style = "odd" } }
                end }"#,
                &toml::Table::new(),
            )
            .expect("start");
        let ask = |name: &str| Ask {
            path: format!("/x/{name}").into(),
            name: name.into(),
            size: 3,
            mtime: 1,
            mime: None,
            ids: Vec::new(),
        };
        let line = |kind, text: &str| Line {
            kind,
            text: text.into(),
        };
        assert_eq!(
            preview(&mut engine, &ask("a.md")).expect("lines"),
            Some(vec![
                line(Kind::Head, "Title"),
                line(Kind::Text, "one"),
                line(Kind::Text, "two"),
                line(Kind::Code, "x = 1"),
                line(Kind::Text, ""),
            ])
        );
        assert_eq!(preview(&mut engine, &ask("none.md")).expect("nil"), None);
        assert!(preview(&mut engine, &ask("bad.md")).is_err());
    }

    #[test]
    fn a_plugin_tells_details() {
        let mut engine = Engine::new(Options::new("test", Lang::En)).expect("a Lua state");
        engine
            .start(
                r#"return { details = function(path, info)
                    if info.name == "none.mp3" then return nil end
                    if info.name == "bad.mp3" then return { "not a pair" } end
                    return { { "Artist", "Ola" }, { "Empty", "" }, { "Year", 1999 }, { "Two\nlines", "a\nb" } }
                end }"#,
                &toml::Table::new(),
            )
            .expect("start");
        let ask = |name: &str| Ask {
            path: format!("/x/{name}").into(),
            name: name.into(),
            size: 3,
            mtime: 1,
            mime: None,
            ids: Vec::new(),
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let (tx, _rx) = smithay_client_toolkit::reexports::calloop::channel::channel();
        assert_eq!(
            details(&mut engine, &ask("a.mp3"), "test", &tx).expect("lines"),
            vec![pair("Artist", "Ola"), pair("Year", "1999"), pair("Two", "a")]
        );
        assert_eq!(
            details(&mut engine, &ask("none.mp3"), "test", &tx).expect("nil"),
            Vec::new()
        );
        assert!(details(&mut engine, &ask("bad.mp3"), "test", &tx).is_err());
    }

    #[test]
    fn more_details_come_after_the_answer() {
        let mut engine = Engine::new(Options::new("test", Lang::En)).expect("a Lua state");
        engine
            .start(
                r#"return { details = function(path, info, more)
                    more({ { "Now", "during the call" } })
                    later = more
                    return { { "First", "answer" } }
                end }"#,
                &toml::Table::new(),
            )
            .expect("start");
        let (tx, rx) = smithay_client_toolkit::reexports::calloop::channel::channel();
        let a = Ask {
            path: "/x/a.txt".into(),
            name: "a.txt".into(),
            size: 1,
            mtime: 7,
            mime: None,
            ids: Vec::new(),
        };
        let rows = details(&mut engine, &a, "test", &tx).expect("lines");
        engine
            .lua()
            .load(r#"later({ { "Later", "after a command" }, { "Empty", "" } })"#)
            .exec()
            .expect("more");
        let mut plugins = Plugins::new(tx.clone(), Lang::En);
        plugins.details_pending.insert(("test".into(), a.path.clone(), 7));
        let mut changed = Vec::new();
        // `more` during the call reaches the window before the call's answer.
        let during = rx.try_recv().expect("more during the call");
        let later = rx.try_recv().expect("more later");
        let Report::Plugin(answer) = during else {
            panic!("a plugin's report")
        };
        changed.push(plugins.answered(answer));
        changed.push(plugins.answered(Answer::Details {
            plugin: "test".into(),
            path: a.path.clone(),
            mtime: 7,
            rows,
        }));
        let Report::Plugin(answer) = later else {
            panic!("a plugin's report")
        };
        changed.push(plugins.answered(answer));
        assert_eq!(changed, vec![false, true, true]);
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            plugins.details[&(a.path.clone(), 7)]["test"],
            vec![
                pair("First", "answer"),
                pair("Now", "during the call"),
                pair("Later", "after a command")
            ]
        );
        // Forgotten details (another file's, never asked) take nothing in.
        assert!(!plugins.answered(Answer::MoreDetails {
            plugin: "test".into(),
            path: "/x/other".into(),
            mtime: 7,
            rows: vec![pair("A", "b")],
        }));
        assert!(!plugins.details.contains_key(&(PathBuf::from("/x/other"), 7)));
    }

    #[test]
    fn unpacks_xz_zstd_and_brotli() {
        use std::io::Write;
        let text = b"Package: hello\nVersion: 2.10\n".repeat(50);
        let mut xz =
            lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(6)).expect("xz");
        xz.write_all(&text).expect("write");
        let xz = xz.finish().expect("finish");
        assert_eq!(unpack(&xz, "xz", None).expect("xz"), text);
        let mut zst = Vec::new();
        ruzstd::encoding::compress(&text[..], &mut zst, ruzstd::encoding::CompressionLevel::Fastest);
        assert_eq!(unpack(&zst, "zstd", None).expect("zstd"), text);
        // "hello" in one uncompressed meta-block.
        let br = [0x0b, 0x02, 0x80, b'h', b'e', b'l', b'l', b'o', 0x03];
        assert_eq!(unpack(&br, "brotli", None).expect("brotli"), b"hello");
        // The limit, a stream cut short, a wrong format.
        assert_eq!(unpack(&zst, "zstd", Some(10)).expect("zstd").len(), 10);
        let cut = unpack(&xz[..xz.len() / 2], "xz", None);
        assert!(cut.is_err() || cut.expect("part").len() < text.len());
        assert!(unpack(b"not xz", "xz", None).is_err());
        assert!(unpack(&xz, "rar", None).is_err());
    }

    #[test]
    fn a_plugin_answers_its_columns() {
        let mut engine = Engine::new(Options::new("test", Lang::En)).expect("a Lua state");
        engine
            .start(
                r#"return { column = function(id, path, info)
                    if id == "len" then return #info.name end
                    if id == "none" then return nil end
                    return info.mime .. " " .. path .. " " .. info.size
                end }"#,
                &toml::Table::new(),
            )
            .expect("start");
        let ask = Ask {
            path: "/x/notes.txt".into(),
            name: "notes.txt".into(),
            size: 3,
            mtime: 1,
            mime: Some("text/plain".into()),
            ids: vec!["len".into(), "type".into(), "none".into()],
        };
        let got = cells(&mut engine, &ask).expect("cells");
        assert_eq!(
            got,
            vec![
                ("len".into(), "9".into()),
                ("type".into(), "text/plain /x/notes.txt 3".into()),
                ("none".into(), String::new()),
            ]
        );
    }
}
