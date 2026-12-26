//! Jantar's Lua plugin engine, shared by the shell (panel widgets, desktop tiles) and
//! amber (columns, the F3 viewer).
//!
//! An [`Engine`] is one plugin's sandboxed Lua state. Its owner runs it in a thread of
//! its own, so the program's event loop never runs Lua: a plugin stuck anywhere (an
//! endless loop, a slow pattern inside a C function, a file that does not answer) stops
//! only itself. The state has only `string`, `table`, `math`, `utf8` and
//! `os.date/time/clock/difftime`; no files except `jantar.read`, no modules, no bytecode.
//! Each call has an instruction budget that `pcall` cannot catch and the state a memory
//! limit; a plugin over a limit, or failing again and again, is turned off. Commands run
//! in threads of their own, with a time and an output limit.
//!
//! The `jantar` table gives `timer(seconds, fn)`, `run(command, fn(output, code))`,
//! `fetch(url, fn(body, error))`, `spawn(command)`, `read(path)`,
//! `read_bytes(path, offset, length)`, `list(dir)`,
//! `json(text)`, `save(name, text)`, `load(name)`, `delete(name)`, `log(...)` and
//! `lang()`. What the program shows (views, columns) is the owner's part: it calls the
//! plugin's functions through [`Engine::call`] and [`Engine::call_with`].

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};

use jantar_config::Lang;

pub use mlua;

/// Instructions between two budget checks.
const HOOK_EVERY: u32 = 1000;
/// Budget checks per call: 5 million instructions, a few tens of milliseconds.
const BUDGET: u32 = 5000;
/// Memory of one plugin's Lua state.
pub const MEMORY: usize = 8 << 20;
/// Errors in a row that turn a plugin off.
pub const MAX_ERRORS: u32 = 5;
/// Pending timers and commands of one plugin.
pub const MAX_TIMERS: usize = 32;
pub const MAX_RUNS: usize = 4;
/// A command's time and output limits.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(10);
pub const RUN_OUTPUT: usize = 64 << 10;
/// Bytes `jantar.read` returns at most.
pub const READ_LIMIT: u64 = 64 << 10;
/// The shortest timer: no busy loops.
const MIN_TIMER: f64 = 0.1;
/// Programs `jantar.spawn` may start within [`SPAWN_WINDOW`].
pub const MAX_SPAWNS: usize = 5;
pub const SPAWN_WINDOW: Duration = Duration::from_secs(10);
/// Stack for a plugin's thread: as large as the main thread's (only reserved address
/// space); Lua stops C recursion at 200 levels, mlua callback frames are large.
pub const STACK: usize = 8 << 20;
/// The most `jantar.save` writes to one file, and the most files a plugin keeps.
pub const SAVE_LIMIT: usize = 64 << 10;
pub const MAX_FILES: usize = 1000;
/// At most this many bytes from `jantar.fetch`, and names from `jantar.list`.
const FETCH_LIMIT: usize = 256 * 1024;
const FETCH_LIMIT_TEXT: &str = "262144";
const MAX_LIST: usize = 1024;

/// The error of a call that used up its budget (or was stopped).
pub const TIME_LIMIT: &str = "plugin took too long";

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

/// A command started by `jantar.run` or `jantar.fetch` ended.
#[derive(Debug)]
pub struct Done {
    pub id: u64,
    pub output: String,
    pub code: Option<i32>,
}

/// Where a finished command goes: the plugin's thread, which hands it to
/// [`Engine::finish`]. Called from the command's own thread.
pub type DoneSink = Arc<dyn Fn(Done) + Send + Sync>;

/// Starts a program for `jantar.spawn` (a `sh -c` command), in the owner's way.
pub type SpawnSink = Box<dyn Fn(String) + Send>;

