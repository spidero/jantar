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
//! `read(path)`, `save(name, text)`, `load(name)`, `delete(name)`, `log(...)` and `lang()`.
//!
//! A plugin with `multiple = true` in its plugin.toml may have several desktop tiles,
//! each with an id: `view("desktop", id)`, `click(button, id)`, `edited(text, id)` (an
//! `editable` tile's text was changed), `menu(key, id)` (an entry of the view's `menu`)
//! and `removed(id)` (the tile was taken off the desktop in its menu).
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
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use mlua::chunk::ChunkMode;
use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};
use smithay_client_toolkit::reexports::calloop::channel::Sender;

use jantar_config::plugin_manifest::{Manifest, Place};
use jantar_config::{Color, Config, Lang};

/// Instructions between two budget checks.
const HOOK_EVERY: u32 = 1000;
/// Budget checks per call: 5 million instructions, a few tens of milliseconds.
const BUDGET: u32 = 5000;
/// Memory of one plugin's Lua state.
const MEMORY: usize = 8 << 20;
/// Errors in a row that turn a plugin off.
const MAX_ERRORS: u32 = 5;
/// Pending timers and commands of one plugin.
const MAX_TIMERS: usize = 32;
const MAX_RUNS: usize = 4;
/// A command's time and output limits.
const RUN_TIMEOUT: Duration = Duration::from_secs(10);
const RUN_OUTPUT: usize = 64 << 10;
/// Bytes `jantar.read` returns at most.
const READ_LIMIT: u64 = 64 << 10;
/// The shortest timer: no busy loops.
const MIN_TIMER: f64 = 0.1;
/// Programs `jantar.spawn` may start within [`SPAWN_WINDOW`].
const MAX_SPAWNS: usize = 5;
const SPAWN_WINDOW: Duration = Duration::from_secs(10);
/// Stack of a plugin's thread: as large as the main thread's (only reserved address
/// space); Lua stops C recursion at 200 levels, mlua callback frames are large.
const STACK: usize = 8 << 20;
/// Messages waiting for a plugin's thread (clicks beyond it are dropped).
const INBOX: usize = 64;

/// `pcall` and `xpcall` that pass a used-up budget on: a plugin cannot catch the error
/// that stops it.
const PCALL_GUARD: &str = r#"
return function(killed)
  local pcall, xpcall, error = pcall, xpcall, error
  local function check(ok, ...)
    if killed() then error("plugin took too long", 0) end
    -- The memory limit turns the plugin off too.
    if not ok and (...) == "not enough memory" then error("not enough memory", 0) end
    return ok, ...
  end
  _G.pcall = function(...) return check(pcall(...)) end
  _G.xpcall = function(...) return check(xpcall(...)) end
end
"#;

/// The `command` plugin: a widget from `[plugins.<name>] command = "..."` alone.
const COMMAND_PLUGIN: &str = include_str!("plugins/command.lua");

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
        view: View,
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
    /// A command started with `jantar.run` ended.
    Ran {
        id: u64,
        output: String,
        code: Option<i32>,
    },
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
}

/// Shared state of a plugin's Lua functions (Lua's app data).
struct State {
    name: String,
    lang: Lang,
    timers: Vec<(Instant, Function)>,
    runs: HashMap<u64, (Function, Job)>,
    next_run: u64,
    /// When `jantar.spawn` started programs lately.
    spawns: VecDeque<Instant>,
    /// To the shell's event loop.
    shell: Option<Sender<Event>>,
    /// To this plugin's thread (commands' results).
    inbox: Option<mpsc::SyncSender<Msg>>,
    generation: u64,
    /// Its own data directory (`jantar.save`): `$XDG_DATA_HOME/jantar/plugin-data/<name>`.
    data: Option<PathBuf>,
}

/// Instruction budget left for the current call.
struct Budget(Cell<u32>);

/// Set by the shell when it drops the plugin: the next instruction stops the call.
struct Stopped(Arc<AtomicBool>);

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

