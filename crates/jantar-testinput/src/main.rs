//! jantar-testinput: synthetic pointer and keyboard input for scripted UI checks
//! (tools/run-nested.sh).
//!
//!   jantar-testinput [extent W H] COMMAND...
//!
//! Commands, run in order:
//!   move X Y           absolute pointer position in the output layout (logical px)
//!   click left|right|middle   press and release a button
//!   press / release left|right|middle
//!   scroll N           wheel steps (positive: down)
//!   sleep MS           wait (events are flushed first)
//!   type TEXT          type TEXT (one argument; US layout characters)
//!   key NAME           press and release a key by its keysym name (Return, Escape, Down...),
//!                      with modifiers before it: ctrl+shift+c, alt+Return, super+space
//!   down / up NAME     press or release a key, e.g. to hold it for repeat, or a modifier
//!                      (Shift_L, Control_L, Alt_L, Super_L) while the pointer moves
//!
//!   jantar-testinput window ...  a test window for drag and drop (see window.rs)
//!
//! `extent` is the size of the output layout (default 1280 720, one nested labwc output).
//! Needs zwlr_virtual_pointer_manager_v1, and zwp_virtual_keyboard_manager_v1 for keys
//! (labwc and other wlroots compositors have both).

use std::process::ExitCode;

mod window;

use std::time::{Duration, Instant};
use xkbcommon::xkb;

use smithay_client_toolkit::reexports::{
    client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_pointer::{Axis, AxisSource, ButtonState},
            wl_registry::WlRegistry,
            wl_seat::WlSeat,
        },
    },
    protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    },
    protocols_wlr::virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    },
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

struct State;

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as smithay_client_toolkit::reexports::client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);
delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);

#[derive(Debug, Clone)]
enum Cmd {
    Move(f64, f64),
    Button(u32, Option<ButtonState>),
    Sleep(u64),
    /// Wheel steps (positive: down).
    Scroll(i32),
    Type(String),
    /// Press (true) or release a key without modifiers.
    Hold(String, bool),
    Key(String),
}

fn parse(args: &[String]) -> Result<((u32, u32), Vec<Cmd>), String> {
    let mut extent = (1280, 720);
    let mut cmds = Vec::new();
    let mut it = args.iter().map(String::as_str);
    let num = |s: Option<&str>, what: &str| -> Result<f64, String> {
        s.ok_or(format!("{what}: missing number"))?
            .parse::<f64>()
            .map_err(|e| format!("{what}: {e}"))
    };
    let button = |s: Option<&str>| match s {
        Some("left") => Ok(BTN_LEFT),
        Some("right") => Ok(BTN_RIGHT),
        Some("middle") => Ok(BTN_MIDDLE),
        other => Err(format!("unknown button {other:?} (left|right|middle)")),
    };
    while let Some(word) = it.next() {
        match word {
            "extent" => extent = (num(it.next(), "extent")? as u32, num(it.next(), "extent")? as u32),
            "move" => cmds.push(Cmd::Move(num(it.next(), "move")?, num(it.next(), "move")?)),
            "click" => cmds.push(Cmd::Button(button(it.next())?, None)),
            "press" => cmds.push(Cmd::Button(button(it.next())?, Some(ButtonState::Pressed))),
            "release" => cmds.push(Cmd::Button(button(it.next())?, Some(ButtonState::Released))),
            "scroll" => cmds.push(Cmd::Scroll(num(it.next(), "scroll")? as i32)),
            "sleep" => cmds.push(Cmd::Sleep(num(it.next(), "sleep")? as u64)),
            "type" => cmds.push(Cmd::Type(it.next().ok_or("type: missing text")?.to_string())),
            "key" => cmds.push(Cmd::Key(it.next().ok_or("key: missing name")?.to_string())),
            cmd @ ("down" | "up") => cmds.push(Cmd::Hold(
                it.next().ok_or("down/up: missing name")?.to_string(),
                cmd == "down",
            )),
            other => return Err(format!("unknown command {other:?}")),
        }
    }
    Ok((extent, cmds))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "window") {
        return match window::run(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("jantar-testinput: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let (extent, cmds) = match parse(&args) {
        Ok(p) if !p.1.is_empty() => p,
        Ok(_) => {
            eprintln!(
                "usage: jantar-testinput [extent W H] (move X Y | click B | press B | release B | scroll N | sleep MS)..."
            );
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("jantar-testinput: {e}");
            return ExitCode::from(2);
        }
    };
    match run(extent, &cmds) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-testinput: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(extent: (u32, u32), cmds: &[Cmd]) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let seat: Option<WlSeat> = globals.bind(&qh, 1..=1, ()).ok();
    let manager: ZwlrVirtualPointerManagerV1 = globals
        .bind(&qh, 1..=2, ())
        .map_err(|e| format!("no zwlr_virtual_pointer_manager_v1: {e}"))?;
    let pointer = manager.create_virtual_pointer(seat.as_ref(), &qh, ());
    let needs_keys = cmds
        .iter()
        .any(|c| matches!(c, Cmd::Type(_) | Cmd::Key(_) | Cmd::Hold(..)));
    let keyboard = if needs_keys {
        let seat = seat.as_ref().ok_or("no seat for the virtual keyboard")?;
        let manager: ZwpVirtualKeyboardManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|e| format!("no zwp_virtual_keyboard_manager_v1: {e}"))?;
        Some(Keyboard::new(manager.create_virtual_keyboard(seat, &qh, ()))?)
    } else {
        None
    };
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u32;
    let mut state = State;
    let sync = |queue: &mut smithay_client_toolkit::reexports::client::EventQueue<State>,
                state: &mut State| {
        queue.roundtrip(state).map(|_| ()).map_err(|e| e.to_string())
    };
    for cmd in cmds {
        match cmd {
            Cmd::Type(text) => {
                let k = keyboard.as_ref().ok_or("no keyboard")?;
                for c in text.chars() {
                    let sym = xkb::utf32_to_keysym(c as u32);
                    k.tap(sym, now()).map_err(|e| format!("type {c:?}: {e}"))?;
                    sync(&mut queue, &mut state)?;
                }
            }
            Cmd::Key(name) => {
                let k = keyboard.as_ref().ok_or("no keyboard")?;
                // "ctrl+shift+c": modifiers, then the key's keysym name.
                let mut parts: Vec<&str> = name.split('+').collect();
                let key = parts.pop().filter(|k| !k.is_empty()).unwrap_or("plus");
                let mut mods = 0;
                for m in parts {
                    mods |= match m.to_ascii_lowercase().as_str() {
                        "shift" => 1,
                        "ctrl" | "control" => 4,
                        "alt" => 8,
                        "super" | "logo" => 64,
                        _ => return Err(format!("key {name}: unknown modifier {m}")),
                    };
                }
                let sym = xkb::keysym_from_name(key, xkb::KEYSYM_NO_FLAGS);
                k.tap_with(sym, mods, now())
                    .map_err(|e| format!("key {name}: {e}"))?;
            }
            Cmd::Hold(name, down) => {
                let k = keyboard.as_ref().ok_or("no keyboard")?;
                let sym = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
                let (code, _) = k
                    .find(sym)
                    .ok_or(format!("{name}: no such key in the US layout"))?;
                k.kbd.key(now(), code, u32::from(*down));
                // As a real keyboard: a held modifier counts for the pointer too.
                let modifier = match name.as_str() {
                    "Shift_L" => 1,
                    "Control_L" => 4,
                    "Alt_L" => 8,
                    "Super_L" => 64,
                    _ => 0,
                };
                if modifier != 0 {
                    k.kbd.modifiers(if *down { modifier } else { 0 }, 0, 0, 0);
                }
            }
            _ => {}
        }
        match *cmd {
            Cmd::Move(x, y) => {
                pointer.motion_absolute(now(), x.max(0.0) as u32, y.max(0.0) as u32, extent.0, extent.1);
                pointer.frame();
            }
            Cmd::Button(b, Some(s)) => {
                pointer.button(now(), b, s);
                pointer.frame();
            }
            Cmd::Button(b, None) => {
                pointer.button(now(), b, ButtonState::Pressed);
                pointer.frame();
                sync(&mut queue, &mut state)?;
                std::thread::sleep(Duration::from_millis(40));
                pointer.button(now(), b, ButtonState::Released);
                pointer.frame();
            }
            Cmd::Scroll(steps) => {
                pointer.axis_source(AxisSource::Wheel);
                pointer.axis_discrete(now(), Axis::VerticalScroll, 15.0 * f64::from(steps), steps);
                pointer.frame();
            }
            Cmd::Sleep(ms) => {
                sync(&mut queue, &mut state)?;
                std::thread::sleep(Duration::from_millis(ms));
            }
            Cmd::Type(_) | Cmd::Key(_) | Cmd::Hold(..) => {}
        }
        sync(&mut queue, &mut state)?;
    }
    pointer.destroy();
    sync(&mut queue, &mut state)
}

