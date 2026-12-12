//! A test window for drag and drop between the desktop and other programs:
//!
//!   jantar-testinput window source [move|copy|both] URI...
//!       a left press in the window starts dragging URI... as a text/uri-list
//!   jantar-testinput window target
//!       takes a text/uri-list dropped on it (copy or move, move preferred)
//!
//! It prints one line per event worth checking (`DROPPED <action> <uri>...`,
//! `FINISHED <action>`, `CANCELLED`) and ends after the first drag (or when closed).

use std::io::{Read, Write};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{DataSourceHandler, DragSource},
    },
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::client::{
        Connection, QueueHandle,
        globals::registry_queue_init,
        protocol::{
            wl_data_device::WlDataDevice, wl_data_device_manager::DndAction, wl_data_source::WlDataSource,
            wl_output, wl_pointer, wl_seat, wl_shm, wl_surface,
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};

const URI_LIST: &str = "text/uri-list";
const SIZE: (u32, u32) = (400, 300);

struct App {
    /// What a press drags (None: the window takes drops instead).
    source: Option<(DndAction, String)>,
    registry: RegistryState,
    seat: SeatState,
    output: OutputState,
    shm: Shm,
    data: DataDeviceManagerState,
    device: Option<DataDevice>,
    pointer: Option<wl_pointer::WlPointer>,
    window: Window,
    pool: SlotPool,
    size: (u32, u32),
    drag: Option<DragSource>,
    /// The action the compositor chose last (what a finished drag did).
    last_action: DndAction,
    done: bool,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let source = match args {
        [kind, rest @ ..] if kind == "source" => {
            let (actions, uris) = match rest.first().map(String::as_str) {
                Some("move") => (DndAction::Move, &rest[1..]),
                Some("copy") => (DndAction::Copy, &rest[1..]),
                Some("both") => (DndAction::Copy | DndAction::Move, &rest[1..]),
                _ => (DndAction::Copy | DndAction::Move, rest),
            };
            if uris.is_empty() {
                return Err("window source: no URIs".into());
            }
            Some((actions, uris.iter().map(|u| format!("{u}\r\n")).collect()))
        }
        [kind] if kind == "target" => None,
        _ => return Err("usage: jantar-testinput window (source [move|copy|both] URI... | target)".into()),
    };
    let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
    let (globals, mut queue) = registry_queue_init(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).map_err(|e| e.to_string())?;
    let xdg = XdgShell::bind(&globals, &qh).map_err(|e| e.to_string())?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| e.to_string())?;
    let data = DataDeviceManagerState::bind(&globals, &qh).map_err(|e| e.to_string())?;
    let window = xdg.create_window(
        compositor.create_surface(&qh),
        WindowDecorations::ServerDefault,
        &qh,
    );
    window.set_title(if source.is_some() {
        "drag source"
    } else {
        "drop target"
    });
    window.set_app_id("jantar-testinput");
    window.set_min_size(Some(SIZE));
    window.set_max_size(Some(SIZE));
    window.commit();
    let pool = SlotPool::new((SIZE.0 * SIZE.1 * 4) as usize, &shm).map_err(|e| e.to_string())?;
    let mut app = App {
        source,
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        output: OutputState::new(&globals, &qh),
        shm,
        data,
        device: None,
        pointer: None,
        window,
        pool,
        size: SIZE,
        drag: None,
        last_action: DndAction::empty(),
        done: false,
    };
    while !app.done {
        queue.blocking_dispatch(&mut app).map_err(|e| e.to_string())?;
    }
    Ok(())
}

impl App {
    fn draw(&mut self) {
        let (w, h) = self.size;
        let color: u32 = if self.source.is_some() {
            0xff_30_60_90
        } else {
            0xff_c0_80_20
        };
        let Ok((buf, canvas)) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)
        else {
            return;
        };
        for px in canvas[..(w * h * 4) as usize].as_chunks_mut::<4>().0 {
            px.copy_from_slice(&color.to_le_bytes());
        }
        let s = self.window.wl_surface().clone();
        if buf.attach_to(&s).is_ok() {
            s.damage_buffer(0, 0, w as i32, h as i32);
            s.commit();
        }
    }

    fn say(&self, line: &str) {
        println!("{line}");
        let _ = std::io::stdout().flush();
    }
}

fn action_name(a: DndAction) -> &'static str {
    if a == DndAction::Move {
        "move"
    } else if a == DndAction::Copy {
        "copy"
    } else if a.is_empty() {
        "none"
    } else {
        "other"
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.done = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, c: WindowConfigure, _: u32) {
        if let (Some(w), Some(h)) = c.new_size {
            self.size = (w.get(), h.get());
        }
        self.draw();
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.device.is_none() {
            self.device = Some(self.data.get_data_device(qh, &seat));
        }
    }
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        // Seats there at start come without new_seat.
        if self.device.is_none() {
            self.device = Some(self.data.get_data_device(qh, &seat));
        }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        cap: Capability,
    ) {
        // Each jantar-testinput run brings its own virtual pointer and takes it away.
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            p.release();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if let PointerEventKind::Press {
                button: 0x110,
                serial,
                ..
            } = e.kind
                && self.drag.is_none()
                && let (Some((actions, _)), Some(device)) = (&self.source, &self.device)
            {
                let src = self.data.create_drag_and_drop_source(qh, [URI_LIST], *actions);
                src.start_drag(device, &e.surface, None, serial);
                self.drag = Some(src);
                self.say("STARTED");
            }
        }
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        dd: &WlDataDevice,
        _: f64,
        _: f64,
        _: &wl_surface::WlSurface,
    ) {
        if self.source.is_some() {
            return;
        }
        let Some(offer) = self
            .device
            .as_ref()
            .filter(|d| d.inner() == dd)
            .and_then(|d| d.data().drag_offer())
        else {
            return;
        };
        if offer.with_mime_types(|m| m.iter().any(|m| m == URI_LIST)) {
            offer.accept_mime_type(offer.serial, Some(URI_LIST.into()));
            offer.set_actions(DndAction::Copy | DndAction::Move, DndAction::Move);
        }
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn drop_performed(&mut self, conn: &Connection, _: &QueueHandle<Self>, dd: &WlDataDevice) {
        let Some(offer) = self
            .device
            .as_ref()
            .filter(|d| d.inner() == dd)
            .and_then(|d| d.data().drag_offer())
        else {
            return;
        };
        let Ok(mut pipe) = offer.receive(URI_LIST.into()) else {
            return;
        };
        // A test helper: waiting here for the other side is fine.
        let _ = conn.flush();
        let mut list = String::new();
        let _ = pipe.read_to_string(&mut list);
        let uris: Vec<&str> = list.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        self.say(&format!(
            "DROPPED {} {}",
            action_name(offer.selected_action),
            uris.join(" ")
        ));
        offer.finish();
        let _ = conn.flush();
        self.done = true;
    }
}

impl DataOfferHandler for App {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl DataSourceHandler for App {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: Option<String>) {}
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: String,
        mut pipe: WritePipe,
    ) {
        if let Some((_, list)) = &self.source {
            let _ = pipe.write_all(list.as_bytes());
        }
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {
        // labwc also sends this after a finished drag.
        if self.drag.take().is_some() {
            self.say("CANCELLED");
            self.done = true;
        }
    }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {
        self.drag = None;
        self.say(&format!("FINISHED {}", action_name(self.last_action)));
        self.done = true;
    }
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, a: DndAction) {
        self.last_action = a;
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);
