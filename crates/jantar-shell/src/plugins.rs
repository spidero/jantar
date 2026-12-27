//! Lua plugins: panel widgets described by a script, drawn by the shell.
//!
//! A plugin is `<name>.lua` in `$XDG_DATA_HOME/jantar/plugins/` or
//! `$XDG_DATA_DIRS/jantar/plugins/`, shown where `panel.widgets` names it. Its settings
//! are the `[plugins.<name>]` table of `jantar.toml`. The script returns a table:
//!
//! ```lua
//! local p = {}
//! function p.init(cfg) end           -- once, with the settings
//! function p.view() return { text = "21°", icon = "weather-clear" } end
//! function p.click(button) end       -- "left" or "middle" (right: the panel menu)
//! function p.time_changed() end      -- the wall clock jumped (resume, time set)
//! return p
//! ```
//!
//! `view` may also return a string, or nil to hide the widget. The `jantar` table gives
//! `timer(seconds, fn)`, `run(command, fn(output, code))`, `spawn(command)`,
//! `read(path)`, `save(name, text)`, `load(name)`, `delete(name)`, `log(...)` and `lang()`;
//! `service(command, fn(code))` runs one long-lived program that never outlives this load
//! of the plugin (`service_stop()` ends it).
//!
//! A plugin with `multiple = true` in its plugin.toml may have several desktop tiles,
//! each with an id: `view("desktop", id)`, `click(button, id)`, `edited(text, id)` (an
//! `editable` tile's text was changed), `menu(key, id)` (an entry of the view's `menu`)
//! and `removed(id)` (the tile was taken off the desktop in its menu).
//!
//! A plugin with a number `rows` in its table draws boards of cells: `view(place, id, board)`
//! gets the board's size and returns `cells` (see `cells`), for a tile or, with "screensaver"
//! in its `places`, the screensaver's animation.
//!
//! Isolation: every plugin runs in a thread of its own, so the shell's event loop never
//! runs Lua: it sends clicks to the thread and gets views back through the event loop.
//! A plugin stuck anywhere (an endless loop, a slow pattern inside a C function, a file
//! that does not answer) stops only itself. Its Lua state has only `string`, `table`,
//! `math`, `utf8` and `os.date/time/clock/difftime`; no files except `jantar.read`, no
//! modules, no bytecode. Each call has an instruction budget that `pcall` cannot catch
//! and the state a memory limit; a plugin over a limit, or failing again and again, is
//! turned off (its widget shows "!"). Commands run in threads of their own, with a time
//! and an output limit.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Instant, SystemTime};

use jantar_lua::mlua::{self, Function, Table, Value};
use jantar_lua::{Done, Engine, Options, Service};
use smithay_client_toolkit::reexports::calloop::channel::Sender;

use jantar_config::plugin_manifest::Manifest;
use jantar_config::{Color, Config, Lang};

use crate::cells::{self, Cells};

/// Messages waiting for a plugin's thread (clicks beyond it are dropped).
const INBOX: usize = 64;

/// The `command` plugin: a widget from `[plugins.<name>] command = "..."` alone.
const COMMAND_PLUGIN: &str = include_str!("plugins/command.lua");

/// Where the shell shows a plugin's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Panel,
    /// A desktop tile (the screensaver shows these too).
    Desktop,
    /// The screensaver's animation on one monitor (a load of its own; see `Host::animation`).
    Screensaver,
}

/// What a plugin on the screensaver plays on: one monitor.
#[derive(Debug, Default)]
pub struct Stage {
    /// Logical size.
    pub size: (u32, u32),
    /// The cells the panels cover ("1" or "0" each, row by row), for the board's size then.
    pub mask: Option<Arc<[u8]>>,
}

/// The surface a desktop tile's board of cells is for (every tile size has about its shape).
const TILE_STAGE: (u32, u32) = (230, 140);
const TILE_ROWS: u32 = 40;

/// What plugins' threads tell the shell, through the event loop.
#[derive(Debug)]
pub enum Event {
    /// A plugin's view changed (`generation`: which load of the plugin).
    View {
        plugin: String,
        generation: u64,
        place: Place,
        /// The desktop tile's id ("" for the panel and a tile without one).
        tile: String,
        view: Box<View>,
    },
    /// Start a program (`jantar.spawn`), through `sh -c`, for a current load.
    Spawn {
        plugin: String,
        generation: u64,
        command: String,
    },
}

/// What the shell (and the plugin's commands) tell a plugin's thread.
#[derive(Debug)]
enum Msg {
    /// A click on the panel widget (no tile) or on a desktop tile.
    Click(&'static str, Option<String>),
    /// An editable tile's text was changed (tile, text).
    Edited(String, String),
    /// An entry of a tile's menu (tile, key).
    Menu(String, String),
    /// A tile was taken off the desktop in its menu.
    Removed(String),
    /// The desktop tiles changed (the list is in `Runtime::ids`).
    Tiles,
    TimeChanged,
    /// A command started with `jantar.run` or `jantar.fetch` ended.
    Ran(Done),
    Stop,
}

/// What a plugin's widget shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub text: String,
    /// An icon name of the theme, or an absolute path.
    pub icon: Option<String>,
    /// Drawn faded (e.g. "not connected").
    pub dim: bool,
    /// Nothing to show: the widget takes no room.
    pub hidden: bool,
    /// A level from 0 to 1, drawn as a small bar.
    pub value: Option<f32>,
    /// Recent values from 0 to 1 (oldest first), drawn as a small chart.
    pub graph: Vec<f32>,
    /// A tile's heading and its lines under the main text.
    pub title: String,
    /// `title = false`: a tile without its heading (icon and title), e.g. a note.
    pub bare: bool,
    pub lines: Vec<String>,
    /// A tile's longer text, wrapped to its width (e.g. a note).
    pub body: String,
    /// A click on the tile edits `body` in place; the plugin gets `edited(text, id)`.
    pub editable: bool,
    /// The tile's card color (the text takes black or white, whichever reads better).
    pub background: Option<Color>,
    /// Entries for the tile's menu: (key, label); the plugin gets `menu(key, id)`.
    pub menu: Vec<(String, String)>,
    /// A board of colored cells: the whole tile, or the screensaver's animation.
    pub cells: Option<Arc<Cells>>,
}

/// Where a plugin's code came from and what it was given: a change reloads it.
#[derive(Clone, PartialEq)]
struct Source {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    settings: toml::Table,
    lang: Lang,
    /// Where it is shown: on a panel, as a desktop tile (`view` is called for each).
    panel: bool,
    desktop: bool,
    /// Its name for people (the manifest's title, else the plugin's name).
    title: String,
    /// Several desktop tiles (`multiple = true` in its plugin.toml).
    multiple: bool,
}

