//! The terminal window: Wayland objects, input, and drawing on demand.
//!
//! One thread and one calloop loop: Wayland events, the PTY (readable / writable), the
//! program's end (pidfd) and the synchronized-update timer are all sources of the loop.
//! Drawing happens only when something changed, at most once per frame callback.

use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use jantar_config::Config;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, QueueHandle,
            globals::registry_queue_init,
            protocol::{
                wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat, wl_shm,
                wl_surface,
            },
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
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

use crate::font::Font;
use crate::keys;
use crate::palette::Palette;
use crate::render::{self, Frame, Look};
use crate::tab::{Input, Tab};

/// Size of a new window in cells.
const START_COLS: u32 = 90;
const START_ROWS: u32 = 26;
/// PTY reads per wake-up before drawing (keeps the window responsive under `cat`).
const READS_PER_WAKE: usize = 16;

pub struct App {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    _compositor: CompositorState,
    shm: Shm,
    window: Window,
    pool: Option<SlotPool>,
    handle: LoopHandle<'static, App>,

    config: Config,
    font: Font,
    palette: Palette,
    tab: Tab,

    frame: Frame,
    /// Logical window size and integer scale.
    size: (u32, u32),
    scale: u32,
    configured: bool,
    /// The whole frame must be drawn again (resize, focus, colors).
    full: bool,
    /// Something changed since the last draw.
    dirty: bool,
    /// A frame callback is pending: draw when it comes.
    waiting_frame: bool,
    focused: bool,
    modifiers: Modifiers,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    /// Writable-PTY source while a paste waits.
    writer: Option<RegistrationToken>,
    sync_timer: Option<RegistrationToken>,
    pub exit: bool,
    read_buf: Vec<u8>,
}

pub fn run(config: Config, command: Vec<String>) -> Result<(), String> {
    let conn =
        Connection::connect_to_env().map_err(|e| format!("cannot connect to the Wayland compositor: {e}"))?;
    let (globals, queue) = registry_queue_init::<App>(&conn).map_err(|e| format!("Wayland globals: {e}"))?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, App> =
        EventLoop::try_new().map_err(|e| format!("event loop: {e}"))?;
    let handle = event_loop.handle();
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|e| format!("event loop: {e}"))?;

    let compositor = CompositorState::bind(&globals, &qh).map_err(|e| format!("wl_compositor: {e}"))?;
    let xdg = XdgShell::bind(&globals, &qh).map_err(|e| format!("xdg_wm_base: {e}"))?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| format!("wl_shm: {e}"))?;

    let scale = 1;
    let font = Font::new(
        &config.term.font,
        config.term.font_size.get() as f32 * scale as f32,
    );
    let pad = config.term.padding.get() * scale;
    let width = START_COLS * font.cell_w + 2 * pad;
    let height = START_ROWS * font.cell_h + 2 * pad;
    let size = window_size(&font, width, height, pad);
    let tab = Tab::new(&config.term, &command, size).map_err(|e| format!("cannot start the shell: {e}"))?;

    let surface = compositor.create_surface(&qh);
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title("jantar-term");
    window.set_app_id("jantar-term");
    window.set_min_size(Some((font.cell_w * 10 + 2 * pad, font.cell_h * 3 + 2 * pad)));
    window.commit();

    let palette = Palette::new(config.term.colors, &config.theme);
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        _compositor: compositor,
        shm,
        window,
        pool: None,
        handle: handle.clone(),
        config,
        font,
        palette,
        tab,
        frame: Frame::new(width, height),
        size: (width, height),
        scale,
        configured: false,
        full: true,
        dirty: true,
        waiting_frame: false,
        focused: false,
        modifiers: Modifiers::default(),
        keyboard: None,
        pointer: None,
        writer: None,
        sync_timer: None,
        exit: false,
        read_buf: vec![0; 64 * 1024],
    };
    app.watch_tab()?;
    // xdg_wm_base is kept alive by the window.
    drop(xdg);

    while !app.exit {
        event_loop
            .dispatch(None, &mut app)
            .map_err(|e| format!("event loop: {e}"))?;
        app.after_dispatch(&qh);
    }
    Ok(())
}

fn window_size(font: &Font, width: u32, height: u32, pad: u32) -> WindowSize {
    let (cols, rows) = render::grid_size(font, width, height, pad);
    WindowSize {
        num_lines: rows.min(u16::MAX as usize) as u16,
        num_cols: cols.min(u16::MAX as usize) as u16,
        cell_width: font.cell_w.min(u16::MAX as u32) as u16,
        cell_height: font.cell_h.min(u16::MAX as u32) as u16,
    }
}