/// The view of a plugin that is turned off.
fn failed_view() -> View {
    View {
        text: "!".into(),
        dim: true,
        ..View::default()
    }
}

/// A plugin's Lua side, owned by its thread.
struct Runtime {
    name: String,
    lua: Lua,
    module: Option<Table>,
    view: View,
    /// The views of its desktop tiles, by tile id ("" for a tile without one).
    tiles: BTreeMap<String, View>,
    /// The tile ids the shell shows now (it changes them without a reload).
    ids: Arc<Mutex<Vec<String>>>,
    errors: u32,
    source: Source,
}

impl Runtime {
    /// A sandboxed state for plugin `name`, with nothing loaded yet.
    fn new(
        name: &str,
        source: Source,
        shell: Option<Sender<Event>>,
        inbox: Option<mpsc::SyncSender<Msg>>,
        generation: u64,
        stopped: Arc<AtomicBool>,
        ids: Arc<Mutex<Vec<String>>>,
    ) -> Result<Self, String> {
        let lua = sandbox().map_err(|e| format!("cannot create a Lua state: {e}"))?;
        lua.set_app_data(Stopped(stopped));
        lua.set_app_data(State {
            name: name.to_owned(),
            lang: source.lang,
            timers: Vec::new(),
            runs: HashMap::new(),
            next_run: 0,
            spawns: VecDeque::new(),
            shell,
            inbox,
            generation,
            data: jantar_xdg::dirs::data_home().map(|d| d.join("jantar/plugin-data").join(name)),
        });
        Ok(Self {
            name: name.to_owned(),
            lua,
            module: None,
            view: View {
                hidden: true,
                ..View::default()
            },
            tiles: BTreeMap::new(),
            ids,
            errors: 0,
            source,
        })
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
        let settings = toml_to_lua(&self.lua, &toml::Value::Table(self.source.settings.clone()))
            .map_err(|e| e.to_string())?;
        self.reset_budget();
        let module: Table = self
            .lua
            .load(code)
            .set_name(format!("@{}.lua", self.name))
            .set_mode(ChunkMode::Text)
            .eval()
            .map_err(|e| e.to_string())?;
        self.module = Some(module);
        self.call("init", settings)?;
        self.refresh_view();
        Ok(())
    }

    /// Call `module[name](args)` when it exists, with a fresh budget.
    fn call(&mut self, name: &str, args: impl mlua::IntoLuaMulti) -> Result<(), String> {
        let Some(module) = &self.module else {
            return Ok(());
        };
        let f: Option<Function> = module.get(name).map_err(|e| e.to_string())?;
        match f {
            Some(f) => self.invoke(&f, args),
            None => Ok(()),
        }
    }

    /// A fresh instruction budget for the next call.
    fn reset_budget(&self) {
        if let Some(b) = self.lua.app_data_ref::<Budget>() {
            b.0.set(BUDGET);
        }
    }

    fn invoke(&mut self, f: &Function, args: impl mlua::IntoLuaMulti) -> Result<(), String> {
        self.reset_budget();
        f.call::<()>(args).map_err(|e| e.to_string())
    }

