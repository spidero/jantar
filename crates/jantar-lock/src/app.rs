//! The locker: locks the session (ext-session-lock-v1), covers every monitor with a lock
//! surface, takes the password from the keyboard and unlocks when PAM accepts it.
//!
//! Safety comes from the protocol: while the session is locked the compositor shows only
//! the lock surfaces and sends them all input. If this program dies, the session stays
//! locked (the compositor blanks the screen) until another locker takes over; jantar-shell
//! starts it again.

use std::time::Duration;

use chrono::Local;
use jantar_config::Config;
use jantar_ui::Text;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop,
            channel::{self, Sender},
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, QueueHandle,
            globals::registry_queue_init,
            protocol::{
                wl_keyboard::WlKeyboard, wl_output::WlOutput, wl_seat::WlSeat, wl_shm, wl_surface::WlSurface,
            },
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface, SessionLockSurfaceConfigure,
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};

use crate::auth;
use crate::draw::{self, Field, Picture, View};
use crate::tr::Lang;

/// Longest password taken, in characters.
const MAX_PASSWORD: usize = 256;

/// How `run` ended without unlocking.
#[derive(Debug)]
pub enum Failure {
    /// The session was never locked (no protocol, or another locker holds it): nothing
    /// to take over.
    NotLocked(String),
    /// Something broke while locked: the session stays locked, so another locker should
    /// take over.
    Broken(String),
}

/// One monitor's lock surface.
struct Screen {
    output: WlOutput,
    surface: SessionLockSurface,
    /// Logical size from the compositor (0 until configured).
    size: (u32, u32),
    scale: u32,
    /// The blurred wallpaper at the current size and scale.
    backdrop: Option<tiny_skia::Pixmap>,
}

pub struct Lock {
    registry: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    compositor: CompositorState,
    shm: Shm,
    pool: Option<SlotPool>,
    qh: QueueHandle<Lock>,
    session: Option<SessionLock>,
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    config: Config,
    lang: Lang,
    user: String,
    picture: Option<Picture>,
    text: Text,
    password: String,
    field: Field,
    checking: bool,
    answers: Sender<bool>,
    /// Ended: unlocked, or the lock was refused.
    done: bool,
    /// The lock was refused (another locker holds it, or the compositor said no).
    refused: bool,
}

/// Lock the session; returns when it is unlocked (Ok), or how it failed.
pub fn run(config: Config, picture: Option<Picture>, user: String) -> Result<(), Failure> {
    // Everything that may fail comes before the lock is asked for: a failure then leaves
    // the session as it was.
    let setup = |what: &str, e: &dyn std::fmt::Display| Failure::NotLocked(format!("{what}: {e}"));
    let conn = Connection::connect_to_env().map_err(|e| setup("Wayland", &e))?;
    let (globals, queue) = registry_queue_init::<Lock>(&conn).map_err(|e| setup("Wayland globals", &e))?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, Lock> =
        EventLoop::try_new().map_err(|e| setup("event loop", &e))?;
    let handle = event_loop.handle();
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|e| setup("Wayland source", &e))?;

    // PAM's answers come back from its thread.
    let (answers, answer_rx) = channel::channel::<bool>();
    handle
        .insert_source(answer_rx, |event, _, lock: &mut Lock| {
            if let channel::Event::Msg(ok) = event {
                lock.answered(ok);
            }
        })
        .map_err(|e| setup("event loop", &e))?;
    // The clock: redraw at every full minute.
    handle
        .insert_source(
            Timer::from_duration(until_next_minute()),
            |_, _, lock: &mut Lock| {
                lock.redraw_all();
                TimeoutAction::ToDuration(until_next_minute())
            },
        )
        .map_err(|e| setup("event loop", &e))?;
    let compositor = CompositorState::bind(&globals, &qh).map_err(|e| setup("wl_compositor", &e))?;
    let shm = Shm::bind(&globals, &qh).map_err(|e| setup("wl_shm", &e))?;

    let session = SessionLockState::new(&globals, &qh).lock(&qh).map_err(|e| {
        setup(
            "the compositor cannot lock the session (no ext-session-lock-v1)",
            &e,
        )
    })?;

    let mut lock = Lock {
        registry: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        seat_state: SeatState::new(&globals, &qh),
        compositor,
        shm,
        pool: None,
        qh,
        session: Some(session),
        screens: Vec::new(),
        keyboard: None,
        lang: jantar_config::Lang::detect(),
        config,
        user,
        picture,
        text: Text::new(),
        // Room enough from the start: growing would leave copies in freed memory.
        password: String::with_capacity(MAX_PASSWORD * 4),
        field: Field::Empty,
        checking: false,
        answers,
        done: false,
        refused: false,
    };
    while !lock.done {
        if let Err(e) = event_loop.dispatch(None, &mut lock) {
            return Err(if lock.session.as_ref().is_some_and(SessionLock::is_locked) {
                Failure::Broken(format!("event loop: {e}"))
            } else {
                Failure::NotLocked(format!("event loop: {e}"))
            });
        }
    }
    // Make sure the compositor has the unlock before the connection goes.
    let _ = conn.roundtrip();
    if lock.refused {
        Err(Failure::NotLocked(
            "the session could not be locked (another locker holds it?)".into(),
        ))
    } else {
        Ok(())
    }
}

fn until_next_minute() -> Duration {
    let now = Local::now();
    let secs = 60 - u64::from(chrono::Timelike::second(&now));
    Duration::from_secs(secs.max(1))
}

