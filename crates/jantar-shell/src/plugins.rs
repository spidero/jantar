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
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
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
    Click(&'static str),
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
}

/// Shared state of a plugin's Lua functions (Lua's app data).
struct State {
    name: String,
    lang: Lang,
    timers: Vec<(Instant, Function)>,
    runs: HashMap<u64, Function>,
    next_run: u64,
    /// When `jantar.spawn` started programs lately.
    spawns: VecDeque<Instant>,
    /// To the shell's event loop.
    shell: Option<Sender<Event>>,
    /// To this plugin's thread (commands' results).
    inbox: Option<mpsc::SyncSender<Msg>>,
    generation: u64,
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
}

/// The view of a plugin that is turned off.
fn failed_view() -> View {
    View {
        text: "!".into(),
        icon: None,
        dim: true,
        hidden: false,
    }
}

/// A plugin's Lua side, owned by its thread.
struct Runtime {
    name: String,
    lua: Lua,
    module: Option<Table>,
    view: View,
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
        });
        Ok(Self {
            name: name.to_owned(),
            lua,
            module: None,
            view: View {
                hidden: true,
                ..View::default()
            },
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

    /// A changed view goes to the shell.
    fn set_view(&mut self, view: View) {
        if view == self.view {
            return;
        }
        self.view = view;
        if let Some(st) = self.lua.app_data_ref::<State>()
            && let Some(tx) = &st.shell
        {
            let _ = tx.send(Event::View {
                plugin: self.name.clone(),
                generation: st.generation,
                view: self.view.clone(),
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
        self.set_view(failed_view());
    }

    #[cfg(test)]
    fn view(&self) -> &View {
        &self.view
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

    fn click(&mut self, button: &str) {
        let r = self.call("click", button.to_owned());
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
                Ok(Msg::Click(button)) => self.click(button),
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
            st.runs.insert(id, f);
            drop(st);
            run_in_background(id, command, inbox);
            Ok(())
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
        "log",
        lua.create_function(|lua, args: mlua::MultiValue| log_args(lua, args))?,
    )?;
    t.set(
        "lang",
        lua.create_function(|lua, ()| {
            let lang = lua.app_data_ref::<State>().map_or(Lang::En, |s| s.lang);
            Ok(lang.pick(["pl", "en", "de", "es", "lt", "lv", "et", "nb"]))
        })?,
    )?;
    Ok(t)
}

/// `sh -c command` in a thread of its own: stdout (at most [`RUN_OUTPUT`]) and the exit
/// code go back to the plugin's thread; after [`RUN_TIMEOUT`] the process group is killed.
fn run_in_background(id: u64, command: String, inbox: mpsc::SyncSender<Msg>) {
    let tx = inbox.clone();
    let spawned = std::thread::Builder::new()
        .name("jantar-plugin-run".into())
        .spawn(move || {
            let (output, code) = run_command(&command);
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

/// A plugin as the shell sees it: its last view and its thread.
pub struct Plugin {
    view: View,
    generation: u64,
    source: Source,
    inbox: mpsc::SyncSender<Msg>,
    stopped: Arc<AtomicBool>,
}

impl Plugin {
    pub fn view(&self) -> &View {
        &self.view
    }

    /// "left" or "middle".
    pub fn click(&self, button: &'static str) {
        // A thread that is busy for long gets at most INBOX waiting clicks.
        let _ = self.inbox.try_send(Msg::Click(button));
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

    /// Load the plugins `panel.widgets` names (a built-in name is never a plugin), reload
    /// those whose file or settings changed, stop the others.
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
            self.generations += 1;
            let plugin = self.start(name, source);
            self.plugins
                .insert(name.to_owned(), Rc::new(RefCell::new(plugin)));
        }
    }

    /// Start plugin `name` in a thread of its own.
    fn start(&self, name: &str, source: Source) -> Plugin {
        let (inbox, rx) = mpsc::sync_channel(INBOX);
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
                ) {
                    Ok(rt) => rt.serve(&rx),
                    Err(e) => {
                        log::error!("plugin {thread_name} turned off: {e}");
                        if let Some(tx) = shell {
                            let _ = tx.send(Event::View {
                                plugin: thread_name,
                                generation,
                                view: failed_view(),
                            });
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
            view,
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
    pub fn view_changed(&mut self, plugin: &str, generation: u64, view: View) -> bool {
        let Some(p) = self.plugins.get(plugin) else {
            return false;
        };
        let mut p = p.borrow_mut();
        if p.generation != generation || p.view == view {
            return false;
        }
        p.view = view;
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
        }
    }

    fn plugin(code: &str) -> Runtime {
        let mut p = Runtime::new("test", source("", Lang::En, None), None, None, 0, Arc::default())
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
        p.click("left");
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
        p.click("left");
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
        p.click("left");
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
                p.click("left");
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
        p.click("left");
        assert!(p.failed());
    }

    #[test]
    fn quick_clicks_on_a_launcher_do_not_turn_it_off() {
        let mut p = plugin(
            r#"return { view = function() return "x" end,
                        click = function() assert(jantar.spawn("true") ~= nil) end }"#,
        );
        for _ in 0..3 * MAX_SPAWNS {
            p.click("left");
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
        p.click("left");
        assert!(p.failed());
        assert!(t.elapsed() < Duration::from_millis(50));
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
        let mut p = Runtime::new(
            "test",
            source("command = \"echo hi\"\nlist = [1, 2]", Lang::Pl, None),
            None,
            None,
            0,
            Arc::default(),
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
            let path = Some(dir.join(format!("{name}.lua")));
            let mut rt = Runtime::new(
                name,
                source("interval = 1", Lang::Pl, path),
                None,
                None,
                0,
                Arc::default(),
            )
            .expect("a Lua state");
            rt.load();
            rt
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
