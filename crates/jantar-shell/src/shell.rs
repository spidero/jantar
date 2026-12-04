//! Wayland connection, globals, outputs, seat and the event loop.

use std::collections::HashMap;

use jantar_config::Config;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputInfo, OutputState},
    reexports::{
        calloop::EventLoop,
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::{GlobalList, registry_queue_init},
            protocol::{wl_output::WlOutput, wl_pointer::WlPointer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
        protocols::wp::{
            single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1,
            viewporter::client::wp_viewporter::WpViewporter,
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{PointerEvent, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
    },
    shm::{Shm, ShmHandler},
};

use crate::wallpaper::Wallpaper;

/// Error shown when the compositor lacks something we cannot work without.
#[derive(Debug)]
pub struct StartError(pub String);

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Bound protocol objects shared by all surfaces.
pub struct Globals {
    pub compositor: CompositorState,
    pub layer_shell: LayerShell,
    pub shm: Shm,
    pub viewporter: Option<WpViewporter>,
    pub single_pixel: Option<WpSinglePixelBufferManagerV1>,
}

/// User data for objects whose events we do not care about.
pub struct Ignore;

impl<I: Proxy> Dispatch2<I, Shell> for Ignore {
    fn event(&self, _: &mut Shell, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<Shell>) {}
}

/// Per-output state.
struct OutputEntry {
    name: String,
    wallpaper: Wallpaper,
}

pub struct Shell {
    registry_state: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    globals: Globals,
    config: Config,
    outputs: HashMap<u32, OutputEntry>,
    pointer: Option<WlPointer>,
}

fn require<T, E: std::fmt::Display>(r: Result<T, E>, what: &str) -> Result<T, StartError> {
    r.map_err(|e| {
        StartError(format!(
            "the compositor does not provide {what} ({e}); jantar-shell needs a wlroots-based \
             compositor such as labwc"
        ))
    })
}

fn bind_globals(globals: &GlobalList, qh: &QueueHandle<Shell>) -> Result<Globals, StartError> {
    Ok(Globals {
        compositor: require(CompositorState::bind(globals, qh), "wl_compositor")?,
        layer_shell: require(LayerShell::bind(globals, qh), "zwlr_layer_shell_v1")?,
        shm: require(Shm::bind(globals, qh), "wl_shm")?,
        viewporter: globals.bind(qh, 1..=1, Ignore).ok(),
        single_pixel: globals.bind(qh, 1..=1, Ignore).ok(),
    })
}

pub fn run(config: Config) -> Result<(), StartError> {
    let conn = Connection::connect_to_env()
        .map_err(|e| StartError(format!("cannot connect to the Wayland compositor: {e}")))?;
    let (globals, event_queue) = registry_queue_init::<Shell>(&conn)
        .map_err(|e| StartError(format!("cannot read Wayland globals: {e}")))?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<Shell> =
        EventLoop::try_new().map_err(|e| StartError(format!("cannot create event loop: {e}")))?;
    WaylandSource::new(conn.clone(), event_queue)
        .insert(event_loop.handle())
        .map_err(|e| StartError(format!("cannot watch the Wayland socket: {e}")))?;

    let bound = bind_globals(&globals, &qh)?;
    log::info!(
        "connected; single-pixel wallpaper: {}",
        if bound.viewporter.is_some() && bound.single_pixel.is_some() {
            "yes"
        } else {
            "no (shm fallback)"
        }
    );

    let mut shell = Shell {
        registry_state: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        seat_state: SeatState::new(&globals, &qh),
        globals: bound,
        config,
        outputs: HashMap::new(),
        pointer: None,
    };

    loop {
        event_loop
            .dispatch(None, &mut shell)
            .map_err(|e| StartError(format!("event loop failed: {e}")))?;
    }
}

fn describe(info: &OutputInfo) -> String {
    let size = info
        .logical_size
        .map_or_else(|| "?".into(), |(w, h)| format!("{w}x{h}"));
    format!(
        "{} {size} scale {} ({} {})",
        info.name.as_deref().unwrap_or("?"),
        info.scale_factor,
        info.make,
        info.model
    )
}

impl Shell {
    fn add_output(&mut self, qh: &QueueHandle<Self>, output: WlOutput) {
        let Some(info) = self.output_state.info(&output) else {
            return;
        };
        log::info!("output added: {}", describe(&info));
        let wallpaper = Wallpaper::new(&self.globals, qh, &output);
        self.outputs.insert(
            info.id,
            OutputEntry {
                name: info.name.unwrap_or_default(),
                wallpaper,
            },
        );
    }
}

impl CompositorHandler for Shell {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: i32) {}
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: smithay_client_toolkit::reexports::client::protocol::wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &WlOutput) {}
}

impl OutputHandler for Shell {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: WlOutput) {
        self.add_output(qh, output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        if let Some(info) = self.output_state.info(&output) {
            log::debug!("output changed: {}", describe(&info));
        }
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        let id = output.id().protocol_id();
        let removed = self
            .output_state
            .info(&output)
            .and_then(|info| self.outputs.remove(&info.id));
        match removed {
            Some(entry) => log::info!("output removed: {}", entry.name),
            None => log::debug!("unknown output removed (wl_output {id})"),
        }
    }
}

impl LayerShellHandler for Shell {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor closes our surfaces when their output goes away.
        self.outputs
            .retain(|_, e| e.wallpaper.layer.wl_surface() != layer.wl_surface());
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        let color = self.config.theme.background;
        let globals = &self.globals;
        if let Some(entry) = self
            .outputs
            .values_mut()
            .find(|e| e.wallpaper.layer.wl_surface() == layer.wl_surface())
        {
            entry.wallpaper.configure(globals, qh, cfg.new_size, color);
        }
    }
}

impl SeatHandler for Shell {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: WlSeat, cap: Capability) {
        if cap == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => {
                    log::debug!("pointer available");
                    self.pointer = Some(p);
                }
                Err(e) => log::warn!("cannot get pointer: {e}"),
            }
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat, cap: Capability) {
        if cap == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            p.release();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl PointerHandler for Shell {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for ev in events {
            log::trace!("pointer {:?} at {:?}", ev.kind, ev.position);
        }
    }
}

impl ShmHandler for Shell {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.globals.shm
    }
}

delegate_registry!(Shell);

impl ProvidesRegistryState for Shell {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Shell);