impl Source {
    /// Plugin `name` in `path` with `settings`, shown nowhere yet. A folder plugin's
    /// plugin.toml gives defaults to its settings, and its name.
    fn find(name: &str, path: Option<PathBuf>, settings: toml::Table, lang: Lang) -> Self {
        let (settings, title, multiple) = match path.as_deref().and_then(jantar_xdg::dirs::plugin_manifest) {
            Some(file) => match std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|text| Manifest::parse(&text))
            {
                Ok(manifest) => (
                    manifest.merged(&settings),
                    manifest.title.get(lang).to_owned(),
                    manifest.multiple,
                ),
                Err(e) => {
                    log::warn!("plugin {name}: {}: {e}", file.display());
                    (settings, String::new(), false)
                }
            },
            None => (settings, String::new(), false),
        };
        let modified = path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        Self {
            path,
            modified,
            settings,
            lang,
            panel: false,
            desktop: false,
            title: if title.is_empty() { name.to_owned() } else { title },
            multiple,
        }
    }

    /// Whether `new` is the same plugin, shown in the same places: at most its files changed.
    fn same_use(&self, new: &Self) -> bool {
        (&self.path, self.lang, self.panel, self.desktop) == (&new.path, new.lang, new.panel, new.desktop)
    }
}

/// The view of a plugin that is turned off.
fn failed_view() -> View {
    View {
        text: "!".into(),
        dim: true,
        ..View::default()
    }
}

/// A plugin's Lua side, owned by its thread: the engine and the views it gave.
struct Runtime {
    name: String,
    engine: Engine,
    view: View,
    /// The views of its desktop tiles, by tile id ("" for a tile without one).
    tiles: BTreeMap<String, View>,
    /// The tile ids the shell shows now (it changes them without a reload).
    ids: Arc<Mutex<Vec<String>>>,
    source: Source,
    /// To the shell's event loop.
    shell: Option<Sender<Event>>,
    generation: u64,
    /// The monitor it plays on, for a load made for the screensaver.
    stage: Option<Arc<Mutex<Stage>>>,
}

impl Runtime {
    /// A sandboxed state for plugin `name`, with nothing loaded yet.
    fn new(
        name: &str,
        source: Source,
        shell: Option<Sender<Event>>,
        inbox: Option<mpsc::SyncSender<Msg>>,
        generation: u64,
        end: End,
        ids: Arc<Mutex<Vec<String>>>,
    ) -> Result<Self, String> {
        let mut options = Options::new(name, source.lang);
        options.stopped = end.stopped;
        options.service = Some(end.service);
        options.spawn = shell.clone().map(|tx| {
            let plugin = name.to_owned();
            Box::new(move |command| {
                let _ = tx.send(Event::Spawn {
                    plugin: plugin.clone(),
                    generation,
                    command,
                });
            }) as jantar_lua::SpawnSink
        });
        options.done = inbox.map(|tx| {
            Arc::new(move |done| {
                let _ = tx.send(Msg::Ran(done));
            }) as jantar_lua::DoneSink
        });
        Ok(Self {
            name: name.to_owned(),
            engine: Engine::new(options)?,
            view: View {
                hidden: true,
                ..View::default()
            },
            tiles: BTreeMap::new(),
            ids,
            source,
            shell,
            generation,
            stage: None,
        })
    }

    /// `view`'s third argument for a board of cells: `width` and `height` in cells, and on
    /// the screensaver `mask`, the cells its panels cover. Nil where there is no board.
    fn board(&self, module: &Table, place: Place) -> mlua::Result<Option<Table>> {
        let rows = || -> mlua::Result<Option<u32>> {
            Ok(module
                .get::<Option<f64>>("rows")?
                .map(|r| r.clamp(1.0, 1000.0) as u32))
        };
        let (grid, mask) = match (place, &self.stage) {
            (Place::Screensaver, Some(stage)) => {
                let Ok(stage) = stage.lock() else {
                    return Ok(None);
                };
                (cells::grid(stage.size, rows()?), stage.mask.clone())
            }
            // Only for a plugin that has boards.
            (Place::Desktop, _) if rows()?.is_some() => (cells::grid(TILE_STAGE, Some(TILE_ROWS)), None),
            _ => return Ok(None),
        };
        let lua = self.engine.lua();
        let t = lua.create_table()?;
        t.set("width", grid.0)?;
        t.set("height", grid.1)?;
        if let Some(mask) = mask.filter(|m| m.len() == (grid.0 * grid.1) as usize) {
            t.set("mask", lua.create_string(&mask[..])?)?;
        }
        Ok(Some(t))
    }

    /// Read the plugin's code and start it (turned off on an error).
    fn load(&mut self) {
        let code = match &self.source.path {
            Some(path) => {
                std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
            }
            None => Ok(COMMAND_PLUGIN.to_owned()),
        };
        match code.and_then(|code| self.start(&code)) {
            Ok(()) => log::info!("plugin {} loaded", self.name),
            Err(e) => self.fail(&e),
        }
    }

    /// Run the script, then `init(cfg)`, and read the first view.
    fn start(&mut self, code: &str) -> Result<(), String> {
        self.engine.start(code, &self.source.settings)?;
        self.refresh_view();
        Ok(())
    }

