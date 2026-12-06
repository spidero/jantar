//! The terminal window: Wayland objects, input, and drawing on demand.
//!
//! One thread and one calloop loop: Wayland events, the PTY (readable / writable), the
//! program's end (pidfd) and the synchronized-update timer are all sources of the loop.
//! Drawing happens only when something changed, at most once per frame callback.

use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use jantar_config::Config;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::registry_queue_init,
            protocol::{
                wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat, wl_shm,
                wl_surface,
            },
        },
        protocols::wp::{
            cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
            fractional_scale::v1::client::{
                wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
                wp_fractional_scale_v1::{self, WpFractionalScaleV1},
            },
            viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        pointer::{
            BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler,
            cursor_shape::CursorShapeManager,
        },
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

use crate::clipboard::Clipboard;
use crate::font::Font;
use crate::keys;
use crate::mouse::{self, Action, Button};
use crate::palette::Palette;
use crate::render::{self, Frame, Look};
use crate::tab::{Input, Tab};

/// Size of a new window in cells.
const START_COLS: u32 = 90;
const START_ROWS: u32 = 26;
/// PTY reads per wake-up before drawing (keeps the window responsive under `cat`).
const READS_PER_WAKE: usize = 16;
/// Clicks closer than this make a double (word) or triple (line) click.
const MULTI_CLICK: Duration = Duration::from_millis(400);
const BLINK: Duration = Duration::from_millis(530);
const FLASH: Duration = Duration::from_millis(120);

pub struct App {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    _compositor: CompositorState,
    shm: Shm,
    window: Window,
    pool: Option<SlotPool>,
    pub(crate) handle: LoopHandle<'static, App>,

    config: Config,
    font: Font,
    palette: Palette,
    tab: Tab,

    frame: Frame,
    /// Logical window size and the scale in 1/120 units (180 = 150 %).
    size: (u32, u32),
    scale120: u32,
    /// Fractional scaling: buffers at the exact device size, mapped by the viewport.
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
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

    qh: QueueHandle<App>,
    pub(crate) clip: Clipboard,
    shapes: Option<CursorShapeManager>,
    shape_device: Option<WpCursorShapeDeviceV1>,
    /// Pointer position, surface coordinates.
    pointer_at: (f64, f64),
    /// The button held for mouse reports.
    held: Option<Button>,
    /// Selecting with the left button.
    selecting: bool,
    /// Last left click: time, cell and how many in a row.
    last_click: Option<(Instant, Point, u8)>,
    /// Serial of the last key or button press (needed to set a selection).
    serial: u32,
    /// Visual bell on screen.
    flash: bool,
    cursor_on: bool,
    blink_timer: Option<RegistrationToken>,
    /// Rows to draw again besides the terminal's own damage (the blinking cursor).
    extra_rows: Vec<usize>,
    /// Font zoom steps (Ctrl+plus / Ctrl+minus).
    zoom: i32,
    /// Key repeat from the compositor (delay, interval) and the key repeating now.
    /// Our own timer: sctk's repeat breaks when the keyboard goes away during dispatch.
    repeat_info: Option<(Duration, Duration)>,
    repeating: Option<(u32, RegistrationToken)>,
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

    let font = Font::new(&config.term.font, config.term.font_size.get() as f32);
    let pad = config.term.padding.get();
    let width = START_COLS * font.cell_w + 2 * pad;
    let height = START_ROWS * font.cell_h + 2 * pad;
    let size = window_size(&font, width, height, pad);
    let tab = Tab::new(&config.term, &command, size).map_err(|e| format!("cannot start the shell: {e}"))?;

    let surface = compositor.create_surface(&qh);
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title("jantar-term");
    window.set_app_id("jantar-term");
    window.set_min_size(Some((font.cell_w * 10 + 2 * pad, font.cell_h * 3 + 2 * pad)));
    // Fractional scale: the compositor tells the preferred scale of the window.
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, Ignore).ok();
    let fractions: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, Ignore).ok();
    let (viewport, fractional) = match (&viewporter, &fractions) {
        (Some(v), Some(f)) => (
            Some(v.get_viewport(window.wl_surface(), &qh, Ignore)),
            Some(f.get_fractional_scale(window.wl_surface(), &qh, FractionalScale)),
        ),
        _ => (None, None),
    };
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
        scale120: 120,
        fractional,
        viewport,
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
        qh: qh.clone(),
        clip: Clipboard::bind(&globals, &qh),
        shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        shape_device: None,
        pointer_at: (0.0, 0.0),
        held: None,
        selecting: false,
        last_click: None,
        serial: 0,
        flash: false,
        cursor_on: true,
        blink_timer: None,
        extra_rows: Vec::new(),
        zoom: 0,
        repeat_info: Some((Duration::from_millis(600), Duration::from_millis(40))),
        repeating: None,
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
                Event::Bell => self.bell(),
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
        self.sync_blink();
        if self.dirty && !self.waiting_frame {
            self.draw(qh);
        }
    }

    fn pad(&self) -> u32 {
        let pad = self.device(self.config.term.padding.get());
        if self.palette.border.is_some() {
            // The C64 look: a wide frame around the screen.
            pad.max(self.device(self.size.0.min(self.size.1)) / 14)
        } else {
            pad
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        let (bw, bh) = (self.device(width), self.device(height));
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
            cursor_on: self.cursor_on,
            scale: self.device(1),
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
        damaged.append(&mut self.extra_rows);
        damaged.retain(|&r| r < rows);
        damaged.sort_unstable();
        damaged.dedup();
        render::draw_rows(
            &mut self.frame,
            &mut self.font,
            &self.tab.term,
            &look,
            damaged.iter().copied(),
        );

        if self.flash {
            render::flash(
                &mut self.frame,
                self.palette
                    .get(alacritty_terminal::vte::ansi::NamedColor::Foreground as usize),
            );
        }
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
        match &self.viewport {
            Some(viewport) => viewport.set_destination(self.size.0 as i32, self.size.1 as i32),
            None => surface.set_buffer_scale((self.scale120 / 120).max(1) as i32),
        }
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
        // Our own shortcuts first.
        if m.ctrl && m.shift && !m.alt {
            match event.keysym {
                Keysym::C | Keysym::c => {
                    if let Some(text) = self.tab.term.selection_to_string().filter(|t| !t.is_empty()) {
                        let qh = self.qh.clone();
                        self.clip.copy(&qh, text, self.serial);
                    }
                    return;
                }
                Keysym::V | Keysym::v => {
                    self.paste_from(false);
                    return;
                }
                _ => {}
            }
        }
        if m.shift && !m.ctrl && !m.alt {
            let lines = self.tab.term.screen_lines() as i32 - 1;
            let scroll = match event.keysym {
                Keysym::Page_Up => Some(Scroll::Delta(lines)),
                Keysym::Page_Down => Some(Scroll::Delta(-lines)),
                Keysym::Home => Some(Scroll::Top),
                Keysym::End => Some(Scroll::Bottom),
                _ => None,
            };
            if let Some(scroll) = scroll {
                self.tab.term.scroll_display(scroll);
                self.dirty = true;
                return;
            }
            if event.keysym == Keysym::Insert {
                self.paste_from(false);
                return;
            }
        }
        if m.ctrl && !m.alt {
            let zoom = match event.keysym {
                Keysym::plus | Keysym::equal | Keysym::KP_Add => Some(self.zoom + 1),
                Keysym::minus | Keysym::KP_Subtract => Some(self.zoom - 1),
                Keysym::_0 | Keysym::KP_0 => Some(0),
                _ => None,
            };
            if let Some(zoom) = zoom {
                self.set_zoom(zoom);
                return;
            }
        }
        let mode = *self.tab.term.mode();
        if let Some(bytes) = keys::encode(event.keysym, event.utf8.as_deref(), m, mode) {
            if self.tab.term.grid().display_offset() != 0 {
                self.tab.term.scroll_display(Scroll::Bottom);
                self.dirty = true;
            }
            // Typing shows the cursor at once and starts the blink over.
            if !self.cursor_on {
                self.cursor_on = true;
                self.dirty = true;
                self.extra_rows.push(self.cursor_row());
            }
            if let Some(token) = self.blink_timer.take() {
                self.handle.remove(token);
            }
            self.write(&bytes);
        }
    }

    /// Scale as a factor; without fractional scaling only whole steps.
    fn scale_factor(&self) -> f64 {
        if self.fractional.is_some() {
            f64::from(self.scale120) / 120.0
        } else {
            f64::from((self.scale120 / 120).max(1))
        }
    }

    /// Logical pixels to buffer pixels (at least 1 for a non-zero length).
    fn device(&self, v: u32) -> u32 {
        if v == 0 {
            0
        } else {
            ((f64::from(v) * self.scale_factor()).round() as u32).max(1)
        }
    }

    pub(crate) fn set_scale(&mut self, scale120: u32) {
        let scale120 = scale120.max(1);
        if scale120 == self.scale120 {
            return;
        }
        log::debug!("scale {scale120}/120");
        self.scale120 = scale120;
        self.font.set_size(self.font_px());
        let (w, h) = self.size;
        self.resize(w, h);
        self.full = true;
        self.dirty = true;
    }

    fn stop_repeat(&mut self) {
        if let Some((_, token)) = self.repeating.take() {
            self.handle.remove(token);
        }
    }

    /// Font size: the configured one plus one logical pixel per zoom step.
    fn font_px(&self) -> f32 {
        let base = self.config.term.font_size.get() as i32;
        (base + self.zoom).clamp(6, 72) as f32 * self.scale_factor() as f32
    }

    fn set_zoom(&mut self, zoom: i32) {
        let base = self.config.term.font_size.get() as i32;
        let zoom = (base + zoom).clamp(6, 72) - base;
        if zoom == self.zoom {
            return;
        }
        self.zoom = zoom;
        self.font.set_size(self.font_px());
        let (w, h) = self.size;
        self.resize(w, h);
        self.full = true;
    }

    /// Viewport row of the cursor.
    fn cursor_row(&self) -> usize {
        let line = self.tab.term.grid().cursor.point.line.0 + self.tab.term.grid().display_offset() as i32;
        line.max(0) as usize
    }

    /// Visual bell: the window flashes briefly.
    fn bell(&mut self) {
        if !self.config.term.visual_bell || self.flash {
            return;
        }
        self.flash = true;
        self.full = true;
        self.dirty = true;
        let _ = self
            .handle
            .insert_source(Timer::from_duration(FLASH), |_, _, app| {
                app.flash = false;
                app.full = true;
                app.dirty = true;
                TimeoutAction::Drop
            });
    }

    /// A blinking cursor blinks only while the window has focus: no wake-ups otherwise.
    fn sync_blink(&mut self) {
        let want = self.focused && self.tab.term.cursor_style().blinking;
        if want && self.blink_timer.is_none() {
            self.blink_timer = self
                .handle
                .insert_source(Timer::from_duration(BLINK), |_, _, app| {
                    app.cursor_on = !app.cursor_on;
                    app.extra_rows.push(app.cursor_row());
                    app.dirty = true;
                    TimeoutAction::ToDuration(BLINK)
                })
                .ok();
        } else if !want && let Some(token) = self.blink_timer.take() {
            self.handle.remove(token);
            if !self.cursor_on {
                self.cursor_on = true;
                self.extra_rows.push(self.cursor_row());
                self.dirty = true;
            }
        }
    }

    pub(crate) fn paste_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bytes = mouse::paste(text, *self.tab.term.mode());
        if self.tab.term.grid().display_offset() != 0 {
            self.tab.term.scroll_display(Scroll::Bottom);
            self.dirty = true;
        }
        self.write(&bytes);
    }

    /// The cell under surface position (`x`, `y`), clamped to the grid, and the half of it.
    fn cell_at(&self, x: f64, y: f64) -> (usize, usize, Side) {
        let pad = f64::from(self.pad());
        let (cw, ch) = (f64::from(self.font.cell_w), f64::from(self.font.cell_h));
        let px = (x * self.scale_factor() - pad).max(0.0);
        let py = (y * self.scale_factor() - pad).max(0.0);
        let cols = self.tab.term.columns();
        let rows = self.tab.term.screen_lines();
        let col = ((px / cw) as usize).min(cols.saturating_sub(1));
        let row = ((py / ch) as usize).min(rows.saturating_sub(1));
        let side = if px % cw < cw / 2.0 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    }

    fn point(&self, col: usize, row: usize) -> Point {
        let offset = self.tab.term.grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col))
    }

    /// Mouse reports go to the program unless Shift is held (Shift selects as usual).
    fn reporting(&self) -> bool {
        self.tab.term.mode().intersects(TermMode::MOUSE_MODE) && !self.modifiers.shift
    }

    fn report(&mut self, button: Option<Button>, action: Action) {
        let (col, row, _) = self.cell_at(self.pointer_at.0, self.pointer_at.1);
        let m = self.modifiers;
        let bits = mouse::modifier_bits(m.shift, m.alt, m.ctrl);
        if let Some(bytes) = mouse::report(*self.tab.term.mode(), button, action, col, row, bits) {
            self.write(&bytes);
        }
    }

    fn mouse_button(&mut self, code: u32, pressed: bool) {
        let button = match code {
            BTN_LEFT => Button::Left,
            BTN_MIDDLE => Button::Middle,
            BTN_RIGHT => Button::Right,
            _ => return,
        };
        if self.reporting() {
            self.held = pressed.then_some(button);
            self.report(
                Some(button),
                if pressed { Action::Press } else { Action::Release },
            );
            return;
        }
        match (button, pressed) {
            (Button::Left, true) => {
                let (col, row, side) = self.cell_at(self.pointer_at.0, self.pointer_at.1);
                let point = self.point(col, row);
                let now = Instant::now();
                let count = match self.last_click {
                    Some((t, p, n)) if now - t < MULTI_CLICK && p == point => n % 3 + 1,
                    _ => 1,
                };
                self.last_click = Some((now, point, count));
                let ty = match count {
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                self.tab.term.selection = Some(Selection::new(ty, point, side));
                self.selecting = true;
                self.full = true;
                self.dirty = true;
            }
            (Button::Left, false) => {
                self.selecting = false;
                let text = self.tab.term.selection_to_string().filter(|t| !t.is_empty());
                match text {
                    Some(text) => {
                        let qh = self.qh.clone();
                        self.clip.copy_primary(&qh, text, self.serial);
                    }
                    // A plain click: no selection left on screen.
                    None if self.tab.term.selection.take().is_some() => {
                        self.full = true;
                        self.dirty = true;
                    }
                    None => {}
                }
            }
            (Button::Middle, true) => self.paste_from(true),
            _ => {}
        }
    }

    fn mouse_motion(&mut self) {
        if self.reporting() {
            self.report(self.held, Action::Motion);
            return;
        }
        if self.selecting {
            let (col, row, side) = self.cell_at(self.pointer_at.0, self.pointer_at.1);
            let point = self.point(col, row);
            if let Some(selection) = &mut self.tab.term.selection {
                selection.update(point, side);
                self.full = true;
                self.dirty = true;
            }
        }
    }

    fn wheel(&mut self, steps: i32) {
        if self.reporting() {
            let button = if steps < 0 {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            for _ in 0..steps.unsigned_abs() {
                self.report(Some(button), Action::Press);
            }
            return;
        }
        let mode = *self.tab.term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs without mouse support get arrow keys.
            let key = if steps < 0 { b'A' } else { b'B' };
            let app = mode.contains(TermMode::APP_CURSOR);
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

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // With fractional scaling the preferred scale comes from wp_fractional_scale.
        if self.fractional.is_none() {
            self.set_scale(factor.max(1) as u32 * 120);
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
        self.clip.add_seat(qh, &seat);
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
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
        if self.tab.term.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(b"\x1b[I");
        }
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
        self.stop_repeat();
        if self.tab.term.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(b"\x1b[O");
        }
        self.full = true;
        self.dirty = true;
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.serial = serial;
        self.stop_repeat();
        self.key(&event);
        if let Some((delay, interval)) = self.repeat_info
            && !is_modifier(event.keysym)
        {
            let code = event.raw_code;
            let token = self
                .handle
                .insert_source(Timer::from_duration(delay), move |_, _, app| {
                    app.key(&event);
                    TimeoutAction::ToDuration(interval)
                });
            if let Ok(token) = token {
                self.repeating = Some((code, token));
            }
        }
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat_info = match info {
            RepeatInfo::Repeat { rate, delay } => Some((
                Duration::from_millis(u64::from(delay)),
                Duration::from_micros(1_000_000 / u64::from(rate.get())),
            )),
            RepeatInfo::Disable => None,
        };
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, event: KeyEvent) {
        self.key(&event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self
            .repeating
            .as_ref()
            .is_some_and(|(code, _)| *code == event.raw_code)
        {
            self.stop_repeat();
        }
    }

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
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            self.pointer_at = event.position;
            match &event.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(shapes) = &self.shapes {
                        let device = self
                            .shape_device
                            .get_or_insert_with(|| shapes.get_shape_device(pointer, &self.qh));
                        device.set_shape(*serial, Shape::Text);
                    }
                }
                PointerEventKind::Leave { .. } => {}
                PointerEventKind::Motion { .. } => self.mouse_motion(),
                PointerEventKind::Press { button, serial, .. } => {
                    self.serial = *serial;
                    self.mouse_button(*button, true);
                }
                PointerEventKind::Release { button, .. } => self.mouse_button(*button, false),
                PointerEventKind::Axis { vertical, .. } => {
                    // Three lines a notch; touchpads by distance.
                    let steps = if vertical.discrete != 0 {
                        vertical.discrete * 3
                    } else {
                        (vertical.absolute / 10.0).round() as i32
                    };
                    if steps != 0 {
                        self.wheel(steps);
                    }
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

/// User data for objects whose events we do not need.
pub struct Ignore;

impl<I: Proxy> Dispatch2<I, App> for Ignore {
    fn event(&self, _: &mut App, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<App>) {}
}

/// User data for wp_fractional_scale_v1: the window's preferred scale.
pub struct FractionalScale;

impl Dispatch2<WpFractionalScaleV1, App> for FractionalScale {
    fn event(
        &self,
        app: &mut App,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.set_scale(scale);
        }
    }
}

/// Modifier keys alone do not repeat.
fn is_modifier(sym: Keysym) -> bool {
    matches!(
        sym,
        Keysym::Shift_L
            | Keysym::Shift_R
            | Keysym::Control_L
            | Keysym::Control_R
            | Keysym::Alt_L
            | Keysym::Alt_R
            | Keysym::Super_L
            | Keysym::Super_R
            | Keysym::Meta_L
            | Keysym::Meta_R
            | Keysym::ISO_Level3_Shift
            | Keysym::Caps_Lock
            | Keysym::Num_Lock
    )
}
