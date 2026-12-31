//! The on-screen keyboard: wvkbd, a small program of its own, shown and hidden by the panel's
//! "screen-keyboard" widget and `jantar-shell msg screen-keyboard-toggle`. Started when it is
//! first asked for and kept hidden after that, so it comes back at once; it ends with the
//! shell. It cannot come over the lock screen: a session lock covers every other program.

use std::path::Path;
use std::process::{Child, Command, Stdio};

use jantar_config::{Color, Theme, find_program};
use rustix::process::{Pid, Signal, kill_process};

/// The program, from the package "wvkbd".
const PROGRAM: &str = "wvkbd-mobintl";

#[derive(Default)]
pub struct Keyboard {
    child: Option<Child>,
    shown: bool,
}

impl Keyboard {
    /// Show it, or hide it when it is shown; whether it is shown now. An error: it could not
    /// be started (not installed).
    pub fn toggle(&mut self, theme: &Theme, text_scale: u32) -> Result<bool, String> {
        if !self.runs() {
            self.start(theme, text_scale, false)?;
        } else {
            // What it does with these: USR1 hides it, USR2 shows it.
            self.signal(if self.shown { Signal::USR1 } else { Signal::USR2 });
            self.shown = !self.shown;
        }
        Ok(self.shown)
    }

    /// New colours or another size of text: it knows them only from its start.
    pub fn restyle(&mut self, theme: &Theme, text_scale: u32) {
        if !self.runs() {
            return;
        }
        let hidden = !self.shown;
        self.stop();
        if let Err(e) = self.start(theme, text_scale, hidden) {
            log::warn!("{PROGRAM}: {e}");
        }
    }

    /// Whether it ended by itself though it should be shown.
    pub fn gave_up(&mut self) -> bool {
        self.shown && !self.runs()
    }

    fn runs(&mut self) -> bool {
        if let Some(child) = &mut self.child
            && !matches!(child.try_wait(), Ok(None))
        {
            self.child = None;
            self.shown = false;
        }
        self.child.is_some()
    }

    fn start(&mut self, theme: &Theme, text_scale: u32, hidden: bool) -> Result<(), String> {
        let program = find_program("", &[PROGRAM]).ok_or("not installed")?;
        // With util-linux's setpriv it ends also when the shell crashes: the next shell would
        // start a second one over it.
        let mut command = match find_program("", &["setpriv"]) {
            Some(setpriv) => {
                let mut c = Command::new(setpriv);
                c.args(["--pdeathsig", "TERM"]).arg(&program);
                c
            }
            None => Command::new(&program),
        };
        let child = command
            .args(options(theme, text_scale, hidden))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Why it ended, if it does, is in the shell's log.
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| e.to_string())?;
        log::info!("started {} (pid {})", Path::new(PROGRAM).display(), child.id());
        self.child = Some(child);
        self.shown = !hidden;
        Ok(())
    }

    fn signal(&self, signal: Signal) {
        if let Some(pid) = self.child.as_ref().and_then(|c| Pid::from_raw(c.id() as i32)) {
            let _ = kill_process(pid, signal);
        }
    }

    fn stop(&mut self) {
        self.signal(Signal::TERM);
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || child.wait());
        }
        self.shown = false;
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.stop();
    }
}

/// wvkbd's options for the theme.
fn options(theme: &Theme, text_scale: u32, hidden: bool) -> Vec<String> {
    let hex = |c: Color| format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    // A key a little off the background, the special ones a little more.
    let mix = |part: f32| {
        let one = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part).round() as u8;
        let (b, f) = (theme.background, theme.foreground);
        format!("{:02x}{:02x}{:02x}", one(b.r, f.r), one(b.g, f.g), one(b.b, f.b))
    };
    let (keys, special) = (mix(0.14), mix(0.06));
    let (accent, text) = (hex(theme.accent), hex(theme.foreground));
    let size = theme.font_size.get().max(8) * 3 / 2;
    let mut out = Vec::new();
    for (option, value) in [
        ("-H", (280 * text_scale / 100).to_string()),
        ("-L", (240 * text_scale / 100).to_string()),
        ("-R", "6".to_owned()),
        ("--fn", format!("{} {size}", theme.font)),
        ("--bg", hex(theme.background)),
        ("--fg", keys),
        ("--fg-sp", special),
        ("--press", accent.clone()),
        ("--press-sp", accent.clone()),
        ("--swipe", accent.clone()),
        ("--swipe-sp", accent),
        ("--text", text.clone()),
        ("--text-sp", text),
    ] {
        out.extend([option.to_owned(), value]);
    }
    if hidden {
        out.push("--hidden".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_carry_the_theme() {
        let theme = Theme::default();
        let list = options(&theme, 150, true);
        let after = |o: &str| {
            let at = list.iter().position(|x| x == o).expect(o);
            list[at + 1].clone()
        };
        assert_eq!(after("-L"), "360");
        assert_eq!(format!("#{}", after("--press")), theme.accent.to_string());
        assert_ne!(after("--fg"), after("--bg"));
        assert!(after("--fn").starts_with(&theme.font));
        assert_eq!(list.last().map(String::as_str), Some("--hidden"));
        assert!(!options(&theme, 100, false).contains(&"--hidden".to_owned()));
    }
}