    /// After a call: count the error or read the new view.
    fn after(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.errors = 0;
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
        let Some(module) = self.module.clone() else {
            return;
        };
        let ids = self.tile_ids();
        // Views of tiles that are gone are forgotten.
        self.tiles.retain(|id, _| ids.contains(id));
        let panel = self.source.panel.then(|| (Place::Panel, String::new()));
        let tiles = ids.into_iter().map(|id| (Place::Desktop, id));
        for (place, id) in panel.into_iter().chain(tiles) {
            let view = (|| -> Result<View, String> {
                let f: Option<Function> = module.get("view").map_err(|e| e.to_string())?;
                let Some(f) = f else {
                    return Ok(View::default());
                };
                self.reset_budget();
                let name = match place {
                    Place::Panel => "panel",
                    Place::Desktop => "desktop",
                };
                let tile = (!id.is_empty()).then_some(id.as_str());
                let v: Value = f.call((name, tile)).map_err(|e| e.to_string())?;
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
            Place::Panel => (&mut self.view, false),
            Place::Desktop => {
                let new = !self.tiles.contains_key(tile);
                (self.tiles.entry(tile.to_owned()).or_default(), new)
            }
        };
        if !new && view == *current {
            return;
        }
        *current = view.clone();
        if let Some(st) = self.lua.app_data_ref::<State>()
            && let Some(tx) = &st.shell
        {
            let _ = tx.send(Event::View {
                plugin: self.name.clone(),
                generation: st.generation,
                place,
                tile: tile.to_owned(),
                view,
            });
        }
    }

    /// An error in a call: logged; a limit, or too many in a row, turns the plugin off.
    fn error(&mut self, e: &str) {
        self.errors += 1;
        let limit = e.contains(TIME_LIMIT) || e.contains("not enough memory");
        if limit || self.errors >= MAX_ERRORS {
            self.fail(e);
        } else {
            log::warn!("plugin {}: {e}", self.name);
        }
    }

    /// Turn the plugin off: no more calls, its widget shows "!".
    fn fail(&mut self, e: &str) {
        log::error!("plugin {} turned off: {e}", self.name);
        self.module = None;
        if let Some(mut st) = self.lua.app_data_mut::<State>() {
            st.timers.clear();
            st.runs.clear();
        }
        self.set_view(Place::Panel, "", failed_view());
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
        self.module.is_none()
    }

    /// The earliest timer.
    fn next_update(&self) -> Option<Instant> {
        let st = self.lua.app_data_ref::<State>()?;
        st.timers.iter().map(|(t, _)| *t).min()
    }

    /// Run the timers due at `now`.
    fn run_due(&mut self, now: Instant) {
        let due: Vec<Function> = {
            let Some(mut st) = self.lua.app_data_mut::<State>() else {
                return;
            };
            let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut st.timers)
                .into_iter()
                .partition(|(t, _)| *t <= now);
            st.timers = rest;
            due.into_iter().map(|(_, f)| f).collect()
        };
        for f in due {
            if self.module.is_none() {
                break;
            }
            let r = self.invoke(&f, ());
            self.after(r);
        }
    }

    fn click(&mut self, button: &str, tile: Option<String>) {
        let r = self.call("click", (button.to_owned(), tile.filter(|t| !t.is_empty())));
        self.after(r);
    }

    /// `name(arg, tile)`: edited, menu.
    fn tile_call(&mut self, name: &str, arg: String, tile: String) {
        let tile = (!tile.is_empty()).then_some(tile);
        let r = self.call(name, (arg, tile));
        self.after(r);
    }

    fn removed(&mut self, tile: String) {
        let tile = (!tile.is_empty()).then_some(tile);
        let r = self.call("removed", tile);
        self.after(r);
    }

    fn time_changed(&mut self) {
        let r = self.call("time_changed", ());
        self.after(r);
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
                Ok(Msg::Ran { id, output, code }) => self.ran(id, output, code),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.run_due(Instant::now());
        }
        log::debug!("plugin {} stopped", self.name);
    }

    /// A command started by `jantar.run` ended.
    fn ran(&mut self, id: u64, output: String, code: Option<i32>) {
        let f = self
            .lua
            .app_data_mut::<State>()
            .and_then(|mut st| st.runs.remove(&id));
        if let Some((f, job)) = f.filter(|_| self.module.is_some()) {
            let r = match job {
                Job::Run => self.invoke(&f, (output, code)),
                Job::Fetch => match code {
                    Some(0) => self.invoke(&f, (Some(output), None::<String>)),
                    _ => self.invoke(&f, (None::<String>, Some(fetch_error(code)))),
                },
            };
            self.after(r);
        }
    }
}

const TIME_LIMIT: &str = "plugin took too long";

