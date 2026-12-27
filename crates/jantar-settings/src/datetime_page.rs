//! The system's date, time and time zone on the "Date and time" page, through systemd's
//! timedated (org.freedesktop.timedate1). Changes need the administrator's consent: polkit
//! asks for it (`interactive` set).

use iced::Task;
use zbus::{Connection, Proxy};

use crate::time_server::{self, Failure, Server};

const DESTINATION: &str = "org.freedesktop.timedate1";
const PATH: &str = "/org/freedesktop/timedate1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub zone: String,
    /// Time set over the network.
    pub ntp: bool,
    pub can_ntp: bool,
    pub zones: Vec<String>,
    /// None: not to be set here (an unknown time service).
    pub server: Option<Server>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Result<State, String>),
    Zone(String),
    Ntp(bool),
    TimeText(String),
    SetTime,
    ServerText(String),
    /// Use the server typed in.
    SetServer,
    /// Only the system's again.
    ResetServer,
    ServerSet(Result<Option<Server>, Failure>),
    ServerRead(Option<Server>),
}

#[derive(Default)]
pub struct DateTime {
    pub state: Option<Result<State, String>>,
    loading: bool,
    /// The time typed in ("2026-12-13 14:05").
    pub time_text: String,
    /// The last change's error (polkit refused, no timedated).
    pub error: Option<String>,
    /// The time server typed in.
    pub server_text: String,
    pub server_error: Option<ServerError>,
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerError {
    BadName,
    NoPkexec,
    Other(String),
}

async fn proxy(conn: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(conn, DESTINATION, PATH, "org.freedesktop.timedate1").await
}

async fn load() -> Result<State, String> {
    let err = |e: zbus::Error| format!("timedated: {e}");
    let conn = Connection::system().await.map_err(err)?;
    let p = proxy(&conn).await.map_err(err)?;
    let zone: String = p.get_property("Timezone").await.map_err(err)?;
    let ntp: bool = p.get_property("NTP").await.unwrap_or(false);
    let can_ntp: bool = p.get_property("CanNTP").await.unwrap_or(false);
    let zones = match p.call::<_, _, Vec<String>>("ListTimezones", &()).await {
        Ok(z) if !z.is_empty() => z,
        _ => zones_from_tzdata(),
    };
    Ok(State {
        zone,
        ntp,
        can_ntp,
        zones,
        server: time_server::read(),
    })
}

/// Zone names from tzdata when timedated cannot list them.
fn zones_from_tzdata() -> Vec<String> {
    let text = std::fs::read_to_string("/usr/share/zoneinfo/tzdata.zi").unwrap_or_default();
    let mut zones: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            match w.next()? {
                "Z" => w.next(),
                "L" => w.nth(1),
                _ => None,
            }
        })
        .filter(|z| z.contains('/') || *z == "UTC")
        .map(str::to_string)
        .collect();
    zones.sort();
    zones.dedup();
    zones
}

/// A change, then the new state.
async fn change(what: Change) -> Result<State, String> {
    let err = |e: zbus::Error| match e {
        zbus::Error::MethodError(name, text, _) => text.unwrap_or_else(|| name.to_string()),
        e => e.to_string(),
    };
    let conn = Connection::system().await.map_err(err)?;
    let p = proxy(&conn).await.map_err(err)?;
    match what {
        Change::Zone(z) => p.call::<_, _, ()>("SetTimezone", &(z.as_str(), true)).await,
        Change::Ntp(on) => p.call::<_, _, ()>("SetNTP", &(on, true)).await,
        Change::Time(usec) => p.call::<_, _, ()>("SetTime", &(usec, false, true)).await,
    }
    .map_err(err)?;
    load().await
}

enum Change {
    Zone(String),
    Ntp(bool),
    /// Microseconds since the epoch, UTC.
    Time(i64),
}

/// "2026-12-13 14:05" (or with seconds) in the local zone: microseconds since the epoch.
pub fn parse_time(text: &str) -> Option<i64> {
    use jiff::civil::DateTime;
    let text = text.trim();
    let civil = DateTime::strptime("%Y-%m-%d %H:%M:%S", text)
        .or_else(|_| DateTime::strptime("%Y-%m-%d %H:%M", text))
        .ok()?;
    // The earlier of two times when the clock goes back (a fold).
    let local = jiff::tz::TimeZone::system()
        .to_ambiguous_timestamp(civil)
        .earlier()
        .ok()?;
    Some(local.as_microsecond())
}

