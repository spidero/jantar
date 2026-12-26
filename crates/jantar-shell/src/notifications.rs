//! The notification daemon: `org.freedesktop.Notifications` on the session bus.
//!
//! zbus serves the interface on its own executor; the shell gets [`Event`]s through the
//! event loop and answers with [`Reply`]s (closed, action invoked), which a thread of this
//! module turns into D-Bus signals. When another daemon owns the name, the shell shows
//! nothing and says so in the log.

use futures_channel::mpsc;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::time::Duration;

use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::object_server::SignalEmitter;
use zbus::{OwnedVariant, interface};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// Tries for the bus name (200 ms apart) before giving up.
const NAME_TRIES: u32 = 10;

/// A notification to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: u32,
    pub app: String,
    pub summary: String,
    /// Plain text (markup removed).
    pub body: String,
    /// An icon name of the theme, or an absolute path.
    pub icon: Option<String>,
    /// A picture sent with it (`image-data`): width, height, RGBA rows.
    pub image: Option<(u32, u32, Vec<u8>)>,
    /// (key, label) pairs; "default" is the click on the notification itself.
    pub actions: Vec<(String, String)>,
    /// None: the shell's default; Some(None): until closed; Some(Some(d)): after d.
    pub timeout: Option<Option<Duration>>,
    pub critical: bool,
    /// Not kept in the history (the `transient` hint).
    pub transient: bool,
    /// A bar under the text, 0–100 (the `value` hint).
    pub progress: Option<u8>,
}

#[derive(Debug)]
pub enum Event {
    Show(Note),
    /// `CloseNotification` from the program.
    Close(u32),
}

/// Why a notification closed (the specification's numbers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

#[derive(Debug)]
pub enum Reply {
    Closed(u32, Reason),
    Action(u32, String),
}

/// The running daemon; dropping it releases the bus name.
pub struct Daemon {
    replies: mpsc::UnboundedSender<Reply>,
}

impl Daemon {
    pub fn reply(&self, reply: Reply) {
        let _ = self.replies.unbounded_send(reply);
    }
}

struct Server {
    tx: Sender<Event>,
    next: u32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<&'static str> {
        // body-markup: programs may send markup, which is removed (not shown as text).
        vec!["body", "body-markup", "actions", "icon-static", "persistence"]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedVariant>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 {
            // An id never given out (or a stale one past the counter) must not be given
            // to another notification later.
            self.next = self.next.max(replaces_id);
            replaces_id
        } else {
            self.next = self.next.checked_add(1).unwrap_or(1);
            self.next
        };
        let hint_str = |key: &str| {
            hints
                .get(key)
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        };
        let urgency = hints
            .get("urgency")
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(1);
        let icon = Some(app_icon)
            .filter(|s| !s.is_empty())
            .or_else(|| hint_str("image-path"))
            .or_else(|| hint_str("image_path"))
            .map(|s| s.strip_prefix("file://").map(str::to_owned).unwrap_or(s));
        let critical = urgency >= 2;
        let image = ["image-data", "image_data", "icon_data"]
            .iter()
            .find_map(|k| hints.get(*k))
            .and_then(|v| image_data(v.try_clone().ok()?));
        let timeout = match expire_timeout {
            // An urgent one stays, unless its program said for how long.
            t if t < 0 => critical.then_some(None),
            0 => Some(None),
            t => Some(Some(Duration::from_millis(t as u64))),
        };
        let note = Note {
            id,
            app: app_name,
            // The summary is plain text by the specification; only the body has markup.
            summary: summary.trim().to_owned(),
            body: plain(&body),
            icon,
            image,
            actions: actions
                .chunks(2)
                .filter_map(|p| Some((p.first()?.clone(), p.get(1)?.clone())))
                .collect(),
            timeout,
            critical,
            transient: hints
                .get("transient")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false),
            progress: hints
                .get("value")
                .and_then(|v| i32::try_from(v).ok())
                .map(|v| v.clamp(0, 100) as u8),
        };
        log::debug!(
            "notification {id} from {:?}: {:?}, {} actions",
            note.app,
            note.summary,
            note.actions.len()
        );
        let _ = self.tx.send(Event::Show(note));
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.tx.send(Event::Close(id));
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "Jantar".into(),
            "Jantar".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }

    #[zbus(signal)]
    async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;
}