/// The one long-running program a plugin may own (`jantar.service`), such as a server.
///
/// It lives as long as the load of the plugin that started it, never longer: it is killed
/// with its process group when the plugin stops it, is turned off, reloaded or removed
/// ([`Service::close`]), and by the kernel when the thread that started it ends, so also
/// when the owner crashes (then only the program itself, so a command should `exec` it).
/// SIGKILL, so that it cannot be ignored.
#[derive(Clone, Default)]
pub struct Service(Arc<Mutex<Slot>>);

#[derive(Default)]
struct Slot {
    child: Option<(u64, Child)>,
    started: u64,
    /// Nothing may start any more.
    closed: bool,
    /// It is stopped only to be started again (`jantar.service_stop(true)`).
    pausing: bool,
}

impl Service {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start `command` (`sh -c`); `ended` gets its exit code if it ends by itself. False
    /// when one is running already, the service is closed or it did not start.
    pub fn start(&self, command: &str, ended: impl FnOnce(Option<i32>) + Send + 'static) -> bool {
        let mut slot = self.slot();
        if slot.closed || slot.child.is_some() {
            return false;
        }
        // setpriv asks the kernel for the kill; without it nothing starts. The parent is
        // checked after that: it may have died just before.
        let spawned = Command::new("setpriv")
            .args(["--pdeathsig", "KILL", "--", "sh", "-c"])
            .arg(format!("[ \"$PPID\" = \"$0\" ] || exit 1\n{command}"))
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        let child = match spawned {
            Ok(c) => c,
            Err(e) => {
                log::warn!("a plugin's service did not start (setpriv): {e}");
                return false;
            }
        };
        slot.started += 1;
        slot.pausing = false;
        let id = slot.started;
        let pid = rustix::process::Pid::from_child(&child);
        slot.child = Some((id, child));
        drop(slot);
        let service = self.clone();
        // Waits for the end without reaping, so the process id stays its own until the
        // rest of its group is killed.
        let waiter = std::thread::Builder::new()
            .name("jantar-plugin-service".into())
            .spawn(move || {
                use rustix::process::{WaitId, WaitIdOptions, waitid};
                let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
                while matches!(waitid(WaitId::Pid(pid), options), Err(rustix::io::Errno::INTR)) {}
                let mut slot = service.slot();
                // Not when it was stopped: then it is reaped there.
                if let Some((_, mut child)) = slot.child.take_if(|(now, _)| *now == id) {
                    kill_group(&child);
                    let status = child.wait().ok();
                    drop(slot);
                    ended(status.and_then(|s| s.code()));
                }
            });
        if let Err(e) = waiter {
            log::error!("cannot start a thread for a plugin's service: {e}");
            self.stop();
            return false;
        }
        true
    }

    /// Kill the program now; true when one was running. Its `ended` is not called.
    pub fn stop(&self) -> bool {
        self.end(false)
    }

    /// Kill the program and let no other start: the plugin's load is over.
    pub fn close(&self) {
        self.end(true);
    }

    fn end(&self, close: bool) -> bool {
        let mut slot = self.slot();
        slot.closed |= close;
        slot.pausing = false;
        let Some((_, mut child)) = slot.child.take() else {
            return false;
        };
        kill_group(&child);
        drop(slot);
        // Reaped elsewhere: the caller may be the shell's event loop.
        let _ = std::thread::Builder::new()
            .name("jantar-plugin-reap".into())
            .spawn(move || child.wait());
        true
    }

    /// [`Self::stop`], but the plugin will start it again by itself: until then it counts as
    /// in use.
    pub fn pause(&self) -> bool {
        let was = self.stop();
        self.slot().pausing = true;
        was
    }

    pub fn running(&self) -> bool {
        self.slot().child.is_some()
    }

    /// Running, or stopped only for a moment ([`Self::pause`]).
    pub fn in_use(&self) -> bool {
        let slot = self.slot();
        slot.child.is_some() || (slot.pausing && !slot.closed)
    }
}

/// Kill a child (not yet waited for, so the id is still its own) and its process group.
fn kill_group(child: &Child) {
    if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
}

