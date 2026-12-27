//! Speech for people who do not see the screen (`[accessibility] speech`): the shell says
//! what it shows itself, which no screen reader can read from it: the window in use, the
//! desktop, the application menu, the volume, notifications. Programs are read by Orca
//! (`[accessibility] screen_reader`), started here too.
//!
//! The words go to Speech Dispatcher over its socket (SSIP), on a thread of their own;
//! not through `spd-say`, whose arguments (a notification's text) other users could read.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use jantar_config::Lang;

/// The longest text said at once (characters): a notification may carry a whole mail.
const LONGEST: usize = 600;
/// Speech Dispatcher answers at once; one that does not is not waited for.
const ANSWER: Duration = Duration::from_secs(2);

/// How a text stands to the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What is in use now: cuts off the one before (SSIP "text").
    Now,
    /// Said to its end, after what is being said (SSIP "message").
    Whole,
}

#[derive(Debug, PartialEq, Eq)]
struct Say {
    kind: Kind,
    text: String,
    /// -100 to 100.
    rate: i32,
}

/// The speaking thread, started with the first words, and Orca.
#[derive(Default)]
pub struct Speech {
    tx: Option<Sender<Say>>,
    reader: Option<Child>,
}

impl Speech {
    /// Say `text`, at `rate` of `[accessibility] speech_rate`.
    pub fn say(&mut self, lang: Lang, rate: u32, kind: Kind, text: &str) {
        let text = tidy(text);
        if text.is_empty() {
            return;
        }
        let say = Say {
            kind,
            text,
            rate: rate as i32 * 2 - 100,
        };
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = channel();
            std::thread::spawn(move || speak(&rx, lang));
            tx
        });
        // The thread ends only with the shell.
        let _ = tx.send(say);
    }

    /// Start or stop Orca.
    pub fn read_programs(&mut self, on: bool) {
        if let Some(child) = &mut self.reader
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.reader = None;
        }
        match (on, self.reader.is_some()) {
            // One running already (from the session's autostart) is replaced.
            (true, false) => {
                let orca = Command::new("orca")
                    .arg("--replace")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                match orca {
                    Ok(child) => {
                        log::info!("started orca (pid {})", child.id());
                        self.reader = Some(child);
                    }
                    Err(e) => log::warn!("orca: {e}"),
                }
            }
            (false, true) => self.stop_reader(),
            _ => {}
        }
    }

    fn stop_reader(&mut self) {
        let Some(mut child) = self.reader.take() else {
            return;
        };
        if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
            // Asked, not killed: it gives the keyboard back itself.
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        std::thread::spawn(move || child.wait());
        log::info!("orca stopped");
    }
}

impl Drop for Speech {
    fn drop(&mut self) {
        self.stop_reader();
    }
}

/// One line without control characters, not longer than [`LONGEST`].
fn tidy(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    words.join(" ").chars().take(LONGEST).collect()
}

/// What is still worth saying of `list`: every whole text, and only the last of the others.
fn newest(list: Vec<Say>) -> Vec<Say> {
    let last = list.iter().rposition(|s| s.kind == Kind::Now);
    list.into_iter()
        .enumerate()
        .filter(|(i, s)| s.kind == Kind::Whole || Some(*i) == last)
        .map(|(_, s)| s)
        .collect()
}

fn speak(rx: &Receiver<Say>, lang: Lang) {
    let mut link: Option<Link> = None;
    let mut told = false;
    while let Ok(first) = rx.recv() {
        // A held arrow key sends many.
        let mut list = vec![first];
        list.extend(rx.try_iter());
        for say in newest(list) {
            // The daemon ends when nobody used it for a while: then once more.
            for _ in 0..2 {
                if link.is_none() {
                    match Link::open(lang) {
                        Ok(l) => link = Some(l),
                        Err(e) => {
                            if !told {
                                log::warn!("speech: Speech Dispatcher: {e}");
                                told = true;
                            }
                            break;
                        }
                    }
                }
                let Some(l) = &mut link else { break };
                match l.say(&say) {
                    Ok(()) => {
                        told = false;
                        break;
                    }
                    Err(e) => {
                        log::debug!("speech: {e}");
                        link = None;
                    }
                }
            }
        }
    }
}

/// A connection to Speech Dispatcher.
struct Link(BufReader<UnixStream>);

