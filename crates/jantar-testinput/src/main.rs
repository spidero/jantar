//! jantar-testinput: synthetic pointer input for scripted UI checks (tools/run-nested.sh).
//!
//!   jantar-testinput [extent W H] COMMAND...
//!
//! Commands, run in order:
//!   move X Y           absolute pointer position in the output layout (logical px)
//!   click left|right   press and release a button
//!   press / release left|right
//!   sleep MS           wait (events are flushed first)
//!
//! `extent` is the size of the output layout (default 1280 720, one nested labwc output).
//! Needs zwlr_virtual_pointer_manager_v1 (labwc and other wlroots compositors have it).

use std::process::ExitCode;
use std::time::{Duration, Instant};

use smithay_client_toolkit::reexports::{
    client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_pointer::ButtonState, wl_registry::WlRegistry, wl_seat::WlSeat},
    },
    protocols_wlr::virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    },
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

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

#[derive(Debug, Clone, Copy)]
enum Cmd {
    Move(f64, f64),
    Button(u32, Option<ButtonState>),
    Sleep(u64),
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
        other => Err(format!("unknown button {other:?} (left|right)")),
    };
    while let Some(word) = it.next() {
        match word {
            "extent" => extent = (num(it.next(), "extent")? as u32, num(it.next(), "extent")? as u32),
            "move" => cmds.push(Cmd::Move(num(it.next(), "move")?, num(it.next(), "move")?)),
            "click" => cmds.push(Cmd::Button(button(it.next())?, None)),
            "press" => cmds.push(Cmd::Button(button(it.next())?, Some(ButtonState::Pressed))),
            "release" => cmds.push(Cmd::Button(button(it.next())?, Some(ButtonState::Released))),
            "sleep" => cmds.push(Cmd::Sleep(num(it.next(), "sleep")? as u64)),
            other => return Err(format!("unknown command {other:?}")),
        }
    }
    Ok((extent, cmds))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (extent, cmds) = match parse(&args) {
        Ok(p) if !p.1.is_empty() => p,
        Ok(_) => {
            eprintln!(
                "usage: jantar-testinput [extent W H] (move X Y | click B | press B | release B | sleep MS)..."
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
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u32;
    let mut state = State;
    let sync = |queue: &mut smithay_client_toolkit::reexports::client::EventQueue<State>,
                state: &mut State| {
        queue.roundtrip(state).map(|_| ()).map_err(|e| e.to_string())
    };
    for cmd in cmds {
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
            Cmd::Sleep(ms) => {
                sync(&mut queue, &mut state)?;
                std::thread::sleep(Duration::from_millis(ms));
            }
        }
        sync(&mut queue, &mut state)?;
    }
    pointer.destroy();
    sync(&mut queue, &mut state)
}