/// A virtual keyboard with the US layout.
struct Keyboard {
    kbd: ZwpVirtualKeyboardV1,
    keymap: xkb::Keymap,
}

impl Keyboard {
    fn new(kbd: ZwpVirtualKeyboardV1) -> Result<Self, String> {
        use std::io::Write;
        use std::os::fd::AsFd;
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(
            &ctx,
            "evdev",
            "pc105",
            "us",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or("cannot compile the US keymap")?;
        let text = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        // The compositor maps the keymap from a file descriptor (with a trailing NUL).
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, Into::into);
        let path = dir.join(format!("jantar-testinput-keymap.{}", std::process::id()));
        let mut file = std::fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("keymap file: {e}"))?;
        std::fs::remove_file(&path).ok();
        file.write_all(text.as_bytes())
            .and_then(|()| file.write_all(&[0]))
            .map_err(|e| e.to_string())?;
        kbd.keymap(1, file.as_fd(), text.len() as u32 + 1);
        Ok(Self { kbd, keymap })
    }

    /// The evdev key code and whether Shift is needed for `sym`.
    fn find(&self, sym: xkb::Keysym) -> Option<(u32, bool)> {
        let (min, max) = (self.keymap.min_keycode().raw(), self.keymap.max_keycode().raw());
        for level in 0..2 {
            for code in min..=max {
                if self
                    .keymap
                    .key_get_syms_by_level(code.into(), 0, level)
                    .contains(&sym)
                {
                    return Some((code - 8, level == 1));
                }
            }
        }
        None
    }

    /// Press and release the key that gives `sym` (with Shift when needed).
    fn tap(&self, sym: xkb::Keysym, time: u32) -> Result<(), String> {
        self.tap_with(sym, 0, time)
    }

    /// [`tap`](Self::tap) with the modifier mask `mods` held (xkb: 1 shift, 4 ctrl, 8 alt,
    /// 64 super).
    fn tap_with(&self, sym: xkb::Keysym, mods: u32, time: u32) -> Result<(), String> {
        const SHIFT: u32 = 1;
        let (code, shift) = self
            .find(sym)
            .ok_or("no key gives this symbol in the US layout")?;
        let held = mods | if shift { SHIFT } else { 0 };
        if held != 0 {
            self.kbd.modifiers(held, 0, 0, 0);
        }
        self.kbd.key(time, code, 1);
        self.kbd.key(time + 1, code, 0);
        if held != 0 {
            self.kbd.modifiers(0, 0, 0, 0);
        }
        Ok(())
    }
}