/// A Lua state with the safe libraries only, the instruction budget and the memory limit.
fn sandbox() -> mlua::Result<Lua> {
    let libs = StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH | StdLib::OS;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    lua.set_app_data(Budget(Cell::new(BUDGET)));
    let killed = lua.create_function(|lua, ()| Ok(used_up(lua)))?;
    lua.load(PCALL_GUARD)
        .set_name("=pcall guard")
        .set_mode(ChunkMode::Text)
        .eval::<Function>()?
        .call::<()>(killed)?;
    let g = lua.globals();
    // No files, no modules, no bytecode, no access to the process.
    for name in [
        "dofile",
        "loadfile",
        "load",
        "require",
        "collectgarbage",
        "debug",
        "io",
        "package",
    ] {
        g.raw_set(name, Value::Nil)?;
    }
    let os: Table = g.get("os")?;
    for name in [
        "execute",
        "exit",
        "getenv",
        "remove",
        "rename",
        "tmpname",
        "setlocale",
    ] {
        os.raw_set(name, Value::Nil)?;
    }
    let string: Table = g.get("string")?;
    string.raw_set("dump", Value::Nil)?;
    g.raw_set(
        "print",
        lua.create_function(|lua, args: mlua::MultiValue| log_args(lua, args))?,
    )?;
    g.raw_set("jantar", api(&lua)?)?;
    lua.set_memory_limit(MEMORY)?;
    lua.set_hook(HookTriggers::new().every_nth_instruction(HOOK_EVERY), |lua, _| {
        if let Some(b) = lua.app_data_ref::<Budget>() {
            b.0.set(b.0.get().saturating_sub(1));
        }
        if used_up(lua) {
            Err(mlua::Error::runtime(TIME_LIMIT))
        } else {
            Ok(VmState::Continue)
        }
    })?;
    Ok(lua)
}

/// The call's budget is used up, or the shell stopped the plugin.
fn used_up(lua: &Lua) -> bool {
    lua.app_data_ref::<Budget>().is_some_and(|b| b.0.get() == 0)
        || lua
            .app_data_ref::<Stopped>()
            .is_some_and(|s| s.0.load(Ordering::Relaxed))
}

fn log_args(lua: &Lua, args: mlua::MultiValue) -> mlua::Result<()> {
    let text: Vec<String> = args
        .iter()
        .map(|v| v.to_string().unwrap_or_else(|_| format!("{v:?}")))
        .collect();
    let name = lua
        .app_data_ref::<State>()
        .map(|s| s.name.clone())
        .unwrap_or_default();
    log::info!("plugin {name}: {}", text.join(" "));
    Ok(())
}