/// What an engine is made with.
pub struct Options {
    /// The plugin's name, in the log and its data directory.
    pub name: String,
    pub lang: Lang,
    /// Its own data directory (`jantar.save`); see [`data_dir`].
    pub data: Option<PathBuf>,
    /// Set by the owner when it drops the plugin: the next instruction stops the call.
    pub stopped: Arc<AtomicBool>,
    /// `jantar.spawn`; None: counted, not started.
    pub spawn: Option<SpawnSink>,
    /// `jantar.run` and `jantar.fetch`; None: they start nothing (tests).
    pub done: Option<DoneSink>,
    /// `jantar.service`; None: this owner has no services.
    pub service: Option<Service>,
}

impl Options {
    /// Options for plugin `name` with its usual data directory, nothing else wired.
    pub fn new(name: &str, lang: Lang) -> Self {
        Self {
            name: name.to_owned(),
            lang,
            data: data_dir(name),
            stopped: Arc::default(),
            spawn: None,
            done: None,
            service: None,
        }
    }
}

/// Plugin `name`'s data directory: `$XDG_DATA_HOME/jantar/plugin-data/<name>`.
pub fn data_dir(name: &str) -> Option<PathBuf> {
    jantar_xdg::dirs::data_home().map(|d| d.join("jantar/plugin-data").join(name))
}

/// What a background command is for: `jantar.run` or `jantar.fetch`.
#[derive(Debug, Clone, Copy)]
enum Job {
    Run,
    Fetch,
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
    spawn: Option<SpawnSink>,
    done: Option<DoneSink>,
    data: Option<PathBuf>,
    service: Option<Service>,
    /// Which command id and function get the service's end.
    service_ended: Option<(u64, Function)>,
}

/// Instruction budget left for the current call.
struct Budget(Cell<u32>);

/// Set by the owner when it drops the plugin: the next instruction stops the call.
struct Stopped(Arc<AtomicBool>);

/// One plugin's Lua state and what it returned (its module).
pub struct Engine {
    name: String,
    lua: Lua,
    module: Option<Table>,
    errors: u32,
}