/// Take the bus name and serve; None when the thread cannot start. A name owned by
/// another daemon is only logged (the daemon thread ends).
pub fn start(tx: Sender<Event>) -> Option<Daemon> {
    let (replies, rx) = mpsc::unbounded::<Reply>();
    let spawned = std::thread::Builder::new()
        .name("jantar-notifications".into())
        .spawn(move || zbus::block_on(serve(tx, rx)));
    match spawned {
        Ok(_) => Some(Daemon { replies }),
        Err(e) => {
            log::error!("notifications: cannot start a thread: {e}");
            None
        }
    }
}

async fn serve(tx: Sender<Event>, mut rx: mpsc::UnboundedReceiver<Reply>) {
    let server = Server { tx, next: 0 };
    let conn = zbus::connection::Builder::session()
        .serve_at(PATH, server)
        .build()
        .await;
    let conn = match conn {
        Ok(c) => c,
        Err(e) => {
            log::warn!("notifications: no session bus ({e})");
            return;
        }
    };
    // Neither take the name from another daemon nor give it up to one started later. A
    // daemon of this shell turned off a moment ago may still hold it: a few tries.
    let mut tries = 0;
    loop {
        match crate::bus::own_name(&conn, NAME).await {
            Ok(true) => break,
            Ok(false) if tries < NAME_TRIES => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            Ok(false) => {
                log::warn!("notifications: not shown by Jantar ({NAME} belongs to another program)");
                return;
            }
            Err(e) => {
                log::warn!("notifications: not shown by Jantar ({NAME}: {e})");
                return;
            }
        }
    }
    log::info!("notifications: serving {NAME}");
    let emitter = match SignalEmitter::new(&conn, PATH) {
        Ok(e) => e,
        Err(e) => {
            log::error!("notifications: {e}");
            return;
        }
    };
    // This thread drives the connection (calls are served while it waits here) and sends
    // the signals. It ends, and the name is released, when the shell drops the daemon.
    while let Some(reply) = rx.next().await {
        let sent = match reply {
            Reply::Closed(id, reason) => Server::notification_closed(&emitter, id, reason as u32).await,
            Reply::Action(id, key) => Server::action_invoked(&emitter, id, &key).await,
        };
        if let Err(e) = sent {
            log::warn!("notifications: cannot send a signal: {e}");
        }
    }
    // Free the name now, so a daemon started next can take it at once.
    let _ = conn.release_name(NAME).await;
    log::info!("notifications: stopped");
}

/// `image-data` (iiibiiay: width, height, rowstride, alpha, bits, channels, bytes) as
/// RGBA rows; None for what is not 8-bit RGB or RGBA, or does not add up.
fn image_data(v: OwnedVariant) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, stride, alpha, bits, channels, data) =
        <(i32, i32, i32, bool, i32, i32, Vec<u8>)>::try_from(v).ok()?;
    let (w, h, stride, channels) = (
        u32::try_from(w).ok()?,
        u32::try_from(h).ok()?,
        usize::try_from(stride).ok()?,
        usize::try_from(channels).ok()?,
    );
    if bits != 8 || channels != if alpha { 4 } else { 3 } || w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h as usize {
        let row = data.get(y * stride..y * stride + w as usize * channels)?;
        for px in row.chunks_exact(channels) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], if alpha { px[3] } else { 255 }]);
        }
    }
    Some((w, h, rgba))
}

/// Text without markup: tags (`<b>`, `</a>`, `<img src=…/>`) removed, the XML entities
/// decoded; a `<` that starts no tag stays ("a < b").
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let tag = after.find('>').filter(|&end| {
            let inner = &after[..end];
            let name = inner.strip_prefix('/').unwrap_or(inner);
            name.starts_with(|c: char| c.is_ascii_alphabetic()) && !inner.contains('<')
        });
        match tag {
            Some(end) => rest = &after[end + 1..],
            None => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_removed() {
        assert_eq!(plain("<b>Hi</b> &amp; <i>bye</i> &lt;3"), "Hi & bye <3");
        assert_eq!(plain("a < b and c > d"), "a < b and c > d");
        assert_eq!(plain("<a href=\"x\">link</a><br/>end"), "linkend");
        assert_eq!(plain("  plain  "), "plain");
    }
}
