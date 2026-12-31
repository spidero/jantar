//! greetd's side of the login screen (greetd-ipc(7)): a JSON message behind its length, over
//! the socket in GREETD_SOCK. greetd asks PAM and starts the session once the greeter ends.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use jantar_xdg::json::{self, Json};

use crate::auth::wipe;

/// Longest answer taken from greetd, in bytes.
const MAX_ANSWER: usize = 64 * 1024;

/// Where a login stands after a step.
pub enum Step {
    /// PAM let the user in: the session may be started.
    In(Login),
    /// PAM asks for something more (a code, a new password).
    Ask {
        login: Login,
        text: String,
        secret: bool,
    },
    /// Refused: a wrong password, a locked account.
    No,
    /// greetd did not do its part.
    Broken(String),
}

enum Answer {
    Success,
    Ask {
        text: String,
        secret: bool,
    },
    /// Something to read, not to answer.
    Tell(String),
    Refused,
    Error(String),
}

/// A login under way; greetd holds one at a time.
pub struct Login {
    stream: UnixStream,
}

impl Login {
    /// Log `user` in; `password` answers PAM's first hidden question.
    pub fn begin(user: &str, password: Option<String>) -> Step {
        let Some(path) = std::env::var_os("GREETD_SOCK") else {
            return Step::Broken("GREETD_SOCK is not set: not started by greetd".into());
        };
        match UnixStream::connect(&path) {
            Ok(stream) => Self::over(stream, user, password),
            Err(e) => Step::Broken(format!("{}: {e}", path.to_string_lossy())),
        }
    }

    fn over(stream: UnixStream, user: &str, password: Option<String>) -> Step {
        let mut login = Login { stream };
        let answer = login.ask(object([
            ("type", quoted("create_session")),
            ("username", quoted(user)),
        ]));
        login.follow(answer, password)
    }

    /// Answer the question of the last [`Step::Ask`].
    pub fn answer(mut self, mut text: String) -> Step {
        let answer = self.respond(Some(&text));
        wipe(&mut text);
        self.follow(answer, None)
    }

    /// Go on until PAM is done or asks what only the user knows.
    fn follow(mut self, mut answer: std::io::Result<Answer>, mut password: Option<String>) -> Step {
        let step = loop {
            match answer {
                Ok(Answer::Success) => break Step::In(self),
                Ok(Answer::Ask { text, secret }) => {
                    if secret && let Some(mut p) = password.take() {
                        answer = self.respond(Some(&p));
                        wipe(&mut p);
                        continue;
                    }
                    break Step::Ask {
                        login: self,
                        text,
                        secret,
                    };
                }
                Ok(Answer::Tell(text)) => {
                    log::info!("PAM: {text}");
                    answer = self.respond(None);
                }
                Ok(Answer::Refused) => {
                    self.cancel();
                    break Step::No;
                }
                Ok(Answer::Error(e)) => {
                    self.cancel();
                    break Step::Broken(e);
                }
                Err(e) => break Step::Broken(format!("greetd: {e}")),
            }
        };
        if let Some(p) = &mut password {
            wipe(p);
        }
        step
    }

    /// Have greetd start `command` when this program (and the compositor it runs in) ends.
    pub fn start(mut self, command: &[String], env: &[String]) -> Result<(), String> {
        let list = |l: &[String]| format!("[{}]", l.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(","));
        match self.ask(object([
            ("type", quoted("start_session")),
            ("cmd", list(command)),
            ("env", list(env)),
        ])) {
            Ok(Answer::Success) => Ok(()),
            Ok(Answer::Error(e)) => Err(e),
            Ok(_) => Err("an unexpected answer from greetd".into()),
            Err(e) => Err(format!("greetd: {e}")),
        }
    }

    /// Give this login up, so that the next one can begin.
    pub fn cancel(&mut self) {
        if let Err(e) = self.ask(object([("type", quoted("cancel_session"))])) {
            log::warn!("greetd: {e}");
        }
    }

    fn respond(&mut self, text: Option<&str>) -> std::io::Result<Answer> {
        let kind = ("type", quoted("post_auth_message_response"));
        self.ask(match text {
            Some(t) => object([kind, ("response", quoted(t))]),
            None => object([kind]),
        })
    }

    /// Send a message (it may hold a password: wiped afterwards) and read the answer.
    fn ask(&mut self, mut message: String) -> std::io::Result<Answer> {
        let length = (message.len() as u32).to_ne_bytes();
        let sent = self
            .stream
            .write_all(&length)
            .and_then(|()| self.stream.write_all(message.as_bytes()));
        wipe(&mut message);
        sent?;
        let mut length = [0; 4];
        self.stream.read_exact(&mut length)?;
        let length = u32::from_ne_bytes(length) as usize;
        if length > MAX_ANSWER {
            return Err(std::io::Error::other("an answer too long"));
        }
        let mut data = vec![0; length];
        self.stream.read_exact(&mut data)?;
        let text = String::from_utf8(data).map_err(std::io::Error::other)?;
        read(&json::parse(&text).map_err(std::io::Error::other)?)
            .ok_or_else(|| std::io::Error::other("an answer not understood"))
    }
}

