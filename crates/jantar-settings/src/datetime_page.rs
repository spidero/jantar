//! The system's date, time and time zone on the "Date and time" page, through systemd's
//! timedated (org.freedesktop.timedate1). Changes need the administrator's consent: polkit
//! asks for it (`interactive` set).

use iced::Task;
use zbus::{Connection, Proxy};

const DESTINATION: &str = "org.freedesktop.timedate1";
const PATH: &str = "/org/freedesktop/timedate1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub zone: String,
    /// Time set over the network.
    pub ntp: bool,
    pub can_ntp: bool,
    pub zones: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Result<State, String>),
    Zone(String),
    Ntp(bool),
    TimeText(String),
    SetTime,
}

#[derive(Default)]
pub struct DateTime {
    pub state: Option<Result<State, String>>,
    loading: bool,
    /// The time typed in ("2026-12-13 14:05").
    pub time_text: String,
    /// The last change's error (polkit refused, no timedated).
    pub error: Option<String>,
    pub busy: bool,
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
        }
        Task::none()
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
}