impl Link {
    fn open(lang: Lang) -> io::Result<Self> {
        let path = socket().ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
        let stream = UnixStream::connect(&path).or_else(|_| {
            // Not running: it starts itself in the background and returns once it listens.
            let done = Command::new("speech-dispatcher")
                .arg("--spawn")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            log::debug!("speech: speech-dispatcher --spawn: {done}");
            let mut tries = 0;
            loop {
                match UnixStream::connect(&path) {
                    Err(_) if tries < 20 => {
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    other => return other,
                }
            }
        })?;
        stream.set_read_timeout(Some(ANSWER))?;
        stream.set_write_timeout(Some(ANSWER))?;
        let mut link = Self(BufReader::new(stream));
        link.command("SET SELF CLIENT_NAME user:jantar:shell")?;
        // A voice for the language may be missing: then the default one speaks.
        if let Err(e) = link.command(&format!("SET SELF LANGUAGE {}", code(lang))) {
            log::debug!("speech: {e}");
        }
        Ok(link)
    }

    fn say(&mut self, say: &Say) -> io::Result<()> {
        let priority = match say.kind {
            Kind::Now => "TEXT",
            Kind::Whole => "MESSAGE",
        };
        self.command(&format!("SET SELF PRIORITY {priority}"))?;
        self.command(&format!("SET SELF RATE {}", say.rate))?;
        self.command("SPEAK")?;
        // A line that starts with a dot would end the text: SSIP doubles it.
        let dot = if say.text.starts_with('.') { "." } else { "" };
        self.command(&format!("{dot}{}\r\n.", say.text))
    }

    /// Send a line and read the answer: "NNN-..." lines, then "NNN ..."; 2xx is good.
    fn command(&mut self, line: &str) -> io::Result<()> {
        self.0.get_mut().write_all(format!("{line}\r\n").as_bytes())?;
        loop {
            let mut answer = String::new();
            if self.0.read_line(&mut answer)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if answer.as_bytes().get(3) == Some(&b'-') {
                continue;
            }
            return if answer.starts_with('2') {
                Ok(())
            } else {
                Err(io::Error::other(answer.trim().to_owned()))
            };
        }
    }
}

/// Where Speech Dispatcher listens: `$SPEECHD_ADDRESS` (`unix_socket:PATH`), else its default.
fn socket() -> Option<PathBuf> {
    if let Ok(address) = std::env::var("SPEECHD_ADDRESS")
        && let Some(path) = address.strip_prefix("unix_socket:")
    {
        return Some(PathBuf::from(path));
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(runtime).join("speech-dispatcher/speechd.sock"))
}

fn code(lang: Lang) -> &'static str {
    match lang {
        Lang::Pl => "pl",
        Lang::En => "en",
        Lang::De => "de",
        Lang::Es => "es",
        Lang::Lt => "lt",
        Lang::Lv => "lv",
        Lang::Et => "et",
        Lang::Nb => "nb",
        Lang::Fr => "fr",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(kind: Kind, text: &str) -> Say {
        Say {
            kind,
            text: text.into(),
            rate: 0,
        }
    }

    #[test]
    fn one_line_of_text() {
        assert_eq!(tidy("  a\r\n.\r\nSTOP ALL\u{7} b "), "a . STOP ALL b");
        assert_eq!(tidy("\n\t"), "");
        assert_eq!(tidy(&"ż".repeat(2000)).chars().count(), LONGEST);
    }

    #[test]
    fn only_the_newest_of_what_is_in_use() {
        use Kind::{Now, Whole};
        let list = vec![say(Now, "a"), say(Whole, "note"), say(Now, "b"), say(Now, "c")];
        assert_eq!(newest(list), [say(Whole, "note"), say(Now, "c")]);
    }

    #[test]
    fn talks_to_speech_dispatcher() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let server = std::thread::spawn(move || {
            let mut out = theirs.try_clone().expect("clone");
            let (mut got, mut data) = (Vec::new(), false);
            for line in BufReader::new(theirs).lines().map_while(Result::ok) {
                let answer: &[u8] = match (data, line.as_str()) {
                    (true, ".") => {
                        data = false;
                        b"225-7\r\n225 OK MESSAGE QUEUED\r\n"
                    }
                    (true, _) => b"",
                    (false, "SPEAK") => {
                        data = true;
                        b"230 OK RECEIVING DATA\r\n"
                    }
                    _ => b"208 OK\r\n",
                };
                got.push(line);
                let _ = out.write_all(answer);
            }
            got
        });
        let mut link = Link(BufReader::new(ours));
        link.say(&say(Kind::Now, ".hidden")).expect("say");
        drop(link);
        assert_eq!(
            server.join().expect("server"),
            [
                "SET SELF PRIORITY TEXT",
                "SET SELF RATE 0",
                "SPEAK",
                "..hidden",
                "."
            ]
        );
    }
}