fn read(j: &Json) -> Option<Answer> {
    let s = |key: &str| j.get(key).and_then(Json::as_str);
    Some(match s("type")? {
        "success" => Answer::Success,
        "auth_message" => {
            let text = s("auth_message").unwrap_or_default().trim().to_owned();
            match s("auth_message_type")? {
                "secret" => Answer::Ask { text, secret: true },
                "visible" => Answer::Ask { text, secret: false },
                _ => Answer::Tell(text),
            }
        }
        "error" if s("error_type") == Some("auth_error") => Answer::Refused,
        "error" => Answer::Error(
            s("description")
                .unwrap_or("an error without a description")
                .to_owned(),
        ),
        _ => return None,
    })
}

/// A JSON object of values already written as JSON; those are wiped (one may be a password).
fn object<const N: usize>(mut fields: [(&str, String); N]) -> String {
    // Room for the whole at once: growing would leave copies of a password in freed memory.
    let mut out = String::with_capacity(fields.iter().map(|(k, v)| k.len() + v.len() + 4).sum::<usize>() + 2);
    out.push('{');
    for (i, (key, value)) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(key);
        out.push_str("\":");
        out.push_str(value);
    }
    out.push('}');
    fields.iter_mut().for_each(|(_, v)| wipe(v));
    out
}

fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 6 + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A greetd that gives `answers` in turn; returns what it was sent.
    fn fake(mut stream: UnixStream, answers: Vec<&'static str>) -> std::thread::JoinHandle<Vec<String>> {
        std::thread::spawn(move || {
            let mut got = Vec::new();
            for answer in answers {
                let mut length = [0; 4];
                if stream.read_exact(&mut length).is_err() {
                    break;
                }
                let mut data = vec![0; u32::from_ne_bytes(length) as usize];
                stream.read_exact(&mut data).expect("message");
                got.push(String::from_utf8(data).expect("utf-8"));
                stream
                    .write_all(&(answer.len() as u32).to_ne_bytes())
                    .expect("length");
                stream.write_all(answer.as_bytes()).expect("answer");
            }
            got
        })
    }

    const SUCCESS: &str = r#"{"type":"success"}"#;
    const SECRET: &str =
        r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#;
    const CODE: &str = r#"{"type":"auth_message","auth_message_type":"visible","auth_message":"Code:"}"#;
    const INFO: &str = r#"{"type":"auth_message","auth_message_type":"info","auth_message":"Welcome"}"#;
    const WRONG: &str = r#"{"type":"error","error_type":"auth_error","description":"no"}"#;

    #[test]
    fn a_password_then_a_code_then_the_session() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let greetd = fake(theirs, vec![SECRET, INFO, CODE, SUCCESS, SUCCESS]);
        let step = Login::over(ours, "ala", Some("a\"b\\ż".into()));
        let Step::Ask { login, text, secret } = step else {
            panic!("no question");
        };
        assert_eq!((text.as_str(), secret), ("Code:", false));
        let Step::In(login) = login.answer("123".into()) else {
            panic!("not in");
        };
        assert_eq!(login.start(&["jantar-session".into()], &["A=b".into()]), Ok(()));
        let got = greetd.join().expect("greetd");
        assert_eq!(got[0], r#"{"type":"create_session","username":"ala"}"#);
        assert_eq!(
            got[1],
            r#"{"type":"post_auth_message_response","response":"a\"b\\ż"}"#
        );
        assert_eq!(got[2], r#"{"type":"post_auth_message_response"}"#);
        assert_eq!(
            got[3],
            r#"{"type":"post_auth_message_response","response":"123"}"#
        );
        assert_eq!(
            got[4],
            r#"{"type":"start_session","cmd":["jantar-session"],"env":["A=b"]}"#
        );
    }

    #[test]
    fn a_wrong_password_gives_the_login_up() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let greetd = fake(theirs, vec![SECRET, WRONG, SUCCESS]);
        assert!(matches!(Login::over(ours, "ala", Some("x".into())), Step::No));
        assert_eq!(greetd.join().expect("greetd")[2], r#"{"type":"cancel_session"}"#);
    }

    #[test]
    fn without_a_password_the_question_goes_to_the_user() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let greetd = fake(theirs, vec![SECRET]);
        assert!(matches!(
            Login::over(ours, "ala", None),
            Step::Ask { secret: true, .. }
        ));
        assert_eq!(greetd.join().expect("greetd").len(), 1);
    }

    #[test]
    fn greetd_going_away_is_not_a_wrong_password() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        drop(theirs);
        assert!(matches!(Login::over(ours, "ala", None), Step::Broken(_)));
    }
}
