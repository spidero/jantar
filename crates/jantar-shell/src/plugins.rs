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
//! `read(path)`, `log(...)` and `lang()`.
//!
//! Isolation: every plugin has its own Lua state on the event loop's thread, with only
//! `string`, `table`, `math`, `utf8` and `os.date/time/clock/difftime`; no files except
//! `jantar.read`, no modules, no bytecode. Each call into a plugin has an instruction
//! budget and the state a memory limit; a plugin over a limit, or failing again and
//! again, is turned off (its widget shows "!"). Commands run in a thread of their own,
//! with a time and an output limit, and their results come back through the event loop.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use mlua::chunk::ChunkMode;
use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};
use smithay_client_toolkit::reexports::calloop::channel::Sender;

use jantar_config::{Config, Lang};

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

/// The `command` plugin: a widget from `[plugins.<name>] command = "..."` alone.
const COMMAND_PLUGIN: &str = include_str!("plugins/command.lua");

/// What plugins ask of the shell, through the event loop.
#[derive(Debug)]
pub enum Event {
    /// A command started with `jantar.run` ended.
    Ran {
        plugin: String,
        id: u64,
        output: String,
        code: Option<i32>,
    },
    /// A plugin set a timer: the shell's timer must be re-armed.
    Timers,
    /// Start a program (`jantar.spawn`), through `sh -c`.
    Spawn(String),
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
}

/// Shared state of a plugin's Lua functions (Lua's app data).
struct State {
    name: String,
    lang: Lang,
    timers: Vec<(Instant, Function)>,
    runs: HashMap<u64, Function>,
    next_run: u64,
    tx: Option<Sender<Event>>,
}

/// Instruction budget left for the current call.
struct Budget(Cell<u32>);

/// Where a plugin's code came from and what it was given: a change reloads it.
#[derive(PartialEq)]
struct Source {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    settings: toml::Table,
    lang: Lang,
}

pub struct Plugin {
    pub name: String,
    lua: Lua,
    module: Option<Table>,
    view: View,
    /// Bumped whenever the view changes; widgets compare it with what they drew.
    version: u64,
    errors: u32,
    source: Source,
}

