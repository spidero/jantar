//! The locker: locks the session (ext-session-lock-v1), covers every monitor with a lock
//! surface, takes the password from the keyboard and unlocks when PAM accepts it.
//!
//! Safety comes from the protocol: while the session is locked the compositor shows only
//! the lock surfaces and sends them all input. If this program dies, the session stays
//! locked (the compositor blanks the screen) until another locker takes over; jantar-shell
//! starts it again.

use std::time::Duration;

use jantar_config::Config;
use jantar_ui::Text;
use smithay_client_toolkit::reexports::client::protocol::wl_pointer::WlPointer;
use smithay_client_toolkit::seat::pointer::{
    CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::protocols::wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
            wp_fractional_scale_v1::{self, WpFractionalScaleV1},
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    reexports::{
        calloop::{
            EventLoop, LoopHandle, RegistrationToken,
            channel::{self, Sender},
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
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
use crate::draw::{self, Control, Field, Picture, View};
use crate::greetd::{Login, Step};
use crate::greeter::{self, Last, Session, User};
use crate::tr::{Lang, Msg, tr};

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

/// What the screen is for.
pub enum For {
    /// Locking this user's session.
    Session(String),
    /// Logging in, before any session.
    Greeter(Box<Greeter>),
}

/// The login screen's state.
pub struct Greeter {
    users: Vec<User>,
    /// The chosen one; `users.len()`: another one, whose name is typed.
    user: usize,
    /// The typed name, once it is given.
    other: Option<String>,
    sessions: Vec<Session>,
    session: usize,
    last: Last,
    focus: Control,
    /// A login that waits for an answer: greetd's question and whether to hide what is typed.
    asked: Option<(Login, String, bool)>,
    /// Why the last login failed, when it was not the password.
    broken: bool,
}

impl Greeter {
    pub fn new() -> Self {
        let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
        // JANTAR_GREETER_PASSWD: other accounts, for tests.
        let passwd = std::env::var("JANTAR_GREETER_PASSWD").unwrap_or_else(|_| "/etc/passwd".into());
        let lang = std::env::var("LC_ALL")
            .ok()
            .filter(|l| !l.is_empty())
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        let last = Last::load(Last::path().as_deref());
        let users = greeter::users(&read(&passwd), greeter::uid_range(&read("/etc/login.defs")));
        let user = last
            .user
            .as_ref()
            .and_then(|l| users.iter().position(|u| u.name == *l))
            .unwrap_or(0);
        let mut g = Self {
            user,
            users,
            other: None,
            sessions: greeter::sessions(&greeter::session_dirs(), &lang, &greeter::installed),
            session: 0,
            last,
            focus: Control::Field,
            asked: None,
            broken: false,
        };
        log::info!(
            "login screen: {} users, {} sessions",
            g.users.len(),
            g.sessions.len()
        );
        g.last_session();
        g
    }

    /// The account to log in; None while its name is still to be typed.
    fn name(&self) -> Option<&str> {
        match self.users.get(self.user) {
            Some(u) => Some(&u.name),
            None => self.other.as_deref(),
        }
    }

    fn label(&self, lang: Lang) -> &str {
        match self.users.get(self.user) {
            Some(u) => &u.label,
            None => self.other.as_deref().unwrap_or(tr(lang, Msg::OtherUser)),
        }
    }

    /// The session the chosen user had the last time, or the first one (Jantar).
    fn last_session(&mut self) {
        self.session = self
            .name()
            .and_then(|n| self.last.session_of(n))
            .and_then(|id| self.sessions.iter().position(|s| s.id == id))
            .unwrap_or(0);
    }

    fn give_up(&mut self) {
        if let Some((mut login, ..)) = self.asked.take() {
            login.cancel();
        }
    }

    fn change_user(&mut self, by: isize) {
        self.give_up();
        let all = self.users.len() as isize + 1;
        self.user = (self.user as isize + by).rem_euclid(all) as usize;
        self.other = None;
        self.last_session();
    }

    fn change_session(&mut self) {
        self.session = (self.session + 1) % self.sessions.len().max(1);
    }

    /// Tab: the next control, the arrows left out (the arrow keys change the user).
    fn next_focus(&mut self, back: bool) {
        let mut order = vec![Control::Field, Control::Restart, Control::PowerOff];
        if !self.sessions.is_empty() {
            order.insert(1, Control::Session);
        }
        let at = order.iter().position(|c| *c == self.focus).unwrap_or(0);
        let step = if back { order.len() - 1 } else { 1 };
        self.focus = order[(at + step) % order.len()];
    }
}

/// `systemctl reboot` or `poweroff`; logind lets the login screen's account.
fn power(what: &str) {
    match std::process::Command::new("systemctl").arg(what).spawn() {
        Ok(mut child) => {
            let what = what.to_owned();
            std::thread::spawn(move || match child.wait() {
                Ok(s) if s.success() => {}
                other => log::error!("systemctl {what}: {other:?}"),
            });
        }
        Err(e) => log::error!("systemctl {what}: {e}"),
    }
}

/// What comes back from the thread that checks the password.
enum Checked {
    /// The locker's PAM: right or wrong.
    Pam(bool),
    Greetd(Step),
}

/// One monitor's lock surface.
struct Screen {
    output: WlOutput,
    surface: SessionLockSurface,
    /// Logical size from the compositor (0 until configured).
    size: (u32, u32),
    /// Scale in 1/120 units (wp_fractional_scale_v1), else the integer scale * 120.
    scale120: u32,
    /// With both, buffers are drawn at the exact device size and mapped by the viewport.
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    /// The blurred wallpaper at the current size and scale.
    backdrop: Option<tiny_skia::Pixmap>,
    /// Where the login screen's controls are, in logical pixels.
    hits: Vec<(Control, [f32; 4])>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        if let Some(f) = self.fractional.take() {
            f.destroy();
        }
    }
}

pub struct Lock {
    registry: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    compositor: CompositorState,
    shm: Shm,
    viewporter: Option<WpViewporter>,
    fractions: Option<WpFractionalScaleManagerV1>,
    pool: Option<SlotPool>,
    qh: QueueHandle<Lock>,
    session: Option<SessionLock>,
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    /// Only on the login screen: the locker has nothing to click.
    pointer: Option<ThemedPointer>,
    shift: bool,
    /// For the key repeat timer.
    loop_handle: LoopHandle<'static, Lock>,
    /// Key repeat from the compositor (delay, interval); None: off.
    repeat_info: Option<(Duration, Duration)>,
    /// Held Backspace repeating (our own timer: sctk's breaks the event loop here).
    repeating: Option<RegistrationToken>,
    config: Config,
    lang: Lang,
    purpose: For,
    picture: Option<Picture>,
    text: Text,
    password: String,
    field: Field,
    checking: bool,
    answers: Sender<Checked>,
    /// Ended: unlocked, or the lock was refused.
    done: bool,
    /// The lock was refused (another locker holds it, or the compositor said no).
    refused: bool,
}

/// Lock the session; returns when it is unlocked (Ok), or how it failed.
pub fn run(config: Config, picture: Option<Picture>, purpose: For) -> Result<(), Failure> {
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
    let (answers, answer_rx) = channel::channel::<Checked>();
    handle
        .insert_source(answer_rx, |event, _, lock: &mut Lock| match event {
            channel::Event::Msg(Checked::Pam(ok)) => lock.answered(ok),
            channel::Event::Msg(Checked::Greetd(step)) => lock.greeted(step),
            channel::Event::Closed => {}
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
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, Ignore).ok();
    let fractions: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, Ignore).ok();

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
        viewporter,
        fractions,
        pool: None,
        qh,
        session: Some(session),
        screens: Vec::new(),
        keyboard: None,
        pointer: None,
        shift: false,
        loop_handle: handle.clone(),
        repeat_info: Some((Duration::from_millis(600), Duration::from_millis(40))),
        repeating: None,
        lang: jantar_config::Lang::detect(),
        config,
        purpose,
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
    let secs = 60 - jantar_config::time::unix_seconds().rem_euclid(60) as u64;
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
        let (viewport, fractional) = match (&self.viewporter, &self.fractions) {
            (Some(v), Some(f)) => (
                Some(v.get_viewport(&surface, &self.qh, Ignore)),
                Some(f.get_fractional_scale(&surface, &self.qh, FractionalScale)),
            ),
            _ => (None, None),
        };
        let surface = session.create_lock_surface(surface, &output, &self.qh);
        self.screens.push(Screen {
            output,
            surface,
            size: (0, 0),
            scale120: 120,
            fractional,
            viewport,
            backdrop: None,
            hits: Vec::new(),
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
        let device = |v: u32| ((v * screen.scale120 + 60) / 120).max(1);
        let (w, h) = (device(lw), device(lh));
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
        let now = jantar_config::time::now();
        let time = now.strftime("%H:%M").to_string();
        let date = jantar_config::full_date(self.lang, now.date());
        let mut view = View {
            theme: &self.config.theme,
            lang: self.lang,
            time: &time,
            date: &date,
            user: "",
            field: self.field,
            scale: screen.scale120 as f32 / 120.0,
            hint: None,
            shown: None,
            problem: None,
        };
        match &self.purpose {
            For::Session(user) => {
                view.user = user;
                draw::view(&mut pm, &mut self.text, &view);
            }
            For::Greeter(g) => {
                view.user = g.label(self.lang);
                view.problem = g.broken.then(|| tr(self.lang, Msg::LoginBroken));
                match &g.asked {
                    Some((_, question, secret)) => {
                        view.hint = (!question.is_empty()).then_some(question.as_str());
                        view.shown = (!secret).then_some(self.password.as_str());
                    }
                    None if g.name().is_none() => {
                        view.hint = Some(tr(self.lang, Msg::UserName));
                        view.shown = Some(&self.password);
                    }
                    None => {}
                }
                draw::view(&mut pm, &mut self.text, &view);
                let session = g.sessions.get(g.session).map(|s| s.name.as_str());
                screen.hits = draw::controls(&mut pm, &mut self.text, &view, session, g.focus);
            }
        }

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
        match &screen.viewport {
            Some(viewport) => viewport.set_destination(lw as i32, lh as i32),
            None => surface.set_buffer_scale((screen.scale120 / 120) as i32),
        }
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
        if self.greeter_key(event.keysym) {
            self.redraw_all();
            return;
        }
        match event.keysym {
            Keysym::Return | Keysym::KP_Enter => {
                let For::Session(user) = &self.purpose else {
                    self.log_in();
                    self.redraw_all();
                    return;
                };
                if self.password.is_empty() {
                    return;
                }
                self.checking = true;
                self.field = Field::Checking;
                let password = std::mem::take(&mut self.password);
                let user = user.clone();
                let answers = self.answers.clone();
                let spawned = std::thread::Builder::new()
                    .name("jantar-lock-pam".into())
                    .spawn(move || {
                        let _ = answers.send(Checked::Pam(auth::check(&user, password)));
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
                self.clear();
                if let For::Greeter(g) = &mut self.purpose {
                    g.give_up();
                    g.other = None;
                }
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

    fn clear(&mut self) {
        auth::wipe(&mut self.password);
        self.password.reserve(MAX_PASSWORD * 4);
        self.field = Field::Empty;
    }

    /// The login screen's own keys; false: the key is for the field.
    fn greeter_key(&mut self, key: Keysym) -> bool {
        let For::Greeter(g) = &mut self.purpose else {
            return false;
        };
        match key {
            Keysym::Up => self.act(Control::PreviousUser),
            Keysym::Down => self.act(Control::NextUser),
            Keysym::Tab | Keysym::ISO_Left_Tab => g.next_focus(self.shift || key == Keysym::ISO_Left_Tab),
            Keysym::Return | Keysym::KP_Enter | Keysym::space if g.focus != Control::Field => {
                let control = g.focus;
                self.act(control);
            }
            Keysym::Left | Keysym::Right if g.focus == Control::Session => self.act(Control::Session),
            _ => {
                // Typing goes to the field wherever the focus was.
                g.focus = Control::Field;
                return false;
            }
        }
        true
    }

    /// A control of the login screen used, by a click or a key.
    fn act(&mut self, control: Control) {
        let For::Greeter(g) = &mut self.purpose else {
            return;
        };
        match control {
            Control::Field => g.focus = Control::Field,
            Control::PreviousUser | Control::NextUser => {
                g.change_user(if control == Control::NextUser { 1 } else { -1 });
                g.focus = Control::Field;
                self.clear();
            }
            Control::Session => g.change_session(),
            Control::Restart => power("reboot"),
            Control::PowerOff => power("poweroff"),
        }
    }

    /// Enter on the login screen: the typed name, the password, or an answer to greetd.
    fn log_in(&mut self) {
        let For::Greeter(g) = &mut self.purpose else {
            return;
        };
        let mut typed = std::mem::take(&mut self.password);
        self.password.reserve(MAX_PASSWORD * 4);
        self.field = Field::Empty;
        let Some(user) = g.name().map(str::to_owned) else {
            typed = typed.trim().to_owned();
            if !typed.is_empty() {
                g.other = Some(typed);
                g.last_session();
            }
            return;
        };
        let asked = g.asked.take();
        g.broken = false;
        self.checking = true;
        self.field = Field::Checking;
        let answers = self.answers.clone();
        let spawned = std::thread::Builder::new()
            .name("jantar-greetd".into())
            .spawn(move || {
                let step = match asked {
                    Some((login, ..)) => login.answer(typed),
                    // Nothing typed: PAM may let in without a password, or ask for a fingerprint.
                    None => Login::begin(&user, (!typed.is_empty()).then_some(typed)),
                };
                let _ = answers.send(Checked::Greetd(step));
            });
        if let Err(e) = spawned {
            self.greeted(Step::Broken(format!("cannot start a thread: {e}")));
        }
    }

    /// greetd's answer.
    fn greeted(&mut self, step: Step) {
        self.checking = false;
        let For::Greeter(g) = &mut self.purpose else {
            return;
        };
        self.field = Field::Wrong;
        match step {
            Step::No => log::info!("login refused"),
            Step::Broken(e) => {
                log::error!("login: {e}");
                g.broken = true;
            }
            Step::Ask { login, text, secret } => {
                g.asked = Some((login, text, secret));
                self.field = Field::Empty;
            }
            Step::In(login) => match (g.name().map(str::to_owned), g.sessions.get(g.session)) {
                (Some(user), Some(session)) => match login.start(&session.command, &session.env()) {
                    Ok(()) => {
                        log::info!("logged in, session {}", session.id);
                        g.last.note(&user, &session.id);
                        if let Some(path) = Last::path()
                            && let Err(e) = g.last.save(&path)
                        {
                            log::warn!("{}: {e}", path.display());
                        }
                        self.finish();
                        return;
                    }
                    Err(e) => {
                        log::error!("session: {e}");
                        g.broken = true;
                    }
                },
                _ => {
                    log::error!("no session to start in {:?}", greeter::session_dirs());
                    let mut login = login;
                    login.cancel();
                    g.broken = true;
                }
            },
        }
        self.redraw_all();
    }

    fn finish(&mut self) {
        if let Some(session) = self.session.take() {
            session.unlock();
        }
        self.screens.clear();
        self.done = true;
    }

    fn stop_repeat(&mut self) {
        if let Some(token) = self.repeating.take() {
            self.loop_handle.remove(token);
        }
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
            self.finish();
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
        if let Some(i) = self.screen_of(surface)
            && self.screens[i].fractional.is_none()
        {
            self.screens[i].scale120 = factor.max(1) as u32 * 120;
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
        if capability == Capability::Pointer
            && self.pointer.is_none()
            && matches!(self.purpose, For::Greeter(_))
        {
            let surface = self.compositor.create_surface(qh);
            let theme = ThemeSpec::default();
            match self.seat_state.get_pointer_with_theme::<_, ()>(
                qh,
                &seat,
                self.shm.wl_shm(),
                surface,
                theme,
            ) {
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
        if capability == Capability::Pointer {
            self.pointer = None;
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

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: &WlSurface, _: u32) {
        self.stop_repeat();
    }

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, event: KeyEvent) {
        self.stop_repeat();
        self.key(&event);
        // Only Backspace repeats: a held letter would type the password wrong unseen.
        if event.keysym == Keysym::BackSpace
            && let Some((delay, interval)) = self.repeat_info
        {
            let token = self
                .loop_handle
                .insert_source(Timer::from_duration(delay), move |_, _, lock| {
                    lock.key(&event);
                    TimeoutAction::ToDuration(interval)
                });
            self.repeating = token.map_err(|e| log::warn!("key repeat: {e}")).ok();
        }
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, event: KeyEvent) {
        if event.keysym == Keysym::BackSpace {
            self.key(&event);
        }
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlKeyboard, _: u32, _: KeyEvent) {
        self.stop_repeat();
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
        self.shift = modifiers.shift;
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
}

impl PointerHandler for Lock {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some(p) = &self.pointer
                        && let Err(e) = p.set_cursor(conn, CursorIcon::Default)
                    {
                        log::debug!("pointer image: {e}");
                    }
                }
                PointerEventKind::Press { button: 0x110, .. } if !self.checking => {
                    let (x, y) = (event.position.0 as f32, event.position.1 as f32);
                    let hit = self.screen_of(&event.surface).and_then(|i| {
                        let hits = &self.screens[i].hits;
                        let inside = |r: &[f32; 4]| {
                            (r[0]..r[0] + r[2]).contains(&x) && (r[1]..r[1] + r[3]).contains(&y)
                        };
                        hits.iter().find(|(_, r)| inside(r)).map(|(c, _)| *c)
                    });
                    if let Some(control) = hit {
                        self.act(control);
                        self.redraw_all();
                    }
                }
                _ => {}
            }
        }
    }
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

/// User data for objects whose events we do not need.
pub struct Ignore;

impl<I: Proxy> Dispatch2<I, Lock> for Ignore {
    fn event(&self, _: &mut Lock, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<Lock>) {}
}

/// User data for wp_fractional_scale_v1: a screen's preferred scale.
pub struct FractionalScale;

impl Dispatch2<WpFractionalScaleV1, Lock> for FractionalScale {
    fn event(
        &self,
        lock: &mut Lock,
        obj: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Lock>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(i) = lock
                .screens
                .iter()
                .position(|s| s.fractional.as_ref() == Some(obj))
            && lock.screens[i].scale120 != scale.max(1)
        {
            lock.screens[i].scale120 = scale.max(1);
            lock.draw(i);
        }
    }
}