impl Lock {
    fn add_screen(&mut self, output: WlOutput) {
        let Some(session) = &self.session else {
            return;
        };
        if !session.is_locked() || self.screens.iter().any(|s| s.output == output) {
            return;
        }
        let surface = self.compositor.create_surface(&self.qh);
        let surface = session.create_lock_surface(surface, &output, &self.qh);
        self.screens.push(Screen {
            output,
            surface,
            size: (0, 0),
            scale: 1,
            backdrop: None,
        });
    }

    fn screen_of(&self, surface: &WlSurface) -> Option<usize> {
        self.screens
            .iter()
            .position(|s| s.surface.wl_surface() == surface)
    }

    fn redraw_all(&mut self) {
        for i in 0..self.screens.len() {
            self.draw(i);
        }
    }

    fn draw(&mut self, i: usize) {
        let screen = &mut self.screens[i];
        let (lw, lh) = screen.size;
        if lw == 0 || lh == 0 {
            return;
        }
        let (w, h) = (lw * screen.scale, lh * screen.scale);
        if screen
            .backdrop
            .as_ref()
            .is_none_or(|b| (b.width(), b.height()) != (w, h))
        {
            screen.backdrop = draw::backdrop(self.picture.as_ref(), self.config.wallpaper.color, w, h);
        }
        let Some(mut pm) = screen.backdrop.clone() else {
            return;
        };
        let now = Local::now();
        let time = now.format("%H:%M").to_string();
        let date = jantar_config::full_date(self.lang, now.date_naive());
        let view = View {
            theme: &self.config.theme,
            lang: self.lang,
            time: &time,
            date: &date,
            user: &self.user,
            field: self.field,
            scale: screen.scale as f32,
        };
        draw::view(&mut pm, &mut self.text, &view);

        let len = (w * h * 4) as usize;
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new(len, &self.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::error!("shm pool: {e}");
                    return;
                }
            },
        };
        let (buffer, canvas) =
            match pool.create_buffer(w as i32, h as i32, (w * 4) as i32, wl_shm::Format::Abgr8888) {
                Ok(b) => b,
                Err(e) => {
                    log::error!("buffer: {e}");
                    return;
                }
            };
        canvas[..len].copy_from_slice(pm.data());
        let surface = screen.surface.wl_surface();
        surface.set_buffer_scale(screen.scale as i32);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.commit();
    }

    fn key(&mut self, event: &KeyEvent) {
        if self.checking {
            return;
        }
        match event.keysym {
            Keysym::Return | Keysym::KP_Enter => {
                if self.password.is_empty() {
                    return;
                }
                self.checking = true;
                self.field = Field::Checking;
                let password = std::mem::take(&mut self.password);
                let user = self.user.clone();
                let answers = self.answers.clone();
                let spawned = std::thread::Builder::new()
                    .name("jantar-lock-pam".into())
                    .spawn(move || {
                        let _ = answers.send(auth::check(&user, password));
                    });
                if let Err(e) = spawned {
                    log::error!("cannot start the password check: {e}");
                    self.answered(false);
                }
            }
            Keysym::BackSpace => {
                self.password.pop();
                self.field = self.typed();
            }
            Keysym::Escape => {
                auth::wipe(&mut self.password);
                self.field = Field::Empty;
            }
            _ => {
                let Some(text) = &event.utf8 else { return };
                if text.chars().any(char::is_control) {
                    return;
                }
                if self.password.chars().count() + text.chars().count() > MAX_PASSWORD {
                    return;
                }
                self.password.push_str(text);
                self.field = self.typed();
            }
        }
        self.redraw_all();
    }

    fn typed(&self) -> Field {
        match self.password.chars().count() {
            0 => Field::Empty,
            n => Field::Typed(n),
        }
    }

    /// PAM's answer.
    fn answered(&mut self, ok: bool) {
        self.checking = false;
        if ok {
            log::info!("unlocked");
            if let Some(session) = self.session.take() {
                session.unlock();
            }
            self.screens.clear();
            self.done = true;
            return;
        }
        self.field = Field::Wrong;
        self.redraw_all();
    }
}

impl SessionLockHandler for Lock {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        log::info!("session locked");
        let outputs: Vec<WlOutput> = self.output_state.outputs().collect();
        for output in outputs {
            self.add_screen(output);
        }
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        // Refused before it was locked (another locker), or taken away.
        let was_locked = self.session.as_ref().is_some_and(SessionLock::is_locked);
        log::warn!("the session lock finished (locked before: {was_locked})");
        self.session = None;
        self.refused = !was_locked;
        self.done = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        if let Some(i) = self.screen_of(surface.wl_surface()) {
            self.screens[i].size = configure.new_size;
            self.draw(i);
        }
    }
}

impl CompositorHandler for Lock {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        if let Some(i) = self.screen_of(surface) {
            self.screens[i].scale = factor.max(1) as u32;
            self.draw(i);
        }
    }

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

impl OutputHandler for Lock {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    /// A monitor plugged in while locked is covered too.
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.add_screen(output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.screens.retain(|s| s.output != output);
    }
}

impl SeatHandler for Lock {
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
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(k) => self.keyboard = Some(k),
                Err(e) => log::warn!("keyboard: {e}"),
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
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl KeyboardHandler for Lock {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: &WlSurface, _: u32) {}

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
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }

    fn update_repeat_info(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: RepeatInfo) {}
}

impl ShmHandler for Lock {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(Lock);

impl ProvidesRegistryState for Lock {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(Lock);