/// The `jantar` table.
fn api(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "timer",
        lua.create_function(|lua, (seconds, f): (f64, Function)| {
            let mut st = lua
                .app_data_mut::<State>()
                .ok_or_else(|| mlua::Error::runtime("no plugin state"))?;
            if st.timers.len() >= MAX_TIMERS {
                return Err(mlua::Error::runtime("too many timers"));
            }
            if !seconds.is_finite() {
                return Err(mlua::Error::runtime("timer: seconds must be a number"));
            }
            let at = Instant::now() + Duration::from_secs_f64(seconds.clamp(MIN_TIMER, 86_400.0 * 366.0));
            st.timers.push((at, f));
            Ok(())
        })?,
    )?;
    t.set(
        "run",
        lua.create_function(|lua, (command, f): (String, Function)| {
            let argv = vec!["/bin/sh".into(), "-c".into(), command];
            start_job(lua, argv, RUN_OUTPUT, f, Job::Run)
        })?,
    )?;
    t.set(
        "fetch",
        lua.create_function(|lua, (url, f): (String, Function)| {
            if !url.starts_with("https://") || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(mlua::Error::runtime("fetch: only https:// addresses"));
            }
            let argv = [
                "curl",
                "-fsSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "3",
                "--max-time",
                "15",
                "--max-filesize",
                FETCH_LIMIT_TEXT,
                "--",
                &url,
            ]
            .map(String::from)
            .to_vec();
            start_job(lua, argv, FETCH_LIMIT, f, Job::Fetch)
        })?,
    )?;
    t.set(
        "list",
        lua.create_function(|lua, dir: String| {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(e) => return Ok((None, Some(e.to_string()))),
            };
            let mut names: Vec<String> = entries
                .filter_map(Result::ok)
                .take(MAX_LIST * 4)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names.truncate(MAX_LIST);
            Ok((Some(lua.create_sequence_from(names)?), None))
        })?,
    )?;
    t.set(
        "json",
        lua.create_function(|lua, text: String| match jantar_xdg::json::parse(&text) {
            Ok(v) => Ok((json_to_lua(lua, v)?, None)),
            Err(e) => Ok((Value::Nil, Some(e))),
        })?,
    )?;
    t.set(
        "spawn",
        lua.create_function(|lua, command: String| {
            let mut st = lua
                .app_data_mut::<State>()
                .ok_or_else(|| mlua::Error::runtime("no plugin state"))?;
            let now = Instant::now();
            while st
                .spawns
                .front()
                .is_some_and(|t| now.duration_since(*t) > SPAWN_WINDOW)
            {
                st.spawns.pop_front();
            }
            // Over the limit (e.g. quick clicks): dropped, not an error of the plugin.
            if st.spawns.len() >= MAX_SPAWNS {
                log::warn!(
                    "plugin {}: not started, too many programs lately: {command:?}",
                    st.name
                );
                return Ok(false);
            }
            st.spawns.push_back(now);
            if let Some(tx) = &st.shell {
                let _ = tx.send(Event::Spawn {
                    plugin: st.name.clone(),
                    generation: st.generation,
                    command,
                });
            }
            Ok(true)
        })?,
    )?;
    t.set(
        "read",
        lua.create_function(|_, path: String| {
            use std::os::unix::fs::OpenOptionsExt;
            let mut text = String::new();
            // Regular files only: checked before opening (opening a device can act), then
            // opened without waiting and without becoming a terminal.
            let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
            let read = std::fs::metadata(&path)
                .and_then(|m| {
                    if m.is_file() {
                        Ok(())
                    } else {
                        Err(std::io::Error::other("not a regular file"))
                    }
                })
                .and_then(|()| {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(flags.bits() as i32)
                        .open(&path)
                })
                .and_then(|f| {
                    if !f.metadata()?.is_file() {
                        return Err(std::io::Error::other("not a regular file"));
                    }
                    let mut buf = Vec::new();
                    f.take(READ_LIMIT).read_to_end(&mut buf)?;
                    text = String::from_utf8_lossy(&buf).into_owned();
                    Ok(())
                });
            Ok(match read {
                Ok(()) => (Some(text), None),
                Err(e) => (None, Some(e.to_string())),
            })
        })?,
    )?;
    t.set(
        "save",
        lua.create_function(|lua, (name, text): (String, mlua::LuaString)| {
            let text = text.as_bytes();
            if text.len() > SAVE_LIMIT {
                return Err(mlua::Error::runtime("save: more than 64 KiB"));
            }
            let path = data_file(lua, &name)?;
            Ok(match save_file(&path, &text) {
                Ok(()) => (true, None),
                Err(e) => (false, Some(e.to_string())),
            })
        })?,
    )?;
    t.set(
        "load",
        lua.create_function(|lua, name: String| {
            let path = data_file(lua, &name)?;
            let read = std::fs::File::open(&path).and_then(|f| {
                let mut buf = Vec::new();
                f.take(SAVE_LIMIT as u64).read_to_end(&mut buf)?;
                Ok(String::from_utf8_lossy(&buf).into_owned())
            });
            Ok(match read {
                Ok(text) => (Some(text), None),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, None),
                Err(e) => (None, Some(e.to_string())),
            })
        })?,
    )?;
    t.set(
        "delete",
        lua.create_function(|lua, name: String| {
            let path = data_file(lua, &name)?;
            Ok(match std::fs::remove_file(&path) {
                Ok(()) => true,
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        log::warn!("cannot delete {}: {e}", path.display());
                    }
                    false
                }
            })
        })?,
    )?;
    t.set(
        "log",
        lua.create_function(|lua, args: mlua::MultiValue| log_args(lua, args))?,
    )?;
    t.set(
        "lang",
        lua.create_function(|lua, ()| {
            let lang = lua.app_data_ref::<State>().map_or(Lang::En, |s| s.lang);
            Ok(lang.code())
        })?,
    )?;
    Ok(t)
}