    /// After a call: count the error or read the new view.
    fn after(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.engine.succeeded();
                self.refresh_view();
            }
            Err(e) => self.error(&e),
        }
    }

    /// The tile ids shown now ("" for a tile without one).
    fn tile_ids(&self) -> Vec<String> {
        if !self.source.desktop {
            return Vec::new();
        }
        self.ids.lock().map(|ids| ids.clone()).unwrap_or_default()
    }

    fn refresh_view(&mut self) {
        let Some(module) = self.engine.module().cloned() else {
            return;
        };
        let ids = self.tile_ids();
        // Views of tiles that are gone are forgotten.
        self.tiles.retain(|id, _| ids.contains(id));
        let panel = self.source.panel.then(|| (Place::Panel, String::new()));
        let tiles = ids.into_iter().map(|id| (Place::Desktop, id));
        let saver = self.stage.is_some().then(|| (Place::Screensaver, String::new()));
        for (place, id) in panel.into_iter().chain(tiles).chain(saver) {
            let view = (|| -> Result<View, String> {
                let f: Option<Function> = module.get("view").map_err(|e| e.to_string())?;
                let Some(f) = f else {
                    return Ok(View::default());
                };
                self.engine.reset_budget();
                let name = match place {
                    Place::Panel => "panel",
                    Place::Desktop => "desktop",
                    Place::Screensaver => "screensaver",
                };
                let tile = (!id.is_empty()).then_some(id.as_str());
                let board = self.board(&module, place).map_err(|e| e.to_string())?;
                let v: Value = f.call((name, tile, board)).map_err(|e| e.to_string())?;
                view_from(v).map_err(|e| e.to_string())
            })();
            match view {
                Ok(v) => self.set_view(place, &id, v),
                Err(e) => {
                    self.error(&e);
                    return;
                }
            }
        }
    }

    /// A changed view goes to the shell.
    fn set_view(&mut self, place: Place, tile: &str, view: View) {
        // A tile's first view is always sent: the shell shows it waiting until then.
        let (current, new) = match place {
            Place::Panel | Place::Screensaver => (&mut self.view, false),
            Place::Desktop => {
                let new = !self.tiles.contains_key(tile);
                (self.tiles.entry(tile.to_owned()).or_default(), new)
            }
        };
        if !new && view == *current {
            return;
        }
        *current = view.clone();
        if let Some(tx) = &self.shell {
            let _ = tx.send(Event::View {
                plugin: self.name.clone(),
                generation: self.generation,
                place,
                tile: tile.to_owned(),
                view: Box::new(view),
            });
        }
    }

    /// An error in a call: logged; a limit, or too many in a row, turns the plugin off.
    fn error(&mut self, e: &str) {
        if self.engine.error(e) {
            self.show_failed();
        }
    }

    /// Turn the plugin off: no more calls, its widget shows "!".
    fn fail(&mut self, e: &str) {
        self.engine.fail(e);
        self.show_failed();
    }

    fn show_failed(&mut self) {
        let own = match self.stage {
            Some(_) => Place::Screensaver,
            None => Place::Panel,
        };
        self.set_view(own, "", failed_view());
        for id in self.tile_ids() {
            self.set_view(Place::Desktop, &id, failed_view());
        }
    }

    #[cfg(test)]
    fn view(&self) -> &View {
        &self.view
    }

    #[cfg(test)]
    fn tile(&self) -> &View {
        self.tiles.get("").unwrap_or(&self.view)
    }

    #[cfg(test)]
    fn failed(&self) -> bool {
        self.engine.failed()
    }

    /// The earliest timer.
    fn next_update(&self) -> Option<Instant> {
        self.engine.next_timer()
    }

    /// Run the timers due at `now`.
    fn run_due(&mut self, now: Instant) {
        for f in self.engine.take_due(now) {
            if self.engine.failed() {
                break;
            }
            let r = self.engine.invoke(&f, ());
            self.after(r);
        }
    }

    /// `module[name](args)`, then the new view (or the error counted).
    fn call(&mut self, name: &str, args: impl jantar_lua::mlua::IntoLuaMulti) {
        let r = self.engine.call(name, args);
        self.after(r);
    }

    fn click(&mut self, button: &str, tile: Option<String>) {
        self.call("click", (button.to_owned(), tile.filter(|t| !t.is_empty())));
    }

    /// `name(arg, tile)`: edited, menu.
    fn tile_call(&mut self, name: &str, arg: String, tile: String) {
        let tile = (!tile.is_empty()).then_some(tile);
        self.call(name, (arg, tile));
    }

    fn removed(&mut self, tile: String) {
        let tile = (!tile.is_empty()).then_some(tile);
        self.call("removed", tile);
    }

    fn time_changed(&mut self) {
        self.call("time_changed", ());
    }

    /// The thread's loop: messages and timers until the shell stops the plugin.
    fn serve(mut self, inbox: &mpsc::Receiver<Msg>) {
        self.load();
        loop {
            let msg = match self.next_update() {
                Some(t) => inbox.recv_timeout(t.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Msg::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Msg::Click(button, tile)) => self.click(button, tile),
                Ok(Msg::Edited(tile, text)) => self.tile_call("edited", text, tile),
                Ok(Msg::Menu(tile, key)) => self.tile_call("menu", key, tile),
                Ok(Msg::Removed(tile)) => self.removed(tile),
                Ok(Msg::Tiles) => self.refresh_view(),
                Ok(Msg::TimeChanged) => self.time_changed(),
                Ok(Msg::Ran(done)) => {
                    if let Some(r) = self.engine.finish(done) {
                        self.after(r);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.run_due(Instant::now());
        }
        log::debug!("plugin {} stopped", self.name);
    }
}

/// At most this many graph samples, tile lines, and characters in a text.
const MAX_GRAPH: usize = 120;
const MAX_LINES: usize = 8;
const MAX_TEXT: usize = 200;
/// The longest `body` (characters): a note, not a document.
pub const MAX_BODY: usize = 4000;
const MAX_MENU: usize = 12;

fn clip(s: String) -> String {
    clip_to(s, MAX_TEXT)
}

fn clip_to(s: String, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => s[..i].to_owned(),
        None => s,
    }
}

/// A view from what `view()` returned.
fn view_from(v: Value) -> mlua::Result<View> {
    Ok(match v {
        Value::Nil => View {
            hidden: true,
            ..View::default()
        },
        Value::Table(t) => {
            let mut graph: Vec<f32> = match t.get::<Option<Table>>("graph")? {
                Some(g) => g
                    .sequence_values::<f64>()
                    .filter_map(Result::ok)
                    .filter(|x| x.is_finite())
                    .map(|x| x.clamp(0.0, 1.0) as f32)
                    .collect(),
                None => Vec::new(),
            };
            if graph.len() > MAX_GRAPH {
                graph.drain(..graph.len() - MAX_GRAPH);
            }
            let lines = match t.get::<Option<Table>>("lines")? {
                Some(l) => l
                    .sequence_values::<String>()
                    .filter_map(Result::ok)
                    .take(MAX_LINES)
                    .map(clip)
                    .collect(),
                None => Vec::new(),
            };
            let menu = match t.get::<Option<Table>>("menu")? {
                Some(m) => m
                    .sequence_values::<Table>()
                    .filter_map(Result::ok)
                    .filter_map(|e| {
                        let key: String = e.get(1).ok()?;
                        let label: String = e.get(2).ok()?;
                        Some((clip(key), clip(label)))
                    })
                    .take(MAX_MENU)
                    .collect(),
                None => Vec::new(),
            };
            View {
                text: clip(t.get::<Option<String>>("text")?.unwrap_or_default()),
                icon: t.get::<Option<String>>("icon")?.filter(|s| !s.is_empty()),
                dim: t.get::<Option<bool>>("dim")?.unwrap_or(false),
                hidden: false,
                value: t
                    .get::<Option<f64>>("value")?
                    .filter(|x| x.is_finite())
                    .map(|x| x.clamp(0.0, 1.0) as f32),
                graph,
                title: match t.get::<mlua::Value>("title")? {
                    mlua::Value::String(s) => clip(s.to_str()?.to_owned()),
                    _ => String::new(),
                },
                bare: matches!(t.get::<mlua::Value>("title")?, mlua::Value::Boolean(false)),
                lines,
                body: clip_to(t.get::<Option<String>>("body")?.unwrap_or_default(), MAX_BODY),
                editable: t.get::<Option<bool>>("editable")?.unwrap_or(false),
                background: t
                    .get::<Option<String>>("background")?
                    .and_then(|c| Color::try_from(c).ok()),
                menu,
                cells: t
                    .get::<Option<Table>>("cells")?
                    .map(|c| Cells::from_lua(&c).map(Arc::new))
                    .transpose()?,
            }
        }
        other => View {
            text: clip(other.to_string()?),
            ..View::default()
        },
    })
}

/// A plugin as the shell sees it: its last view and its thread.
pub struct Plugin {
    view: View,
    /// The views of its desktop tiles, by tile id ("" for a tile without one).
    tiles: HashMap<String, View>,
    /// Shown before a tile's first view.
    waiting: View,
    /// The tile ids shown, shared with the plugin's thread.
    ids: Arc<Mutex<Vec<String>>>,
    generation: u64,
    source: Source,
    /// What the configuration itself says, without the defaults of its plugin.toml.
    given: toml::Table,
    /// Its files changed while its service ran: loaded again when that ends.
    outdated: bool,
    inbox: mpsc::SyncSender<Msg>,
    end: End,
}

/// What ends a load of a plugin from outside, even when its thread is stuck.
#[derive(Clone, Default)]
struct End {
    /// Stops a running call.
    stopped: Arc<AtomicBool>,
    /// Its long-running program (`jantar.service`).
    service: Service,
}

impl Plugin {
    pub fn view(&self) -> &View {
        &self.view
    }

    /// The view of its desktop tile `id` ("" for a tile without one).
    pub fn tile(&self, id: &str) -> &View {
        self.tiles.get(id).unwrap_or(&self.waiting)
    }

    /// Whether it may have several desktop tiles.
    pub fn multiple(&self) -> bool {
        self.source.multiple
    }

    /// A click on desktop tile `id`.
    pub fn tile_click(&self, button: &'static str, id: &str) {
        let _ = self.inbox.try_send(Msg::Click(button, Some(id.to_owned())));
    }

    /// The text of editable tile `id` was changed.
    pub fn edited(&self, id: &str, text: String) {
        self.send(Msg::Edited(id.to_owned(), text));
    }

    /// Entry `key` of tile `id`'s menu.
    pub fn menu(&self, id: &str, key: String) {
        self.send(Msg::Menu(id.to_owned(), key));
    }

    /// Tile `id` was taken off the desktop in its menu.
    pub fn removed(&self, id: &str) {
        self.send(Msg::Removed(id.to_owned()));
    }

    /// What people did (not to be lost while the plugin is busy for a moment).
    fn send(&self, msg: Msg) {
        if let Err(e) = self.inbox.try_send(msg) {
            log::warn!("plugin {}: busy, a message was lost ({e})", self.source.title);
        }
    }

    /// Its name for people.
    pub fn title(&self) -> &str {
        &self.source.title
    }

    /// Which load it is (`Event::View`).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Stop it now (its last view stays with whoever has it).
    pub fn end(&self) {
        self.stop();
    }

    /// Its stage changed (the panels moved): ask for its view again.
    pub fn stage_changed(&self) {
        let _ = self.inbox.try_send(Msg::Tiles);
    }

    /// End this load of the plugin, its service first. The panel may hold it a little longer.
    fn stop(&self) {
        // Stops a running call too (at its next instruction). A thread stuck inside a C
        // function (a pathological pattern) cannot be stopped and stays until it returns.
        self.end.stopped.store(true, Ordering::Relaxed);
        self.end.service.close();
        let _ = self.inbox.try_send(Msg::Stop);
    }

    /// "left" or "middle".
    pub fn click(&self, button: &'static str) {
        // A thread that is busy for long gets at most INBOX waiting clicks.
        let _ = self.inbox.try_send(Msg::Click(button, None));
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.stop();
    }
}

pub type Shared = Rc<RefCell<Plugin>>;

/// The loaded plugins, by name.
#[derive(Default)]
pub struct Host {
    plugins: HashMap<String, Shared>,
    /// Names already reported as missing (reported once).
    missing: Vec<String>,
    tx: Option<Sender<Event>>,
    /// Loads so far: views from a replaced load are dropped.
    generations: Cell<u64>,
}

impl Host {
    pub fn set_sender(&mut self, tx: Sender<Event>) {
        self.tx = Some(tx);
    }

    /// Load the plugins `panel.widgets`, `[[desktop.tiles]]` and `[[screensaver.panels]]` name (a built-in widget's
    /// name is never a plugin), reload those whose file or settings changed, stop the others.
    /// New files alone (an updated package) do not cut off a running service, such as a remote
    /// desktop in use: that plugin is loaded again when its service ends (`update_due`).
    /// True when a plugin was started, restarted or stopped: panel widgets hold the
    /// plugin they show, so the panels must then be built again.
    pub fn sync(&mut self, config: &Config, lang: Lang) -> bool {
        let on_panel = |n: &str| {
            !jantar_config::BUILTIN_WIDGETS.contains(&n) && config.panel.widgets.iter().any(|w| w == n)
        };
        // A screensaver panel names a plugin when it is no built-in panel; one that is not
        // installed (the default weather panel) is left out without a word.
        // Not while the screensaver is off: its plugins would run (and poll) for nothing.
        let on_saver = |n: &str| {
            config.screensaver.after.get() > 0
                && !jantar_config::SAVER_PANELS.contains(&n)
                && config.screensaver.shown_panels().any(|(_, p)| p.panel == n)
                && jantar_xdg::dirs::find_plugin(n).is_some()
        };
        let saver_names: Vec<&str> = config
            .screensaver
            .shown_panels()
            .map(|(_, p)| p.panel.as_str())
            .filter(|n| on_saver(n))
            .collect();
        // The screensaver shows the plugin's tile, as the desktop does.
        let on_desktop = |n: &str| config.desktop.tiles.iter().any(|t| t.plugin == n) || on_saver(n);
        // Its tiles' ids ("" for a tile without one; the screensaver shows that one too).
        let tile_ids = |n: &str| {
            let mut ids: Vec<String> = config
                .desktop
                .tiles
                .iter()
                .filter(|t| t.plugin == n)
                .map(|t| t.id.clone().unwrap_or_default())
                .chain(on_saver(n).then(String::new))
                .collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let mut wanted: Vec<&str> = config
            .panel
            .widgets
            .iter()
            .map(String::as_str)
            // On the panel a built-in widget wins over a plugin of the same name; tiles
            // have no built-ins.
            .filter(|n| !jantar_config::BUILTIN_WIDGETS.contains(n))
            .chain(config.desktop.tiles.iter().map(|t| t.plugin.as_str()))
            .chain(saver_names)
            .filter(|n| jantar_config::is_plugin_name(n))
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let before = self.plugins.len();
        self.plugins.retain(|name, p| {
            let keep = wanted.contains(&name.as_str());
            if !keep {
                p.borrow().stop();
            }
            keep
        });
        let mut changed = self.plugins.len() != before;
        for name in wanted {
            let settings = config
                .plugins
                .get(name)
                .and_then(|v| v.as_table())
                .cloned()
                .unwrap_or_default();
            let path = jantar_xdg::dirs::find_plugin(name);
            // Without a script, `command = "..."` alone makes a command widget.
            if path.is_none() && !settings.contains_key("command") {
                if !self.missing.iter().any(|m| m == name) {
                    log::warn!("panel.widgets: no widget or plugin \"{name}\" ({name}.lua not found)");
                    self.missing.push(name.to_owned());
                }
                // Its script was removed (`jantar-shell plugin remove`): stop it.
                if let Some(old) = self.plugins.remove(name) {
                    old.borrow().stop();
                    changed = true;
                }
                continue;
            }
            self.missing.retain(|m| m != name);
            let given = settings.clone();
            let source = Source {
                panel: on_panel(name),
                desktop: on_desktop(name),
                ..Source::find(name, path, settings, lang)
            };
            let ids = tile_ids(name);
            let keep = self.plugins.get(name).filter(|p| {
                let mut p = p.borrow_mut();
                let same = p.source == source;
                let updated =
                    !same && p.given == given && p.source.same_use(&source) && p.end.service.in_use();
                if updated && !p.outdated {
                    log::info!("plugin {name}: its files changed, loaded again when its service ends");
                }
                p.outdated = updated;
                same || updated
            });
            if let Some(p) = keep {
                // Tiles added or removed: told without a reload (a new note keeps the others).
                let mut p = p.borrow_mut();
                p.given = given;
                let same = p.ids.lock().is_ok_and(|now| *now == ids);
                if !same {
                    p.tiles.retain(|id, _| ids.contains(id));
                    if let Ok(mut now) = p.ids.lock() {
                        *now = ids;
                    }
                    p.send(Msg::Tiles);
                }
                continue;
            }
            // The old load's service ends before the new one could start its own.
            if let Some(old) = self.plugins.remove(name) {
                old.borrow().stop();
            }
            let plugin = self.start(name, source, given, ids, None);
            self.plugins
                .insert(name.to_owned(), Rc::new(RefCell::new(plugin)));
            changed = true;
        }
        changed
    }

    /// A load of plugin `name` for the screensaver on one monitor, apart from the one of the
    /// panel and the desktop: it runs only while the caller keeps it, and may not start
    /// programs. None when it is not installed.
    pub fn animation(
        &self,
        name: &str,
        config: &Config,
        lang: Lang,
        stage: Arc<Mutex<Stage>>,
    ) -> Option<Plugin> {
        let path = jantar_xdg::dirs::find_plugin(name)?;
        let given = config
            .plugins
            .get(name)
            .and_then(|v| v.as_table())
            .cloned()
            .unwrap_or_default();
        let source = Source::find(name, Some(path), given.clone(), lang);
        Some(self.start(name, source, given, Vec::new(), Some(stage)))
    }

    /// Start plugin `name` in a thread of its own.
    fn start(
        &self,
        name: &str,
        source: Source,
        given: toml::Table,
        ids: Vec<String>,
        stage: Option<Arc<Mutex<Stage>>>,
    ) -> Plugin {
        let (inbox, rx) = mpsc::sync_channel(INBOX);
        let ids = Arc::new(Mutex::new(ids));
        let thread_ids = ids.clone();
        let end = End::default();
        let thread_end = end.clone();
        let generation = self.generations.get() + 1;
        self.generations.set(generation);
        let (shell, own) = (self.tx.clone(), inbox.clone());
        let (thread_name, thread_source) = (name.to_owned(), source.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("plugin {name}"))
            .stack_size(jantar_lua::STACK)
            .spawn(move || {
                match Runtime::new(
                    &thread_name,
                    thread_source,
                    shell.clone(),
                    Some(own),
                    generation,
                    thread_end,
                    thread_ids.clone(),
                ) {
                    Ok(mut rt) => {
                        rt.stage = stage;
                        rt.serve(&rx);
                    }
                    Err(e) => {
                        log::error!("plugin {thread_name} turned off: {e}");
                        if let Some(tx) = shell {
                            let tiles = thread_ids.lock().map(|ids| ids.clone()).unwrap_or_default();
                            let places = std::iter::once((Place::Panel, String::new()))
                                .chain(tiles.into_iter().map(|id| (Place::Desktop, id)));
                            for (place, tile) in places {
                                let _ = tx.send(Event::View {
                                    plugin: thread_name.clone(),
                                    generation,
                                    place,
                                    tile,
                                    view: Box::new(failed_view()),
                                });
                            }
                        }
                    }
                }
            });
        let view = match spawned {
            Ok(_) => View {
                hidden: true,
                ..View::default()
            },
            Err(e) => {
                log::error!("plugin {name} turned off: no thread ({e})");
                failed_view()
            }
        };
        Plugin {
            tiles: HashMap::new(),
            waiting: view.clone(),
            view,
            ids,
            generation,
            source,
            given,
            outdated: false,
            inbox,
            end,
        }
    }

    pub fn get(&self, name: &str) -> Option<Shared> {
        self.plugins.get(name).cloned()
    }

    /// A plugin's thread sent a new view; true when it is shown (a current load).
    pub fn view_changed(
        &mut self,
        plugin: &str,
        generation: u64,
        place: Place,
        tile: String,
        view: View,
    ) -> bool {
        let Some(p) = self.plugins.get(plugin) else {
            return false;
        };
        let mut p = p.borrow_mut();
        if p.generation != generation {
            return false;
        }
        // A view of a tile removed meanwhile is dropped.
        if place == Place::Desktop && !p.ids.lock().is_ok_and(|ids| ids.contains(&tile)) {
            return false;
        }
        let current = match place {
            // (The screensaver keeps its loads itself.)
            Place::Panel | Place::Screensaver => &mut p.view,
            Place::Desktop => p.tiles.entry(tile).or_insert_with(|| View {
                hidden: true,
                ..View::default()
            }),
        };
        if *current == view {
            return false;
        }
        *current = view;
        true
    }

    /// Whether `plugin` waited for its service to end before its new files are loaded, and it
    /// has: time for `sync`.
    pub fn update_due(&self, plugin: &str) -> bool {
        self.plugins.get(plugin).is_some_and(|p| {
            let p = p.borrow();
            p.outdated && !p.end.service.in_use()
        })
    }

    /// Whether `generation` is the current load of `plugin`.
    pub fn is_current(&self, plugin: &str, generation: u64) -> bool {
        self.plugins
            .get(plugin)
            .is_some_and(|p| p.borrow().generation == generation)
    }

    pub fn time_changed(&self) {
        for p in self.plugins.values() {
            let _ = p.borrow().inbox.try_send(Msg::TimeChanged);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_lua::{MAX_ERRORS, MAX_SPAWNS, RUN_OUTPUT, run_command};
    use std::time::Duration;

    fn source(settings: &str, lang: Lang, path: Option<PathBuf>) -> Source {
        Source {
            path,
            modified: None,
            settings: toml::from_str(settings).expect("toml"),
            lang,
            panel: true,
            desktop: true,
            title: "Test".into(),
            multiple: false,
        }
    }

    fn plugin(code: &str) -> Runtime {
        let mut p = Runtime::new(
            "test",
            source("", Lang::En, None),
            None,
            None,
            0,
            End::default(),
            Arc::new(Mutex::new(vec![String::new()])),
        )
        .expect("a Lua state");
        if let Err(e) = p.start(code) {
            p.fail(&e);
        }
        p
    }

    #[test]
    fn a_plugin_describes_its_widget() {
        let p = plugin(
            r#"local p = {}
            local n = 0
            function p.view() return { text = "n=" .. n, icon = "x", dim = n > 0 } end
            function p.click(b) if b == "left" then n = n + 1 end end
            return p"#,
        );
        assert_eq!(p.view().text, "n=0");
        let mut p = p;
        p.click("left", None);
        assert_eq!(p.view().text, "n=1");
        assert!(p.view().dim);
    }

    #[test]
    fn a_board_goes_to_the_screensaver_and_the_tile() {
        let code = r##"local p = { rows = 20 }
            function p.view(place, id, board)
              if not board then return "no board" end
              local n = board.width * board.height
              return { text = place, cells = { width = board.width, height = board.height,
                data = board.mask or string.rep("0", n), colors = { ["1"] = "accent" } } }
            end
            return p"##;
        // The tile gets a board of the tiles' shape, the panel none.
        let p = plugin(code);
        assert_eq!(p.view().text, "no board");
        let tile = p.tile().cells.clone().expect("cells");
        assert_eq!((tile.width, tile.height), (66, 40));
        // On the screensaver: the monitor's, with the cells its panels cover.
        let mut p = Runtime::new(
            "test",
            Source {
                panel: false,
                desktop: false,
                ..source("", Lang::En, None)
            },
            None,
            None,
            0,
            End::default(),
            Arc::default(),
        )
        .expect("a Lua state");
        let stage = Arc::new(Mutex::new(Stage {
            size: (400, 200),
            mask: None,
        }));
        p.stage = Some(stage.clone());
        p.start(code).expect("started");
        assert_eq!(p.view().text, "screensaver");
        let first = p.view().cells.clone().expect("cells");
        assert_eq!((first.width, first.height), (40, 20));
        let mut mask = vec![b'0'; 800];
        mask[5] = b'1';
        stage.lock().expect("stage").mask = Some(mask.into());
        p.refresh_view();
        assert_ne!(p.view().cells.as_ref(), Some(&first));
        // A mask of another size (the monitor changed) is not given.
        stage.lock().expect("stage").mask = Some(vec![b'1'; 7].into());
        p.refresh_view();
        assert_eq!(p.view().cells.as_ref(), Some(&first));
    }

    #[test]
    fn the_sandbox_has_no_files_or_processes() {
        let p = plugin(
            r#"assert(io == nil and require == nil and load == nil and dofile == nil)
            assert(os.execute == nil and os.getenv == nil and os.remove == nil)
            assert(string.dump == nil and debug == nil)
            assert(type(os.date("%H")) == "string")
            return { view = function() return "ok" end }"#,
        );
        assert!(!p.failed(), "{:?}", p.view());
        assert_eq!(p.view().text, "ok");
    }

    #[test]
    fn an_endless_loop_turns_the_plugin_off() {
        let mut p = plugin(
            r#"return { view = function() return "x" end,
                        click = function() while true do end end }"#,
        );
        assert!(!p.failed());
        p.click("left", None);
        assert!(p.failed());
        assert_eq!(p.view().text, "!");
    }

    #[test]
    fn pcall_cannot_catch_the_time_limit() {
        let mut p = plugin(
            r#"return { view = function() return "x" end,
                        click = function()
                          while true do pcall(function() while true do end end) end
                        end }"#,
        );
        p.click("left", None);
        assert!(p.failed());
        // Ordinary errors are still caught.
        let p = plugin(
            r#"local ok = pcall(error, "x"); assert(not ok); return { view = function() return "ok" end }"#,
        );
        assert_eq!(p.view().text, "ok");
    }

    #[test]
    fn read_takes_regular_files_only() {
        let p = plugin(
            r#"local s, e = jantar.read("/dev/zero"); assert(s == nil and e)
            assert(jantar.read("/proc/self/stat"))
            return { view = function() return "ok" end }"#,
        );
        assert!(!p.failed(), "{:?}", p.view());
    }

    #[test]
    fn a_plugin_runs_in_its_own_thread() {
        use smithay_client_toolkit::reexports::calloop::{EventLoop, channel};
        let mut host = Host::default();
        let (tx, rx) = channel::channel::<Event>();
        host.set_sender(tx);
        let mut event_loop: EventLoop<String> = EventLoop::try_new().expect("an event loop");
        event_loop
            .handle()
            .insert_source(rx, |ev, _, text: &mut String| {
                if let channel::Event::Msg(Event::View { view, .. }) = ev {
                    *text = view.text;
                }
            })
            .expect("a source");
        let plugin = host.start(
            "t",
            source("command = \"echo threaded\"\ninterval = 0", Lang::En, None),
            toml::Table::new(),
            vec![String::new()],
            None,
        );
        // The command plugin's first view comes from its thread, after the command ran.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut text = String::new();
        while Instant::now() < deadline && text != "threaded" {
            event_loop
                .dispatch(Some(Duration::from_millis(100)), &mut text)
                .expect("dispatch");
        }
        assert_eq!(text, "threaded");
        drop(plugin);
    }

    /// Lua stops deep C recursion with an error; the plugin's stack holds until then.
    #[test]
    fn deep_recursion_fits_the_stack() {
        let done = std::thread::Builder::new()
            .stack_size(jantar_lua::STACK)
            .spawn(|| {
                let mut p = plugin(
                    r#"local t = setmetatable({}, { __tostring = function(x) print(x) return "" end })
                    return { view = function() return "x" end, click = function() print(t) end }"#,
                );
                p.click("left", None);
            })
            .expect("a thread")
            .join();
        // Lua ends the recursion at its C limit; the thread (and the shell) survive.
        assert!(done.is_ok(), "{done:?}");
    }

    #[test]
    fn pcall_cannot_catch_the_memory_limit() {
        let mut p = plugin(
            r#"return { view = function() return "x" end,
                        click = function() pcall(string.rep, "x", 1e8) end }"#,
        );
        p.click("left", None);
        assert!(p.failed());
    }

    #[test]
    fn quick_clicks_on_a_launcher_do_not_turn_it_off() {
        let mut p = plugin(
            r#"return { view = function() return "x" end,
                        click = function() assert(jantar.spawn("true") ~= nil) end }"#,
        );
        for _ in 0..3 * MAX_SPAWNS {
            p.click("left", None);
        }
        assert!(!p.failed());
    }

    #[test]
    fn stopping_ends_a_running_call() {
        let mut p = plugin(
            r#"return { view = function() return "x" end, click = function() while true do end end }"#,
        );
        p.engine.stop();
        let t = Instant::now();
        p.click("left", None);
        assert!(p.failed());
        assert!(t.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn too_much_memory_turns_the_plugin_off() {
        let mut p = plugin(
            r#"local t = {}
            return { click = function() for i = 1, 1e7 do t[i] = ("x"):rep(64) .. i end end }"#,
        );
        p.click("left", None);
        assert!(p.failed());
    }

    #[test]
    fn errors_in_a_row_turn_the_plugin_off() {
        let mut p =
            plugin(r#"return { view = function() return "a" end, click = function() error("no") end }"#);
        for _ in 0..MAX_ERRORS - 1 {
            p.click("left", None);
            assert!(!p.failed());
        }
        p.click("left", None);
        assert!(p.failed());
    }

    #[test]
    fn a_syntax_error_shows_the_mark() {
        let p = plugin("return {");
        assert!(p.failed());
        assert_eq!(p.view().text, "!");
    }

    #[test]
    fn timers_fire_when_due() {
        let mut p = plugin(
            r#"local s = "wait"
            jantar.timer(0, function() s = "done" end)
            return { view = function() return s end }"#,
        );
        let at = p.next_update().expect("a timer");
        p.run_due(at - Duration::from_millis(1));
        assert_eq!(p.view().text, "wait");
        p.run_due(at);
        assert_eq!(p.view().text, "done");
        assert!(p.next_update().is_none());
    }

    #[test]
    fn settings_reach_init() {
        let mut p = Runtime::new(
            "test",
            source("command = \"echo hi\"\nlist = [1, 2]", Lang::Pl, None),
            None,
            None,
            0,
            End::default(),
            Arc::new(Mutex::new(vec![String::new()])),
        )
        .expect("a Lua state");
        p.start(
            r#"local c
            return { init = function(cfg) c = cfg.command .. #cfg.list .. jantar.lang() end,
                     view = function() return c end }"#,
        )
        .expect("start");
        assert_eq!(p.view().text, "echo hi2pl");
    }

    #[test]
    fn commands_are_limited() {
        let sh = |c: &str| vec!["/bin/sh".into(), "-c".into(), c.to_owned()];
        let (out, code) = run_command(&sh("echo hello; exit 3"), RUN_OUTPUT);
        assert_eq!((out.as_str(), code), ("hello\n", Some(3)));
        let (out, _) = run_command(&sh("yes"), RUN_OUTPUT);
        assert_eq!(out.len(), RUN_OUTPUT);
        let (_, code) = run_command(&["/nonexistent/program".into()], RUN_OUTPUT);
        assert_eq!(code, None);
    }

    #[test]
    fn a_view_has_charts_and_lines() {
        let p = plugin(
            r#"return { view = function(place)
                return { text = place, value = 1.5, graph = { -1, 0.5, 2, 0 / 0 },
                         title = "T", lines = { "a", "b" } }
            end }"#,
        );
        let v = p.view();
        assert_eq!(v.text, "panel");
        assert_eq!(v.value, Some(1.0));
        assert_eq!(v.graph, vec![0.0, 0.5, 1.0]);
        assert_eq!((v.title.as_str(), v.lines.len()), ("T", 2));
        let long = plugin(
            r#"local g = {} for i = 1, 500 do g[i] = i / 500 end
            return { view = function() return { text = string.rep("x", 1000), graph = g } end }"#,
        );
        assert_eq!(long.view().graph.len(), MAX_GRAPH);
        assert_eq!(long.view().graph.last(), Some(&1.0));
        assert_eq!(long.view().text.chars().count(), MAX_TEXT);
    }

    #[test]
    fn a_note_view_has_body_color_and_menu() {
        let p = plugin(
            r##"return { view = function()
                return { body = "line 1\nline 2", editable = true, background = "#f6e27a",
                         menu = { { "pink", "Pink" }, { "bad" }, "nope" } }
            end }"##,
        );
        let v = p.view();
        assert_eq!(v.body, "line 1\nline 2");
        assert!(v.editable);
        assert_eq!(v.background.map(|c| (c.r, c.g, c.b)), Some((0xf6, 0xe2, 0x7a)));
        assert_eq!(v.menu, vec![("pink".to_owned(), "Pink".to_owned())]);
        assert!(!v.bare);
        let bare = plugin(r#"return { view = function() return { title = false, body = "x" } end }"#);
        assert!(bare.view().bare && bare.view().title.is_empty());
        let bad = plugin(r#"return { view = function() return { background = "yellow" } end }"#);
        assert_eq!(bad.view().background, None);
    }

    #[test]
    fn each_tile_has_its_own_view_and_calls() {
        let ids = Arc::new(Mutex::new(vec!["a".to_owned(), "b".to_owned()]));
        let mut p = Runtime::new(
            "test",
            source("", Lang::En, None),
            None,
            None,
            0,
            End::default(),
            ids.clone(),
        )
        .expect("a Lua state");
        p.start(
            r#"local p, said = {}, {}
            function p.view(place, id) return { text = place .. ":" .. tostring(id), lines = { said[id or ""] } } end
            function p.click(button, id) said[id or ""] = "click " .. button end
            function p.edited(text, id) said[id] = "edited " .. text end
            function p.menu(key, id) said[id] = "menu " .. key end
            function p.removed(id) said.removed = id end
            return p"#,
        )
        .expect("starts");
        assert_eq!(p.view().text, "panel:nil");
        assert_eq!(p.tiles["a"].text, "desktop:a");
        assert_eq!(p.tiles["b"].text, "desktop:b");
        p.click("left", Some("a".into()));
        p.tile_call("edited", "hello".into(), "b".into());
        assert_eq!(p.tiles["a"].lines, vec!["click left"]);
        assert_eq!(p.tiles["b"].lines, vec!["edited hello"]);
        p.tile_call("menu", "pink".into(), "a".into());
        assert_eq!(p.tiles["a"].lines, vec!["menu pink"]);
        // A tile taken away: its view is forgotten, without a reload.
        *ids.lock().expect("ids") = vec!["a".to_owned()];
        p.removed("b".into());
        assert!(!p.tiles.contains_key("b"));
        assert_eq!(p.tiles["a"].lines, vec!["menu pink"]);
    }

    #[test]
    fn data_files_stay_in_the_plugins_directory() {
        let dir = std::env::temp_dir().join(format!("jantar-plugin-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut p = plugin("return {}");
        p.engine.set_data_dir(dir.join("test"));
        let run = |p: &mut Runtime, code: &str| -> Result<(), String> {
            p.engine.lua().load(code).exec().map_err(|e| e.to_string())
        };
        run(
            &mut p,
            r#"assert(jantar.load("n1.txt") == nil)
            assert(jantar.save("n1.txt", "zażółć\ngęślą"))
            assert(jantar.load("n1.txt") == "zażółć\ngęślą")
            assert(jantar.save("n1.txt", "second"))
            assert(jantar.load("n1.txt") == "second")
            assert(jantar.delete("n1.txt"))
            assert(not jantar.delete("n1.txt"))
            assert(jantar.load("n1.txt") == nil)"#,
        )
        .expect("save, load and delete");
        for bad in ["../x", ".hidden", "a/b", "", "x y"] {
            let e = run(&mut p, &format!("jantar.save({bad:?}, 'x')")).expect_err(bad);
            assert!(e.contains("bad file name"), "{e}");
        }
        let e = run(&mut p, "jantar.save('big', string.rep('x', 65537))").expect_err("too big");
        assert!(e.contains("64 KiB"), "{e}");
        assert!(!dir.join("big").exists() && !dir.join("x").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_list_and_fetch() {
        let dir = std::env::temp_dir().join(format!("jantar-plugin-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        for name in ["b", "a"] {
            std::fs::write(dir.join(name), "").expect("a file");
        }
        let code = r#"
            local v, err = jantar.json('{"t": 21.5, "n": 3, "list": [1, "x"], "ok": true}')
            assert(err == nil and v.t == 21.5 and tostring(v.n) == "3" and v.list[2] == "x" and v.ok)
            local bad, e = jantar.json("{")
            assert(bad == nil and type(e) == "string")
            local names = assert(jantar.list(DIR))
            assert(#names == 2 and names[1] == "a" and names[2] == "b")
            assert(jantar.list(DIR .. "/missing") == nil)
            assert(not pcall(jantar.fetch, "http://example.com", function() end))
            assert(not pcall(jantar.fetch, "file:///etc/passwd", function() end))
            assert(not pcall(jantar.fetch, "https://a b", function() end))
            return { view = function() return "ok" end }"#
            .replace("DIR", &format!("{:?}", dir.display().to_string()));
        let p = plugin(&code);
        std::fs::remove_dir_all(&dir).ok();
        assert!(!p.failed(), "{:?}", p.view());
    }

    /// Taken off the panel, or loaded again: its service is killed at once, although the
    /// panel still holds the plugin.
    #[test]
    fn a_service_never_outlives_its_plugin() {
        let mut host = Host::default();
        let config = |widgets: &str, n: u8| {
            let text = format!(
                "[panel]\nwidgets = [{widgets}]\n[plugins.serves]\ncommand = \"true\"\ninterval = {n}\n"
            );
            jantar_config::parse(&text).expect("a configuration").config
        };
        let load = |host: &mut Host, n| {
            assert!(host.sync(&config("\"serves\"", n), Lang::En));
            let p = host.get("serves").expect("the plugin");
            assert!(p.borrow().end.service.start("exec sleep 300", |_| {}));
            p
        };
        let first = load(&mut host, 10);
        let second = load(&mut host, 20);
        let running = |p: &Shared| p.borrow().end.service.running();
        assert!(!running(&first) && running(&second), "other settings: a new load");
        assert!(!host.sync(&config("\"serves\"", 20), Lang::En) && running(&second));
        assert!(host.sync(&config("", 20), Lang::En));
        assert!(!running(&second), "off the panel");
        assert!(!second.borrow().end.service.start("true", |_| {}), "for good");
    }

    /// An updated package does not cut off a running service; other settings still do.
    #[test]
    fn new_files_wait_for_a_running_service() {
        let mut host = Host::default();
        let config = |n: u8| {
            let text = format!(
                "[panel]\nwidgets = [\"serves\"]\n[plugins.serves]\ncommand = \"true\"\ninterval = {n}\n"
            );
            jantar_config::parse(&text).expect("a configuration").config
        };
        assert!(host.sync(&config(10), Lang::En));
        let old = host.get("serves").expect("the plugin");
        assert!(old.borrow().end.service.start("exec sleep 300", |_| {}));
        // As if the file had been another one when it was loaded.
        old.borrow_mut().source.modified = Some(SystemTime::UNIX_EPOCH);
        assert!(!host.sync(&config(10), Lang::En), "kept");
        assert!(old.borrow().end.service.running() && !host.update_due("serves"));
        // Ended, but the plugin tries again: its state must not be lost.
        old.borrow().end.service.pause();
        assert!(!host.update_due("serves") && !host.sync(&config(10), Lang::En));
        old.borrow().end.service.stop();
        assert!(host.update_due("serves"));
        assert!(host.sync(&config(10), Lang::En), "loaded again once it ended");
        assert!(!host.update_due("serves"));

        let old = host.get("serves").expect("the plugin");
        assert!(old.borrow().end.service.start("exec sleep 300", |_| {}));
        old.borrow_mut().source.modified = Some(SystemTime::UNIX_EPOCH);
        assert!(!host.sync(&config(10), Lang::En) && old.borrow().end.service.running());
        assert!(host.sync(&config(20), Lang::En), "other settings do not wait");
        assert!(!old.borrow().end.service.running());
    }

    /// The plugins installed with Jantar load and show something sensible here.
    #[test]
    fn bundled_plugins_work() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/plugins");
        let load = |name: &str| {
            let path = Some(dir.join(name).join("plugin.lua"));
            let mut rt = Runtime::new(
                name,
                source("interval = 1", Lang::Pl, path),
                None,
                None,
                0,
                End::default(),
                Arc::new(Mutex::new(vec![String::new()])),
            )
            .expect("a Lua state");
            rt.load();
            rt
        };
        for name in ["cpu", "battery"] {
            let text = std::fs::read_to_string(dir.join(name).join("plugin.toml")).expect("plugin.toml");
            let m = Manifest::parse(&text).expect("a valid plugin.toml");
            assert!(
                m.shows_on(jantar_config::plugin_manifest::Place::Desktop) && !m.title.is_empty(),
                "{name}"
            );
        }
        let mut cpu = load("cpu");
        assert!(!cpu.failed());
        assert!(cpu.view().hidden, "no load before the second sample");
        let at = cpu.next_update().expect("a timer");
        // /proc/stat counts in 10 ms steps.
        std::thread::sleep(Duration::from_millis(50));
        cpu.run_due(at);
        let text = &cpu.view().text;
        assert!(text.starts_with("CPU ") && text.ends_with('%'), "{text}");
        let tile = cpu.tile();
        assert!(tile.text.ends_with('%') && tile.value.is_some(), "{tile:?}");
        let battery = load("battery");
        assert!(!battery.failed());
        let v = battery.view();
        assert!(v.hidden || v.text.starts_with("Bat. "), "{v:?}");
        let t = battery.tile();
        assert!(v.hidden == t.hidden && (t.hidden || t.value.is_some()), "{t:?}");
        // The jantar-remote package's: by default no network address and no autostart.
        let dir = dir.join("../remote");
        let text = std::fs::read_to_string(dir.join("plugin.toml")).expect("plugin.toml");
        let defaults = Manifest::parse(&text)
            .expect("a valid plugin.toml")
            .merged(&toml::Table::new());
        assert_eq!(defaults["address"].as_str(), Some(""));
        assert_eq!(defaults["autostart"].as_bool(), Some(false));
        let code = std::fs::read_to_string(dir.join("plugin.lua")).expect("plugin.lua");
        cpu.engine.lua().load(code).exec().expect("a script that loads");
    }
}