impl App {
    /// Wait on the PTY and on the program's end.
    fn watch_tab(&mut self) -> Result<(), String> {
        let master = self.tab.master().map_err(|e| format!("terminal: {e}"))?;
        self.handle
            .insert_source(Generic::new(master, Interest::READ, Mode::Level), |_, _, app| {
                Ok(app.on_readable())
            })
            .map_err(|e| format!("event loop: {e}"))?;
        match self.tab.pidfd() {
            Ok(pidfd) => {
                self.handle
                    .insert_source(Generic::new(pidfd, Interest::READ, Mode::Level), |_, _, app| {
                        log::info!("the program ended");
                        // Show what it wrote last, then close.
                        app.on_readable();
                        app.exit = true;
                        Ok(PostAction::Remove)
                    })
                    .map_err(|e| format!("event loop: {e}"))?;
            }
            // Without a pidfd the end is seen when the PTY closes.
            Err(e) => log::warn!("pidfd: {e}"),
        }
        Ok(())
    }

    fn on_readable(&mut self) -> PostAction {
        for _ in 0..READS_PER_WAKE {
            match self.tab.read(&mut self.read_buf) {
                Input::Data => self.dirty = true,
                Input::Empty => break,
                Input::Closed => {
                    self.exit = true;
                    return PostAction::Remove;
                }
            }
        }
        self.handle_events();
        PostAction::Continue
    }