/// The most `jantar.save` writes to one file, and the most files a plugin keeps.
const SAVE_LIMIT: usize = 64 << 10;
const MAX_FILES: usize = 1000;

/// A data file name: 1-64 letters, digits, `.`, `-` and `_`, not starting with a dot.
fn is_data_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The path of the plugin's data file `name`.
fn data_file(lua: &Lua, name: &str) -> mlua::Result<PathBuf> {
    if !is_data_name(name) {
        return Err(mlua::Error::runtime(format!(
            "bad file name \"{name}\" (letters, digits, '.', '-' and '_')"
        )));
    }
    let st = lua
        .app_data_ref::<State>()
        .ok_or_else(|| mlua::Error::runtime("no plugin state"))?;
    let dir = st
        .data
        .clone()
        .ok_or_else(|| mlua::Error::runtime("no data directory"))?;
    Ok(dir.join(name))
}

/// Write `path` whole or not at all (a new file, then renamed over the old one); a new
/// file only while the directory has fewer than MAX_FILES.
fn save_file(path: &std::path::Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("no directory"))?;
    std::fs::create_dir_all(dir)?;
    if !path.exists() && std::fs::read_dir(dir)?.count() >= MAX_FILES {
        return Err(std::io::Error::other("too many files"));
    }
    let tmp = dir.join(format!(
        ".{}.new",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// What a background command is for: `jantar.run` or `jantar.fetch`.
#[derive(Debug, Clone, Copy)]
enum Job {
    Run,
    Fetch,
}

/// At most this many bytes from `jantar.fetch`, and names from `jantar.list`.
const FETCH_LIMIT: usize = 256 * 1024;
const FETCH_LIMIT_TEXT: &str = "262144";
const MAX_LIST: usize = 1024;

/// Start `argv` for the plugin; `f` gets the result later.
fn start_job(lua: &Lua, argv: Vec<String>, limit: usize, f: Function, job: Job) -> mlua::Result<()> {
    let mut st = lua
        .app_data_mut::<State>()
        .ok_or_else(|| mlua::Error::runtime("no plugin state"))?;
    if st.runs.len() >= MAX_RUNS {
        return Err(mlua::Error::runtime("too many commands running"));
    }
    let Some(inbox) = st.inbox.clone() else {
        return Ok(());
    };
    let id = st.next_run;
    st.next_run += 1;
    st.runs.insert(id, (f, job));
    drop(st);
    run_in_background(id, argv, limit, inbox);
    Ok(())
}

/// Why a fetch failed, from curl's exit code.
fn fetch_error(code: Option<i32>) -> String {
    match code {
        None => "fetch failed (curl missing, or over the time or size limit)".into(),
        Some(6) => "cannot resolve the host".into(),
        Some(7) => "cannot connect".into(),
        Some(22) => "the server answered with an error".into(),
        Some(28) => "timed out".into(),
        Some(63) => "answer too large".into(),
        Some(c) => format!("fetch failed (curl {c})"),
    }
}

/// A parsed JSON value as Lua: objects and arrays become tables, `null` nil.
fn json_to_lua(lua: &Lua, v: jantar_xdg::json::Json) -> mlua::Result<Value> {
    use jantar_xdg::json::Json;
    Ok(match v {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(b),
        // Whole numbers as integers, so that `tostring` shows "3", not "3.0".
        Json::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Value::Integer(n as i64),
        Json::Number(n) => Value::Number(n),
        Json::String(s) => Value::String(lua.create_string(&s)?),
        Json::Array(items) => {
            let t = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.into_iter().enumerate() {
                t.raw_set(i + 1, json_to_lua(lua, item)?)?;
            }
            Value::Table(t)
        }
        Json::Object(fields) => {
            let t = lua.create_table_with_capacity(0, fields.len())?;
            for (k, item) in fields {
                t.raw_set(k, json_to_lua(lua, item)?)?;
            }
            Value::Table(t)
        }
    })
}

/// `argv` in a thread of its own: stdout (at most `limit` bytes) and the exit code go back
/// to the plugin's thread; after [`RUN_TIMEOUT`] the process group is killed.
fn run_in_background(id: u64, argv: Vec<String>, limit: usize, inbox: mpsc::SyncSender<Msg>) {
    let tx = inbox.clone();
    let spawned = std::thread::Builder::new()
        .name("jantar-plugin-run".into())
        .spawn(move || {
            let (output, code) = run_command(&argv, limit);
            let _ = tx.send(Msg::Ran { id, output, code });
        });
    if let Err(e) = spawned {
        log::error!("cannot start a thread for a plugin command: {e}");
        // The callback still runs (no output, no exit code) and frees its place.
        let _ = inbox.send(Msg::Ran {
            id,
            output: String::new(),
            code: None,
        });
    }
}

fn run_command(argv: &[String], limit: usize) -> (String, Option<i32>) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let Some((program, args)) = argv.split_first() else {
        return (String::new(), None);
    };
    let command = argv.last().map(String::as_str).unwrap_or_default();
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            log::warn!("plugin command {command:?} did not start: {e}");
            return (String::new(), None);
        }
    };
    let kill = |pid: u32| {
        if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    };
    let deadline = Instant::now() + RUN_TIMEOUT;
    let mut out = Vec::new();
    let mut killed = false;
    if let Some(mut stdout) = child.stdout.take() {
        let mut buf = [0u8; 4096];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ts = Timespec {
                tv_sec: left.as_secs() as i64,
                tv_nsec: i64::from(left.subsec_nanos()),
            };
            let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
            match poll(&mut fds, Some(&ts)) {
                Ok(0) => {
                    killed = true;
                    break;
                }
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => break,
            }
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    out.extend_from_slice(&buf[..n]);
                    if out.len() >= limit {
                        out.truncate(limit);
                        killed = true;
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
    // Output closed: wait for the exit, still within the time limit.
    let code = loop {
        if killed {
            kill(child.id());
            break child.wait().ok().and_then(|s| s.code());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => killed = true,
            Err(_) => break None,
        }
    };
    if killed {
        log::warn!("plugin command {command:?} stopped (over {RUN_TIMEOUT:?} or {limit} bytes)");
    }
    (String::from_utf8_lossy(&out).into_owned(), code)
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
            }
        }
        other => View {
            text: clip(other.to_string()?),
            ..View::default()
        },
    })
}