impl DateTime {
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        if self.loading {
            return Task::none();
        }
        self.loading = true;
        if self.time_text.is_empty() {
            self.time_text = jantar_config::time::now().strftime("%Y-%m-%d %H:%M").to_string();
        }
        Task::perform(load(), Message::Loaded)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let run = |this: &mut Self, what: Change| {
            this.busy = true;
            Task::perform(change(what), Message::Loaded)
        };
        match message {
            Message::Loaded(Ok(state)) => {
                self.loading = false;
                self.busy = false;
                self.error = None;
                // What is being typed stays.
                let before = self.server().map_or("", |s| s.own.as_str());
                if self.server_text == before {
                    self.server_text = state.server.as_ref().map_or(String::new(), |s| s.own.clone());
                }
                self.state = Some(Ok(state));
            }
            Message::Loaded(Err(e)) => {
                self.loading = false;
                self.busy = false;
                // A refused change keeps what was shown; a failed load says why.
                if matches!(self.state, Some(Ok(_))) {
                    self.error = Some(e);
                } else {
                    self.state = Some(Err(e));
                }
            }
            Message::Zone(z) => return run(self, Change::Zone(z)),
            Message::Ntp(on) => return run(self, Change::Ntp(on)),
            Message::TimeText(t) => self.time_text = t,
            Message::SetTime => match parse_time(&self.time_text) {
                Some(usec) => return run(self, Change::Time(usec)),
                None => self.error = Some(String::new()),
            },
            Message::ServerText(t) => {
                self.server_text = t;
                self.server_error = None;
            }
            Message::SetServer => return self.set_server(),
            Message::ResetServer => {
                self.server_text.clear();
                return self.set_server();
            }
            Message::ServerSet(result) => {
                self.busy = false;
                match result {
                    Ok(server) => {
                        self.server_text = server.as_ref().map_or(String::new(), |s| s.own.clone());
                        self.show_server(server);
                        // Whether it answers shows a little later.
                        return Task::perform(async { time_server::read_later() }, Message::ServerRead);
                    }
                    // Nothing happened: what was typed can be tried again.
                    Err(Failure::Dismissed) => {}
                    Err(Failure::NoPkexec) => self.server_error = Some(ServerError::NoPkexec),
                    Err(Failure::Other(e)) => self.server_error = Some(ServerError::Other(e)),
                }
            }
            Message::ServerRead(server) => self.show_server(server),
        }
        Task::none()
    }

    pub fn server(&self) -> Option<&Server> {
        match &self.state {
            Some(Ok(s)) => s.server.as_ref(),
            _ => None,
        }
    }

    fn show_server(&mut self, server: Option<Server>) {
        if let Some(Ok(state)) = &mut self.state {
            state.server = server;
        }
    }

    fn set_server(&mut self) -> Task<Message> {
        let name = self.server_text.trim().to_owned();
        if !name.is_empty() && !time_server::valid(&name) {
            self.server_error = Some(ServerError::BadName);
            return Task::none();
        }
        self.server_error = None;
        // Nothing to change: no password asked for.
        if self.server().is_none_or(|s| s.own == name) {
            return Task::none();
        }
        self.busy = true;
        let change = async move { time_server::write(&name).map(|()| time_server::read()) };
        Task::perform(change, Message::ServerSet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_times() {
        assert!(parse_time("2026-12-13 14:05").is_some());
        assert_eq!(
            parse_time(" 2026-12-13 14:05:30 ")
                .zip(parse_time("2026-12-13 14:05"))
                .map(|(a, b)| a - b),
            Some(30_000_000)
        );
        assert_eq!(parse_time("13.12.2026 14:05"), None);
        assert_eq!(parse_time("2026-12-13"), None);
    }

    #[test]
    fn a_typed_server() {
        let server = |own: &str| Server {
            own: own.into(),
            ..Server::default()
        };
        let state = |own: &str| State {
            zone: "UTC".into(),
            ntp: true,
            can_ntp: true,
            zones: Vec::new(),
            server: Some(server(own)),
        };
        let mut page = DateTime::default();
        let _ = page.update(Message::Loaded(Ok(state("a.org"))));
        assert_eq!(page.server_text, "a.org");
        // The same one: no password asked for.
        let _ = page.update(Message::SetServer);
        assert!(!page.busy && page.server_error.is_none());
        let _ = page.update(Message::ServerText("b org".into()));
        let _ = page.update(Message::SetServer);
        assert_eq!(page.server_error, Some(ServerError::BadName));
        assert!(!page.busy);
        // The zone changed meanwhile: the text being typed stays.
        let _ = page.update(Message::ServerText("b.org".into()));
        let _ = page.update(Message::Loaded(Ok(state("a.org"))));
        assert_eq!(page.server_text, "b.org");
        let _ = page.update(Message::SetServer);
        assert!(page.busy);
        let _ = page.update(Message::ServerSet(Err(Failure::Dismissed)));
        assert!(!page.busy && page.server_error.is_none());
        assert_eq!(page.server_text, "b.org");
        let _ = page.update(Message::ServerSet(Ok(Some(server("b.org")))));
        assert_eq!(page.server().map(|s| s.own.as_str()), Some("b.org"));
    }
}