    fn handle_events(&mut self) {
        for event in self.tab.take_events() {
            match event {
                Event::PtyWrite(text) => self.write(text.as_bytes()),
                Event::Title(title) => {
                    self.window.set_title(&title);
                    self.tab.title = title;
                }
                Event::ResetTitle => {
                    self.window.set_title("jantar-term");
                    self.tab.title.clear();
                }
                Event::ColorRequest(index, reply) => {
                    let color = self.tab.term.colors()[index].unwrap_or_else(|| self.palette.get(index));
                    self.write(reply(color).as_bytes());
                }
                Event::TextAreaSizeRequest(reply) => {
                    let size = self.tab.size;
                    self.write(reply(size).as_bytes());
                }
                Event::CursorBlinkingChange | Event::MouseCursorDirty => self.dirty = true,
                // Bell, clipboard (OSC 52 is off): later steps.
                other => log::debug!("terminal event {other:?}"),
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.tab.write(bytes) && self.writer.is_none() {
            let Ok(master) = self.tab.master() else {
                return;
            };
            let token =
                self.handle
                    .insert_source(Generic::new(master, Interest::WRITE, Mode::Level), |_, _, app| {
                        if app.tab.flush() {
                            Ok(PostAction::Continue)
                        } else {
                            app.writer = None;
                            Ok(PostAction::Remove)
                        }
                    });
            self.writer = token.ok();
        }
    }

    /// After each batch of events: start the synchronized-update timer, draw.
    fn after_dispatch(&mut self, qh: &QueueHandle<Self>) {
        if self.tab.in_sync() {
            if self.sync_timer.is_none()
                && let Some(deadline) = self.tab.sync_deadline()
            {
                let timer = Timer::from_deadline(deadline);
                self.sync_timer = self
                    .handle
                    .insert_source(timer, |_, _, app| {
                        app.sync_timer = None;
                        app.tab.stop_sync();
                        app.dirty = true;
                        TimeoutAction::Drop
                    })
                    .ok();
            }
            // Wait for the end of the update.
            return;
        }
        if let Some(token) = self.sync_timer.take() {
            self.handle.remove(token);
        }
        if self.dirty && !self.waiting_frame {
            self.draw(qh);
        }
    }

    fn pad(&self) -> u32 {
        let pad = self.config.term.padding.get() * self.scale;
        if self.palette.border.is_some() {
            // The C64 look: a wide frame around the screen.
            pad.max(self.size.0.min(self.size.1) * self.scale / 14)
        } else {
            pad
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        let (bw, bh) = (width * self.scale, height * self.scale);
        if (bw, bh) != (self.frame.width, self.frame.height) {
            self.frame = Frame::new(bw, bh);
            self.full = true;
        }
        self.size = (width, height);
        let size = window_size(&self.font, bw, bh, self.pad());
        self.tab.resize(size);
        self.dirty = true;
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        if !self.configured {
            return;
        }
        let look = Look {
            palette: &self.palette,
            alpha: (self.config.term.opacity.get() * 255.0).round() as u8,
            pad: self.pad(),
            focused: self.focused,
            cursor_on: true,
            scale: self.scale,
        };
        let rows = self.tab.term.screen_lines();
        let mut damaged: Vec<usize> = Vec::new();
        if self.full {
            render::draw_border(&mut self.frame, &look);
            damaged.extend(0..rows);
        } else {
            match self.tab.term.damage() {
                alacritty_terminal::term::TermDamage::Full => damaged.extend(0..rows),
                alacritty_terminal::term::TermDamage::Partial(lines) => damaged.extend(lines.map(|l| l.line)),
            }
        }
        self.tab.term.reset_damage();
        damaged.sort_unstable();
        damaged.dedup();
        render::draw_rows(
            &mut self.frame,
            &mut self.font,
            &self.tab.term,
            &look,
            damaged.iter().copied(),
        );

        let (w, h) = (self.frame.width as i32, self.frame.height as i32);
        let len = (w * h * 4) as usize;
        let pool = match &mut self.pool {
            Some(pool) => pool,
            None => match SlotPool::new(len * 2, &self.shm) {
                Ok(pool) => self.pool.insert(pool),
                Err(e) => {
                    log::error!("cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let (buffer, canvas) = match pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) {
            Ok(b) => b,
            Err(e) => {
                log::error!("cannot create shm buffer {w}x{h}: {e}");
                return;
            }
        };
        let Some(canvas) = canvas.get_mut(..len) else {
            return;
        };
        for (dst, src) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(&self.frame.pixels) {
            *dst = src.to_le_bytes();
        }
        let surface = self.window.wl_surface();
        surface.set_buffer_scale(self.scale as i32);
        if self.full {
            surface.damage_buffer(0, 0, w, h);
        } else {
            let (pad, ch) = (look.pad as i32, self.font.cell_h as i32);
            for row in &damaged {
                surface.damage_buffer(0, pad + *row as i32 * ch, w, ch);
            }
        }
        surface.frame(qh, FrameCallbackData(surface.clone()));
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.commit();
        self.waiting_frame = true;
        self.full = false;
        self.dirty = false;
    }

    fn key(&mut self, event: &KeyEvent) {
        let m = self.modifiers;
        // Scrolling through the history.
        if m.shift && !m.ctrl && !m.alt {
            let lines = self.tab.term.screen_lines() as i32 - 1;
            let scroll = match event.keysym {
                Keysym::Page_Up => Some(Scroll::Delta(lines)),
                Keysym::Page_Down => Some(Scroll::Delta(-lines)),
                _ => None,
            };
            if let Some(scroll) = scroll {
                self.tab.term.scroll_display(scroll);
                self.dirty = true;
                return;
            }
        }
        let mode = *self.tab.term.mode();
        if let Some(bytes) = keys::encode(event.keysym, event.utf8.as_deref(), m, mode) {
            if self.tab.term.grid().display_offset() != 0 {
                self.tab.term.scroll_display(Scroll::Bottom);
                self.dirty = true;
            }
            self.write(&bytes);
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let scale = factor.max(1) as u32;
        if scale != self.scale {
            self.scale = scale;
            self.font
                .set_size(self.config.term.font_size.get() as f32 * scale as f32);
            let (w, h) = self.size;
            self.resize(w, h);
            self.full = true;
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.waiting_frame = false;
        if self.dirty && !self.tab.in_sync() {
            self.draw(qh);
        }
    }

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
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        let (w, h) = match configure.new_size {
            (Some(w), Some(h)) => (w.get(), h.get()),
            _ => self.size,
        };
        self.configured = true;
        self.resize(w, h);
        if !self.waiting_frame {
            self.draw(qh);
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(|app: &mut App, _: &WlKeyboard, event: KeyEvent| app.key(&event));
            match self
                .seat_state
                .get_keyboard_with_repeat(qh, &seat, None, self.handle.clone(), repeat)
            {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => log::warn!("keyboard: {e}"),
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(p) => self.pointer = Some(p),
                Err(e) => log::warn!("pointer: {e}"),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
        }
        if capability == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            p.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        self.focused = true;
        self.tab.term.is_focused = true;
        self.full = true;
        self.dirty = true;
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.focused = false;
        self.tab.term.is_focused = false;
        self.full = true;
        self.dirty = true;
    }

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, _: KeyEvent) {}

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if let PointerEventKind::Axis { vertical, .. } = &event.kind {
                // Wheel: three lines a notch, through the history (the alternate screen
                // of full-screen programs has none: arrows instead).
                let steps = if vertical.discrete != 0 {
                    vertical.discrete * 3
                } else {
                    (vertical.absolute / 10.0).round() as i32
                };
                if steps == 0 {
                    continue;
                }
                let mode = *self.tab.term.mode();
                if mode.contains(alacritty_terminal::term::TermMode::ALT_SCREEN) {
                    let key = if steps < 0 { b'A' } else { b'B' };
                    let app = mode.contains(alacritty_terminal::term::TermMode::APP_CURSOR);
                    let seq = [0x1b, if app { b'O' } else { b'[' }, key];
                    for _ in 0..steps.unsigned_abs() {
                        self.write(&seq);
                    }
                } else {
                    self.tab.term.scroll_display(Scroll::Delta(-steps));
                    self.dirty = true;
                }
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(App);

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(App);
