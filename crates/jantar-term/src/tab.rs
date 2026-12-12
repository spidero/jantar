//! One terminal: a program on a pseudo-terminal and the emulated screen.
//!
//! The PTY is read in the event loop (no thread per terminal): bytes go through the
//! vte parser into alacritty's `Term`. What the terminal answers (cursor position,
//! device attributes…) comes back as events and is written to the PTY.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config as TermConfig, Osc52};
use alacritty_terminal::tty::{self, Options, Pty, Shell};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor, StdSyncHandler};
use smithay_client_toolkit::reexports::calloop::RegistrationToken;

/// Events the terminal sends while it parses, handled after each read.
#[derive(Clone, Default)]
pub struct Events(Rc<RefCell<Vec<Event>>>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

/// What a read from the PTY gave.
pub enum Input {
    /// Bytes were parsed (more may wait).
    Data,
    /// Nothing more for now.
    Empty,
    /// The program and everything it started closed the terminal.
    Closed,
}

pub struct Tab {
    /// Unique in the process: event-loop sources find their tab by it.
    pub id: u64,
    pub term: Term<Events>,
    parser: Processor<StdSyncHandler>,
    /// Kept for its lifetime: dropping it hangs up the program.
    pty: Pty,
    /// The PTY master, nonblocking (shared with `pty`).
    file: File,
    events: Events,
    /// Bytes the PTY did not take yet (a large paste).
    unwritten: Vec<u8>,
    pub title: String,
    /// The user's own name for the tab (a double click on it); empty = the program's title.
    pub name: String,
    pub size: WindowSize,
    /// The bell rang while the tab was in the background.
    pub bell: bool,
    /// Event-loop sources: the PTY reader, the writer while output waits, the
    /// synchronized-update timer, the program's end.
    pub reader: Option<RegistrationToken>,
    pub writer: Option<RegistrationToken>,
    pub sync_timer: Option<RegistrationToken>,
    pub ender: Option<RegistrationToken>,
    /// The program has ended (its pidfd said so): dropping the tab reaps it at once.
    pub exited: bool,
}

pub fn term_config(cfg: &jantar_config::Term) -> TermConfig {
    TermConfig {
        scrolling_history: cfg.scrollback.get() as usize,
        default_cursor_style: CursorStyle {
            shape: match cfg.cursor {
                jantar_config::CursorShape::Block => CursorShape::Block,
                jantar_config::CursorShape::Beam => CursorShape::Beam,
                jantar_config::CursorShape::Underline => CursorShape::Underline,
            },
            blinking: cfg.cursor_blink,
        },
        // Programs may not read or set the clipboard (decision 2026-12-06).
        osc52: Osc52::Disabled,
        ..TermConfig::default()
    }
}

impl Tab {
    /// Start `command` (or the configured shell, or the login shell) in a terminal of
    /// `size`.
    pub fn new(
        id: u64,
        cfg: &jantar_config::Term,
        command: &[String],
        cwd: Option<PathBuf>,
        size: WindowSize,
    ) -> io::Result<Self> {
        let shell = match command.split_first() {
            Some((program, args)) => Some(Shell::new(program.clone(), args.to_vec())),
            None => {
                let mut words = cfg.shell.split_whitespace().map(str::to_string);
                words.next().map(|program| Shell::new(program, words.collect()))
            }
        };
        let env = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "jantar-term"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let options = Options {
            shell,
            working_directory: cwd.filter(|d| d.is_dir()),
            drain_on_exit: false,
            env,
        };
        let pty = tty::new(&options, size, 0)?;
        let file = pty.file().try_clone()?;
        let events = Events::default();
        let dims = TermSize::new(usize::from(size.num_cols), usize::from(size.num_lines));
        let term = Term::new(term_config(cfg), &dims, events.clone());
        Ok(Self {
            id,
            term,
            parser: Processor::new(),
            pty,
            file,
            events,
            unwritten: Vec::new(),
            title: String::new(),
            name: String::new(),
            size,
            bell: false,
            reader: None,
            writer: None,
            sync_timer: None,
            ender: None,
            exited: false,
        })
    }

    /// Another handle on the PTY master, for the event loop to wait on.
    /// What the tab bar shows: the user's name, or else the program's title.
    pub fn shown_title(&self) -> &str {
        if self.name.is_empty() {
            &self.title
        } else {
            &self.name
        }
    }

    pub fn master(&self) -> io::Result<File> {
        self.file.try_clone()
    }

    /// A pidfd of the program: readable when it ends.
    pub fn pidfd(&self) -> io::Result<OwnedFd> {
        Ok(rustix::process::pidfd_open(
            self.pid(),
            rustix::process::PidfdFlags::empty(),
        )?)
    }

    fn pid(&self) -> rustix::process::Pid {
        rustix::process::Pid::from_child(self.pty.child())
    }

    /// The program's working directory (a new tab starts there).
    pub fn cwd(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid().as_raw_nonzero())).ok()
    }

    /// Ask the program to end (closing the tab) or make it (it did not listen).
    pub fn hang_up(&self, force: bool) {
        let signal = if force {
            rustix::process::Signal::KILL
        } else {
            rustix::process::Signal::HUP
        };
        let _ = rustix::process::kill_process(self.pid(), signal);
    }

    /// Read what the program wrote (at most `buf.len()` bytes) and parse it.
    pub fn read(&mut self, buf: &mut [u8]) -> Input {
        match self.file.read(buf) {
            Ok(0) => Input::Closed,
            Ok(n) => {
                self.parser.advance(&mut self.term, &buf[..n]);
                Input::Data
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {
                Input::Empty
            }
            // EIO: every process holding the terminal closed it.
            Err(_) => Input::Closed,
        }
    }

    /// Events from the last parse.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.0.borrow_mut())
    }

    /// Send `bytes` to the program; true when some wait for the PTY to accept them.
    pub fn write(&mut self, bytes: &[u8]) -> bool {
        self.unwritten.extend_from_slice(bytes);
        self.flush()
    }

    /// Write what is waiting; true when some still waits.
    pub fn flush(&mut self) -> bool {
        while !self.unwritten.is_empty() {
            match self.file.write(&self.unwritten) {
                Ok(0) => break,
                Ok(n) => {
                    self.unwritten.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    log::warn!("writing to the terminal: {e}");
                    self.unwritten.clear();
                }
            }
        }
        !self.unwritten.is_empty()
    }

    /// New grid size: the screen reflows and the program hears of it (SIGWINCH).
    pub fn resize(&mut self, size: WindowSize) {
        if (size.num_cols, size.num_lines, size.cell_width, size.cell_height)
            == (
                self.size.num_cols,
                self.size.num_lines,
                self.size.cell_width,
                self.size.cell_height,
            )
        {
            return;
        }
        self.size = size;
        self.term.resize(TermSize::new(
            usize::from(size.num_cols),
            usize::from(size.num_lines),
        ));
        self.pty.on_resize(size);
    }

    /// While a program updates the screen in one go (synchronized update), drawing
    /// waits until it ends or until this time.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    pub fn in_sync(&self) -> bool {
        self.parser.sync_bytes_count() > 0
    }

    /// The program did not end its synchronized update in time: show what came.
    pub fn stop_sync(&mut self) {
        self.parser.stop_sync(&mut self.term);
    }
}