impl Engine {
    /// A sandboxed state, with nothing loaded yet.
    pub fn new(options: Options) -> Result<Self, String> {
        let lua = sandbox().map_err(|e| format!("cannot create a Lua state: {e}"))?;
        lua.set_app_data(Stopped(options.stopped));
        lua.set_app_data(State {
            name: options.name.clone(),
            lang: options.lang,
            timers: Vec::new(),
            runs: HashMap::new(),
            next_run: 0,
            spawns: VecDeque::new(),
            spawn: options.spawn,
            done: options.done,
            data: options.data,
            service: options.service,
            service_ended: None,
        });
        Ok(Self {
            name: options.name,
            lua,
            module: None,
            errors: 0,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The Lua state (to call what the owner's part needs).
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// The table the script returned; None before a start and once turned off.
    pub fn module(&self) -> Option<&Table> {
        self.module.as_ref()
    }

    /// Turned off (or never started).
    pub fn failed(&self) -> bool {
        self.module.is_none()
    }

    /// Run the script (named `<name>.lua` in error messages), then `init(settings)`.
    pub fn start(&mut self, code: &str, settings: &toml::Table) -> Result<(), String> {
        let settings =
            toml_to_lua(&self.lua, &toml::Value::Table(settings.clone())).map_err(|e| e.to_string())?;
        self.reset_budget();
        let module: Table = self
            .lua
            .load(code)
            .set_name(format!("@{}.lua", self.name))
            .set_mode(ChunkMode::Text)
            .eval()
            .map_err(|e| e.to_string())?;
        self.module = Some(module);
        self.call("init", settings)
    }

    /// Call `module[name](args)` when it exists, with a fresh budget.
    pub fn call(&mut self, name: &str, args: impl mlua::IntoLuaMulti) -> Result<(), String> {
        self.call_with::<()>(name, args).map(|_| ())
    }

    /// Call `module[name](args)` and take what it returns; None when there is no such
    /// function (or no module).
    pub fn call_with<R: mlua::FromLuaMulti>(
        &mut self,
        name: &str,
        args: impl mlua::IntoLuaMulti,
    ) -> Result<Option<R>, String> {
        let Some(module) = &self.module else {
            return Ok(None);
        };
        let f: Option<Function> = module.get(name).map_err(|e| e.to_string())?;
        match f {
            Some(f) => {
                self.reset_budget();
                f.call::<R>(args).map(Some).map_err(|e| e.to_string())
            }
            None => Ok(None),
        }
    }

    /// Call `f` (a timer, a command's callback) with a fresh budget.
    pub fn invoke(&mut self, f: &Function, args: impl mlua::IntoLuaMulti) -> Result<(), String> {
        self.reset_budget();
        f.call::<()>(args).map_err(|e| e.to_string())
    }

    /// A fresh instruction budget for the next call.
    pub fn reset_budget(&self) {
        if let Some(b) = self.lua.app_data_ref::<Budget>() {
            b.0.set(BUDGET);
        }
    }

    /// A call went well: the errors in a row start over.
    pub fn succeeded(&mut self) {
        self.errors = 0;
    }

    /// An error in a call: logged; a limit, or too many in a row, turns the plugin off.
    /// True when it did.
    pub fn error(&mut self, e: &str) -> bool {
        self.errors += 1;
        let limit = e.contains(TIME_LIMIT) || e.contains("not enough memory");
        if limit || self.errors >= MAX_ERRORS {
            self.fail(e);
            true
        } else {
            log::warn!("plugin {}: {e}", self.name);
            false
        }
    }

    /// Turn the plugin off: no more calls, no timers, no command callbacks.
    pub fn fail(&mut self, e: &str) {
        log::error!("plugin {} turned off: {e}", self.name);
        self.module = None;
        if let Some(mut st) = self.lua.app_data_mut::<State>() {
            st.timers.clear();
            st.runs.clear();
            st.service_ended = None;
            if let Some(service) = &st.service {
                service.close();
            }
        }
    }

    /// The earliest timer.
    pub fn next_timer(&self) -> Option<Instant> {
        let st = self.lua.app_data_ref::<State>()?;
        st.timers.iter().map(|(t, _)| *t).min()
    }

    /// The timers due at `now`, taken off the list: the owner invokes each (while the
    /// plugin is still on) and handles its result.
    pub fn take_due(&mut self, now: Instant) -> Vec<Function> {
        let Some(mut st) = self.lua.app_data_mut::<State>() else {
            return Vec::new();
        };
        let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut st.timers)
            .into_iter()
            .partition(|(t, _)| *t <= now);
        st.timers = rest;
        due.into_iter().map(|(_, f)| f).collect()
    }

    /// A command started by `jantar.run` or `jantar.fetch` ended: its callback is called.
    /// None when there was nothing to call (the plugin was turned off meanwhile).
    pub fn finish(&mut self, done: Done) -> Option<Result<(), String>> {
        let ended = self
            .lua
            .app_data_mut::<State>()
            .and_then(|mut st| st.service_ended.take_if(|(id, _)| *id == done.id));
        if let Some((_, f)) = ended.filter(|_| self.module.is_some()) {
            return Some(self.invoke(&f, done.code));
        }
        let f = self
            .lua
            .app_data_mut::<State>()
            .and_then(|mut st| st.runs.remove(&done.id));
        let (f, job) = f.filter(|_| self.module.is_some())?;
        Some(match job {
            Job::Run => self.invoke(&f, (done.output, done.code)),
            Job::Fetch => match done.code {
                Some(0) => self.invoke(&f, (Some(done.output), None::<String>)),
                _ => self.invoke(&f, (None::<String>, Some(fetch_error(done.code)))),
            },
        })
    }

    /// Stop the current and every later call (as the owner's `stopped` flag does).
    pub fn stop(&self) {
        if let Some(s) = self.lua.app_data_ref::<Stopped>() {
            s.0.store(true, Ordering::Relaxed);
        }
    }

    /// Put the plugin's data files in `dir` instead (tests).
    pub fn set_data_dir(&self, dir: PathBuf) {
        if let Some(mut st) = self.lua.app_data_mut::<State>() {
            st.data = Some(dir);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(st) = self.lua.app_data_ref::<State>()
            && let Some(service) = &st.service
        {
            service.close();
        }
    }
}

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

/// The call's budget is used up, or the owner stopped the plugin.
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

fn no_state() -> mlua::Error {
    mlua::Error::runtime("no plugin state")
}

/// The `jantar` table.
fn api(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "timer",
        lua.create_function(|lua, (seconds, f): (f64, Function)| {
            let mut st = lua.app_data_mut::<State>().ok_or_else(no_state)?;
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
            let mut st = lua.app_data_mut::<State>().ok_or_else(no_state)?;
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
            if let Some(spawn) = &st.spawn {
                spawn(command);
            }
            Ok(true)
        })?,
    )?;
    t.set(
        "service",
        lua.create_function(|lua, (command, f): (String, Function)| {
            let (service, done, id) = {
                let mut st = lua.app_data_mut::<State>().ok_or_else(no_state)?;
                let (Some(service), Some(done)) = (st.service.clone(), st.done.clone()) else {
                    return Ok(false);
                };
                let id = st.next_run;
                st.next_run += 1;
                (service, done, id)
            };
            let started = service.start(&command, move |code| {
                done(Done {
                    id,
                    output: String::new(),
                    code,
                });
            });
            if started && let Some(mut st) = lua.app_data_mut::<State>() {
                st.service_ended = Some((id, f));
            }
            Ok(started)
        })?,
    )?;
    t.set(
        "service_stop",
        lua.create_function(|lua, again: Option<bool>| {
            let mut st = lua.app_data_mut::<State>().ok_or_else(no_state)?;
            st.service_ended = None;
            let stop = if again == Some(true) {
                Service::pause
            } else {
                Service::stop
            };
            Ok(st.service.as_ref().is_some_and(stop))
        })?,
    )?;
    t.set(
        "read",
        lua.create_function(|_, path: String| {
            Ok(match read_regular(Path::new(&path)) {
                Ok(buf) => (Some(String::from_utf8_lossy(&buf).into_owned()), None),
                Err(e) => (None, Some(e.to_string())),
            })
        })?,
    )?;
    t.set(
        "read_bytes",
        lua.create_function(|lua, (path, offset, len): (String, i64, i64)| {
            if offset < 0 || !(1..=READ_LIMIT as i64).contains(&len) {
                return Err(mlua::Error::runtime(
                    "read_bytes: an offset from 0 and a length from 1 to 65536",
                ));
            }
            Ok(match read_part(Path::new(&path), offset as u64, len as u64) {
                Ok(buf) => (Some(lua.create_string(&buf)?), None),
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

/// At most [`READ_LIMIT`] bytes of a regular file: checked before opening (opening a
/// device can act), then opened without waiting and without becoming a terminal.
fn read_regular(path: &Path) -> std::io::Result<Vec<u8>> {
    read_part(path, 0, READ_LIMIT)
}

/// `len` bytes of a regular file from `offset` (fewer at its end), as [`read_regular`].
fn read_part(path: &Path, offset: u64, len: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;
    let not_regular = || std::io::Error::other("not a regular file");
    if !std::fs::metadata(path)?.is_file() {
        return Err(not_regular());
    }
    let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)?;
    if !f.metadata()?.is_file() {
        return Err(not_regular());
    }
    if offset > 0 {
        f.seek(SeekFrom::Start(offset))?;
    }
    let mut buf = Vec::new();
    f.take(len.min(READ_LIMIT)).read_to_end(&mut buf)?;
    Ok(buf)
}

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
    let st = lua.app_data_ref::<State>().ok_or_else(no_state)?;
    let dir = st
        .data
        .clone()
        .ok_or_else(|| mlua::Error::runtime("no data directory"))?;
    Ok(dir.join(name))
}

/// Write `path` whole or not at all (a new file, then renamed over the old one); a new
/// file only while the directory has fewer than MAX_FILES.
fn save_file(path: &Path, text: &[u8]) -> std::io::Result<()> {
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

/// Start `argv` for the plugin; `f` gets the result later.
fn start_job(lua: &Lua, argv: Vec<String>, limit: usize, f: Function, job: Job) -> mlua::Result<()> {
    let mut st = lua.app_data_mut::<State>().ok_or_else(no_state)?;
    if st.runs.len() >= MAX_RUNS {
        return Err(mlua::Error::runtime("too many commands running"));
    }
    let Some(done) = st.done.clone() else {
        return Ok(());
    };
    let id = st.next_run;
    st.next_run += 1;
    st.runs.insert(id, (f, job));
    drop(st);
    run_in_background(id, argv, limit, done);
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

/// A TOML value (a plugin's settings) as Lua.
pub fn toml_to_lua(lua: &Lua, v: &toml::Value) -> mlua::Result<Value> {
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

/// `argv` in a thread of its own: stdout (at most `limit` bytes) and the exit code go to
/// `done`; after [`RUN_TIMEOUT`] the process group is killed.
fn run_in_background(id: u64, argv: Vec<String>, limit: usize, done: DoneSink) {
    let sink = done.clone();
    let spawned = std::thread::Builder::new()
        .name("jantar-plugin-run".into())
        .spawn(move || {
            let (output, code) = run_command(&argv, limit);
            sink(Done { id, output, code });
        });
    if let Err(e) = spawned {
        log::error!("cannot start a thread for a plugin command: {e}");
        // The callback still runs (no output, no exit code) and frees its place.
        done(Done {
            id,
            output: String::new(),
            code: None,
        });
    }
}

/// Run `argv` now, within [`RUN_TIMEOUT`]: its stdout (at most `limit` bytes) and exit
/// code (None: it did not start, or was killed).
pub fn run_command(argv: &[String], limit: usize) -> (String, Option<i32>) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(code: &str) -> Engine {
        let mut e = Engine::new(Options::new("test", Lang::En)).expect("a Lua state");
        if let Err(err) = e.start(code, &toml::Table::new()) {
            e.fail(&err);
        }
        e
    }

    #[test]
    fn a_plugin_returns_values_to_its_owner() {
        let mut e = engine(r#"return { size = function(path, n) return #path + n end }"#);
        assert_eq!(e.call_with::<i64>("size", ("abc", 2)).expect("call"), Some(5));
        assert_eq!(e.call_with::<i64>("missing", ()).expect("call"), None);
    }

    #[test]
    fn the_sandbox_has_no_files_or_processes() {
        let mut e = engine(
            r#"return { check = function()
                assert(io == nil and require == nil and load == nil and debug == nil)
                assert(os.execute == nil and os.getenv == nil and string.dump == nil)
                assert(os.time() > 0)
            end }"#,
        );
        e.call("check", ()).expect("only the safe libraries");
    }

    #[test]
    fn an_endless_loop_is_stopped_and_pcall_cannot_catch_it() {
        let mut e = engine(r#"return { spin = function() pcall(function() while true do end end) end }"#);
        let err = e.call("spin", ()).expect_err("stopped");
        assert!(err.contains(TIME_LIMIT), "{err}");
        assert!(e.error(&err), "a limit turns the plugin off");
        assert!(e.failed());
    }

    #[test]
    fn errors_in_a_row_turn_the_plugin_off() {
        let mut e = engine(r#"return { bad = function() error("x") end }"#);
        for _ in 1..MAX_ERRORS {
            let err = e.call("bad", ()).expect_err("an error");
            assert!(!e.error(&err));
        }
        let err = e.call("bad", ()).expect_err("an error");
        assert!(e.error(&err));
    }

    #[test]
    fn stopping_ends_a_running_call() {
        let mut e = engine(r#"return { spin = function() while true do end end }"#);
        e.stop();
        let t = Instant::now();
        assert!(e.call("spin", ()).is_err());
        assert!(t.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn timers_come_due() {
        let mut e = engine(r#"return { init = function() jantar.timer(0.1, function() end) end }"#);
        let at = e.next_timer().expect("a timer");
        assert!(e.take_due(at - Duration::from_millis(1)).is_empty());
        assert_eq!(e.take_due(at).len(), 1);
        assert!(e.next_timer().is_none());
    }

    #[test]
    fn spawn_goes_to_the_owner() {
        let started = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = started.clone();
        let mut options = Options::new("test", Lang::En);
        options.spawn = Some(Box::new(move |c| seen.lock().expect("lock").push(c)));
        let mut e = Engine::new(options).expect("a Lua state");
        e.start(
            r#"return { go = function() return jantar.spawn("true") end }"#,
            &toml::Table::new(),
        )
        .expect("start");
        assert_eq!(e.call_with::<bool>("go", ()).expect("call"), Some(true));
        assert_eq!(*started.lock().expect("lock"), vec!["true".to_owned()]);
    }

    fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        for _ in 0..250 {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{what}");
    }

    /// Neither running nor a zombie.
    fn gone(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |s| s.contains(") Z "))
    }

    /// A service that writes its id and its child's to a file, then sleeps.
    fn sleeper(name: &str) -> (PathBuf, String) {
        let file = std::env::temp_dir().join(format!("jantar-service-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let f = file.display();
        let command = format!("sleep 300 & echo \"$$ $!\" >'{f}.new'; mv '{f}.new' '{f}'; wait");
        (file, command)
    }

    fn pids(file: &Path) -> Vec<String> {
        wait_for("the service runs", || file.exists());
        let text = std::fs::read_to_string(file).expect("the ids");
        let _ = std::fs::remove_file(file);
        text.split_whitespace().map(str::to_owned).collect()
    }

    fn all_gone(pids: &[String]) {
        assert_eq!(pids.len(), 2);
        wait_for("the service and its child are killed", || {
            pids.iter().all(|p| gone(p))
        });
    }

    #[test]
    fn a_service_ends_when_stopped_or_closed() {
        let service = Service::default();
        let (file, command) = sleeper("stop");
        assert!(service.start(&command, |_| panic!("a stopped service does not report")));
        assert!(!service.start("true", |_| {}), "one at a time");
        let first = pids(&file);
        assert!(service.running() && service.stop() && !service.running());
        assert!(!service.in_use());
        // Stopped to be started again: in use until it is stopped for good.
        assert!(!service.pause() && service.in_use() && !service.running());
        assert!(!service.stop() && !service.in_use());
        all_gone(&first);
        assert!(service.start(&command, |_| panic!("nor a closed one")));
        let second = pids(&file);
        service.close();
        all_gone(&second);
        assert!(!service.start("true", |_| {}), "nothing starts after close");
    }

    #[test]
    fn a_service_ends_with_the_thread_that_started_it() {
        let service = Service::default();
        let (file, command) = sleeper("thread");
        let own = service.clone();
        // The thread waits until the service runs, then ends without stopping it.
        let ids = std::thread::spawn(move || {
            assert!(own.start(&command, |_| {}));
            pids(&file)
        })
        .join()
        .expect("the thread");
        // The kernel kills the service; its child goes with the group once that is seen.
        all_gone(&ids);
    }

    fn with_service(code: &str) -> (Engine, Service, std::sync::mpsc::Receiver<Done>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let service = Service::default();
        let mut options = Options::new("test", Lang::En);
        options.service = Some(service.clone());
        options.done = Some(Arc::new(move |d| {
            let _ = tx.lock().expect("lock").send(d);
        }));
        let mut e = Engine::new(options).expect("a Lua state");
        e.start(code, &toml::Table::new()).expect("start");
        (e, service, rx)
    }

    #[test]
    fn a_service_goes_with_its_plugin() {
        let code = r#"return { init = function() ok = jantar.service("sleep 300", function() end) end,
            started = function() return ok end }"#;
        let (mut e, service, _rx) = with_service(code);
        assert_eq!(e.call_with::<bool>("started", ()).expect("call"), Some(true));
        assert!(service.running());
        e.fail("over a limit");
        assert!(!service.running(), "turned off");
        let (e, service, _rx) = with_service(code);
        assert!(service.running());
        drop(e);
        assert!(!service.running(), "dropped");
        // An owner without services (amber).
        let mut e = engine(code);
        assert_eq!(e.call_with::<bool>("started", ()).expect("call"), Some(false));
    }

    #[test]
    fn a_service_that_ends_reports_its_code() {
        let (mut e, service, rx) = with_service(
            r#"local got
            return { init = function() jantar.service("exit 3", function(c) got = c end) end,
                got = function() return got end }"#,
        );
        let done = rx.recv_timeout(Duration::from_secs(5)).expect("the end");
        assert!(!service.running());
        e.finish(done).expect("a callback").expect("it ran");
        assert_eq!(e.call_with::<i64>("got", ()).expect("call"), Some(3));
    }

    #[test]
    fn commands_reach_their_callback() {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let mut options = Options::new("test", Lang::En);
        options.done = Some(Arc::new(move |d| {
            let _ = tx.lock().expect("lock").send(d);
        }));
        let mut e = Engine::new(options).expect("a Lua state");
        e.start(
            r#"local got
            return {
              init = function() jantar.run("echo hi; exit 2", function(o, c) got = o .. c end) end,
              got = function() return got end,
            }"#,
            &toml::Table::new(),
        )
        .expect("start");
        let done = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the command ended");
        e.finish(done).expect("a callback").expect("it ran");
        assert_eq!(
            e.call_with::<String>("got", ()).expect("call"),
            Some("hi\n2".into())
        );
    }

    #[test]
    fn read_bytes_gives_binary_parts() {
        let path = std::env::temp_dir().join(format!("jantar-lua-bytes-{}", std::process::id()));
        std::fs::write(&path, [0u8, 1, 2, 0xff, 4, 5]).expect("write");
        let mut e = engine(
            r#"return { part = function(p, o, n)
                local b, err = jantar.read_bytes(p, o, n)
                if not b then return err end
                local out = {}
                for i = 1, #b do out[i] = tostring(b:byte(i)) end
                return table.concat(out, ",")
            end }"#,
        );
        let part = |e: &mut Engine, o: i64, n: i64| {
            e.call_with::<String>("part", (path.to_string_lossy().into_owned(), o, n))
        };
        assert_eq!(part(&mut e, 2, 3).expect("call"), Some("2,255,4".into()));
        assert_eq!(part(&mut e, 4, 100).expect("call"), Some("4,5".into()));
        assert_eq!(part(&mut e, 10, 1).expect("call"), Some(String::new()));
        assert!(part(&mut e, -1, 1).is_err());
        assert!(part(&mut e, 0, 70_000).is_err());
        assert_eq!(
            e.call_with::<String>("part", ("/dev/null", 0, 1)).expect("call"),
            Some("not a regular file".into())
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn data_names_stay_in_their_directory() {
        assert!(is_data_name("notes-1.txt"));
        for bad in ["", ".hidden", "../x", "a/b", &"x".repeat(65)] {
            assert!(!is_data_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn settings_reach_init() {
        let mut e = Engine::new(Options::new("test", Lang::Pl)).expect("a Lua state");
        let settings: toml::Table = toml::from_str("city = \"Gdańsk\"\nn = [1, 2]").expect("toml");
        e.start(
            r#"local s
            return {
              init = function(cfg) s = cfg.city .. #cfg.n .. jantar.lang() end,
              get = function() return s end,
            }"#,
            &settings,
        )
        .expect("start");
        assert_eq!(
            e.call_with::<String>("get", ()).expect("call"),
            Some("Gdańsk2pl".into())
        );
    }
}