fn toml_to_lua(lua: &Lua, v: &toml::Value) -> mlua::Result<Value> {
    Ok(match v {
        toml::Value::String(s) => Value::String(lua.create_string(s)?),
        toml::Value::Integer(i) => Value::Integer(*i),
        toml::Value::Float(f) => Value::Number(*f),
        toml::Value::Boolean(b) => Value::Boolean(*b),
        toml::Value::Datetime(d) => Value::String(lua.create_string(d.to_string())?),
        toml::Value::Array(a) => {
            let t = lua.create_table()?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, toml_to_lua(lua, x)?)?;
            }
            Value::Table(t)
        }
        toml::Value::Table(m) => {
            let t = lua.create_table()?;
            for (k, x) in m {
                t.raw_set(k.as_str(), toml_to_lua(lua, x)?)?;
            }
            Value::Table(t)
        }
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
    inbox: mpsc::SyncSender<Msg>,
    stopped: Arc<AtomicBool>,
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

    /// "left" or "middle".
    pub fn click(&self, button: &'static str) {
        // A thread that is busy for long gets at most INBOX waiting clicks.
        let _ = self.inbox.try_send(Msg::Click(button, None));
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        // Stops a running call too (at its next instruction). A thread stuck inside a C
        // function (a pathological pattern) cannot be stopped and stays until it returns.
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.inbox.try_send(Msg::Stop);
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
    generations: u64,
}

impl Host {
    pub fn set_sender(&mut self, tx: Sender<Event>) {
        self.tx = Some(tx);
    }

    /// Load the plugins `panel.widgets`, `[[desktop.tiles]]` and `[[screensaver.panels]]` name (a built-in widget's
    /// name is never a plugin), reload those whose file or settings changed, stop the others.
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
        self.plugins.retain(|name, _| wanted.contains(&name.as_str()));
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
                changed |= self.plugins.remove(name).is_some();
                continue;
            }
            self.missing.retain(|m| m != name);
            // A folder plugin's plugin.toml gives defaults to its settings, and its name.
            let (settings, title, multiple) =
                match path.as_deref().and_then(jantar_xdg::dirs::plugin_manifest) {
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
            let source = Source {
                path,
                modified,
                settings,
                lang,
                panel: on_panel(name),
                desktop: on_desktop(name),
                title: if title.is_empty() { name.to_owned() } else { title },
                multiple,
            };
            let ids = tile_ids(name);
            if let Some(p) = self.plugins.get(name)
                && p.borrow().source == source
            {
                // Tiles added or removed: told without a reload (a new note keeps the others).
                let mut p = p.borrow_mut();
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
            self.generations += 1;
            let plugin = self.start(name, source, ids);
            self.plugins
                .insert(name.to_owned(), Rc::new(RefCell::new(plugin)));
            changed = true;
        }
        changed
    }

    /// Start plugin `name` in a thread of its own.
    fn start(&self, name: &str, source: Source, ids: Vec<String>) -> Plugin {
        let (inbox, rx) = mpsc::sync_channel(INBOX);
        let ids = Arc::new(Mutex::new(ids));
        let thread_ids = ids.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let thread_stopped = stopped.clone();
        let generation = self.generations;
        let (shell, own) = (self.tx.clone(), inbox.clone());
        let (thread_name, thread_source) = (name.to_owned(), source.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("plugin {name}"))
            .stack_size(STACK)
            .spawn(move || {
                match Runtime::new(
                    &thread_name,
                    thread_source,
                    shell.clone(),
                    Some(own),
                    generation,
                    thread_stopped,
                    thread_ids.clone(),
                ) {
                    Ok(rt) => rt.serve(&rx),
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
                                    view: failed_view(),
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
            inbox,
            stopped,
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
            Place::Panel => &mut p.view,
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
            Arc::default(),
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
            vec![String::new()],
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
            .stack_size(STACK)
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
        if let Some(s) = p.lua.app_data_ref::<Stopped>() {
            s.0.store(true, Ordering::Relaxed);
        }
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
            Arc::default(),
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
            Arc::default(),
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
        if let Some(mut st) = p.lua.app_data_mut::<State>() {
            st.data = Some(dir.join("test"));
        }
        let run = |p: &mut Runtime, code: &str| -> Result<(), String> {
            p.lua.load(code).exec().map_err(|e| e.to_string())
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
                Arc::default(),
                Arc::new(Mutex::new(vec![String::new()])),
            )
            .expect("a Lua state");
            rt.load();
            rt
        };
        for name in ["cpu", "battery"] {
            let text = std::fs::read_to_string(dir.join(name).join("plugin.toml")).expect("plugin.toml");
            let m = Manifest::parse(&text).expect("a valid plugin.toml");
            assert!(m.shows_on(Place::Desktop) && !m.title.is_empty(), "{name}");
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
    }
}