impl Plugin {
    fn load(name: &str, source: Source, tx: Option<Sender<Event>>) -> Self {
        let code = match &source.path {
            Some(path) => {
                std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
            }
            None => Ok(COMMAND_PLUGIN.to_owned()),
        };
        let lua = sandbox().unwrap_or_else(|e| {
            log::error!("plugin {name}: cannot create a Lua state: {e}");
            Lua::new_with(StdLib::NONE, LuaOptions::default()).unwrap_or_else(|_| Lua::new())
        });
        lua.set_app_data(State {
            name: name.to_owned(),
            lang: source.lang,
            timers: Vec::new(),
            runs: HashMap::new(),
            next_run: 0,
            tx,
        });
        lua.set_app_data(Budget(Cell::new(BUDGET)));
        let mut plugin = Self {
            name: name.to_owned(),
            lua,
            module: None,
            view: View::default(),
            version: 0,
            errors: 0,
            source,
        };
        match code.and_then(|code| plugin.start(&code)) {
            Ok(()) => log::info!("plugin {name} loaded"),
            Err(e) => plugin.fail(&e),
        }
        plugin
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

    fn refresh_view(&mut self) {
        let Some(module) = self.module.clone() else {
            return;
        };
        let view = (|| -> Result<View, String> {
            let f: Option<Function> = module.get("view").map_err(|e| e.to_string())?;
            let Some(f) = f else {
                return Ok(View::default());
            };
            self.reset_budget();
            let v: Value = f.call(()).map_err(|e| e.to_string())?;
            view_from(v).map_err(|e| e.to_string())
        })();
        match view {
            Ok(v) => self.set_view(v),
            Err(e) => self.error(&e),
        }
    }

    fn set_view(&mut self, view: View) {
        if view != self.view {
            self.view = view;
            self.version += 1;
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
        self.set_view(View {
            text: "!".into(),
            icon: None,
            dim: true,
            hidden: false,
        });
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    #[cfg(test)]
    pub fn failed(&self) -> bool {
        self.module.is_none()
    }

    /// The earliest timer.
    pub fn next_update(&self) -> Option<Instant> {
        let st = self.lua.app_data_ref::<State>()?;
        st.timers.iter().map(|(t, _)| *t).min()
    }

    /// Run the timers due at `now`.
    pub fn run_due(&mut self, now: Instant) {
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

    pub fn click(&mut self, button: &str) {
        let r = self.call("click", button.to_owned());
        self.after(r);
    }

    pub fn time_changed(&mut self) {
        let r = self.call("time_changed", ());
        self.after(r);
    }

    /// A command started by `jantar.run` ended.
    fn ran(&mut self, id: u64, output: String, code: Option<i32>) {
        let f = self
            .lua
            .app_data_mut::<State>()
            .and_then(|mut st| st.runs.remove(&id));
        if let Some(f) = f.filter(|_| self.module.is_some()) {
            let r = self.invoke(&f, (output, code));
            self.after(r);
        }
    }
}

const TIME_LIMIT: &str = "plugin took too long";

/// A Lua state with the safe libraries only, the instruction budget and the memory limit.
fn sandbox() -> mlua::Result<Lua> {
    let libs = StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH | StdLib::OS;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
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
        let left = lua.app_data_ref::<Budget>().map(|b| {
            let left = b.0.get().saturating_sub(1);
            b.0.set(left);
            left
        });
        if left == Some(0) {
            Err(mlua::Error::runtime(TIME_LIMIT))
        } else {
            Ok(VmState::Continue)
        }
    })?;
    Ok(lua)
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
            if let Some(tx) = &st.tx {
                let _ = tx.send(Event::Timers);
            }
            Ok(())
        })?,
    )?;
    t.set(
        "run",
        lua.create_function(|lua, (command, f): (String, Function)| {
            let mut st = lua
                .app_data_mut::<State>()
                .ok_or_else(|| mlua::Error::runtime("no plugin state"))?;
            if st.runs.len() >= MAX_RUNS {
                return Err(mlua::Error::runtime("too many commands running"));
            }
            let Some(tx) = st.tx.clone() else {
                return Ok(());
            };
            let id = st.next_run;
            st.next_run += 1;
            st.runs.insert(id, f);
            let plugin = st.name.clone();
            drop(st);
            run_in_background(plugin, id, command, tx);
            Ok(())
        })?,
    )?;
    t.set(
        "spawn",
        lua.create_function(|lua, command: String| {
            if let Some(tx) = lua.app_data_ref::<State>().and_then(|s| s.tx.clone()) {
                let _ = tx.send(Event::Spawn(command));
            }
            Ok(())
        })?,
    )?;
    t.set(
        "read",
        lua.create_function(|_, path: String| {
            let mut text = String::new();
            let read = std::fs::File::open(&path).and_then(|f| {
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
        "log",
        lua.create_function(|lua, args: mlua::MultiValue| log_args(lua, args))?,
    )?;
    t.set(
        "lang",
        lua.create_function(|lua, ()| {
            Ok(match lua.app_data_ref::<State>().map(|s| s.lang) {
                Some(Lang::Pl) => "pl",
                _ => "en",
            })
        })?,
    )?;
    Ok(t)
}

/// `sh -c command` in a thread of its own: stdout (at most [`RUN_OUTPUT`]) and the exit
/// code go back to the event loop; after [`RUN_TIMEOUT`] the process group is killed.
fn run_in_background(plugin: String, id: u64, command: String, tx: Sender<Event>) {
    let spawned = std::thread::Builder::new()
        .name("jantar-plugin-run".into())
        .spawn(move || {
            let (output, code) = run_command(&command);
            let _ = tx.send(Event::Ran {
                plugin,
                id,
                output,
                code,
            });
        });
    if let Err(e) = spawned {
        log::error!("cannot start a thread for a plugin command: {e}");
    }
}

fn run_command(command: &str) -> (String, Option<i32>) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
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
                    if out.len() >= RUN_OUTPUT {
                        out.truncate(RUN_OUTPUT);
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
        log::warn!("plugin command {command:?} stopped (over {RUN_TIMEOUT:?} or {RUN_OUTPUT} bytes)");
    }
    (String::from_utf8_lossy(&out).into_owned(), code)
}

/// A view from what `view()` returned.
fn view_from(v: Value) -> mlua::Result<View> {
    Ok(match v {
        Value::Nil => View {
            hidden: true,
            ..View::default()
        },
        Value::Table(t) => View {
            text: t.get::<Option<String>>("text")?.unwrap_or_default(),
            icon: t.get::<Option<String>>("icon")?.filter(|s| !s.is_empty()),
            dim: t.get::<Option<bool>>("dim")?.unwrap_or(false),
            hidden: false,
        },
        other => View {
            text: other.to_string()?,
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

pub type Shared = Rc<RefCell<Plugin>>;

/// The loaded plugins, by name.
#[derive(Default)]
pub struct Host {
    plugins: HashMap<String, Shared>,
    /// Names already reported as missing (reported once).
    missing: Vec<String>,
    tx: Option<Sender<Event>>,
}

impl Host {
    pub fn set_sender(&mut self, tx: Sender<Event>) {
        self.tx = Some(tx);
    }

    /// Load the plugins `panel.widgets` names (a built-in name is never a plugin), reload
    /// those whose file or settings changed, drop the others.
    pub fn sync(&mut self, config: &Config, lang: Lang) {
        let wanted: Vec<&str> = config
            .panel
            .widgets
            .iter()
            .map(String::as_str)
            .filter(|n| !jantar_config::BUILTIN_WIDGETS.contains(n) && jantar_config::is_plugin_name(n))
            .collect();
        self.plugins.retain(|name, _| wanted.contains(&name.as_str()));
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
                continue;
            }
            let modified = path
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .and_then(|m| m.modified().ok());
            let source = Source {
                path,
                modified,
                settings,
                lang,
            };
            if self
                .plugins
                .get(name)
                .is_some_and(|p| p.borrow().source == source)
            {
                continue;
            }
            let plugin = Plugin::load(name, source, self.tx.clone());
            self.plugins
                .insert(name.to_owned(), Rc::new(RefCell::new(plugin)));
        }
    }

    pub fn get(&self, name: &str) -> Option<Shared> {
        self.plugins.get(name).cloned()
    }

    /// A command ended; true when the plugin's view changed.
    pub fn ran(&mut self, plugin: &str, id: u64, output: String, code: Option<i32>) -> bool {
        let Some(p) = self.plugins.get(plugin) else {
            return false;
        };
        let mut p = p.borrow_mut();
        let before = p.version();
        p.ran(id, output, code);
        p.version() != before
    }

    pub fn time_changed(&mut self) {
        for p in self.plugins.values() {
            p.borrow_mut().time_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(code: &str) -> Plugin {
        let mut p = Plugin::load(
            "test",
            Source {
                path: None,
                modified: None,
                settings: toml::Table::new(),
                lang: Lang::En,
            },
            None,
        );
        p.module = None;
        p.errors = 0;
        p.view = View::default();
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
        let v = p.version();
        p.click("left");
        assert_eq!(p.view().text, "n=1");
        assert!(p.view().dim);
        assert!(p.version() > v);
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
        p.click("left");
        assert!(p.failed());
        assert_eq!(p.view().text, "!");
    }

    #[test]
    fn too_much_memory_turns_the_plugin_off() {
        let mut p = plugin(
            r#"local t = {}
            return { click = function() for i = 1, 1e7 do t[i] = ("x"):rep(64) .. i end end }"#,
        );
        p.click("left");
        assert!(p.failed());
    }

    #[test]
    fn errors_in_a_row_turn_the_plugin_off() {
        let mut p =
            plugin(r#"return { view = function() return "a" end, click = function() error("no") end }"#);
        for _ in 0..MAX_ERRORS - 1 {
            p.click("left");
            assert!(!p.failed());
        }
        p.click("left");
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
        let mut p = Plugin::load(
            "test",
            Source {
                path: None,
                modified: None,
                settings: toml::from_str("command = \"echo hi\"\nlist = [1, 2]").expect("toml"),
                lang: Lang::Pl,
            },
            None,
        );
        p.module = None;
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
        let (out, code) = run_command("echo hello; exit 3");
        assert_eq!((out.as_str(), code), ("hello\n", Some(3)));
        let (out, _) = run_command("yes");
        assert_eq!(out.len(), RUN_OUTPUT);
    }

    /// The plugins installed with Jantar load and show something sensible here.
    #[test]
    fn bundled_plugins_work() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/plugins");
        let load = |name: &str| {
            Plugin::load(
                name,
                Source {
                    path: Some(dir.join(format!("{name}.lua"))),
                    modified: None,
                    settings: toml::from_str("interval = 1").expect("toml"),
                    lang: Lang::Pl,
                },
                None,
            )
        };
        let mut cpu = load("cpu");
        assert!(!cpu.failed());
        assert!(cpu.view().hidden, "no load before the second sample");
        let at = cpu.next_update().expect("a timer");
        // /proc/stat counts in 10 ms steps.
        std::thread::sleep(Duration::from_millis(50));
        cpu.run_due(at);
        let text = &cpu.view().text;
        assert!(text.starts_with("CPU ") && text.ends_with('%'), "{text}");
        let battery = load("battery");
        assert!(!battery.failed());
        let v = battery.view();
        assert!(v.hidden || v.text.starts_with("Bat. "), "{v:?}");
    }
}
