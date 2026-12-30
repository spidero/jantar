//! The clipboard history (wlr-data-control-unstable-v1): the text of every new clipboard
//! selection, newest first, at most `MAX` entries, kept in memory only. Picking an entry
//! makes the shell offer it as the clipboard again.
//!
//! The text is read in a thread (a program may be slow to write it); what a password
//! manager marks as secret (`x-kde-passwordManagerHint`) is never kept. The primary
//! selection (middle click) is not followed.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    reexports::{
        calloop::channel::Sender,
        client::{
            Connection, Proxy, QueueHandle, backend::ObjectData, globals::GlobalList,
            protocol::wl_seat::WlSeat,
        },
        protocols_wlr::data_control::v1::client::{
            zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
            zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
            zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
            zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
        },
    },
};

use crate::shell::Shell;

/// Entries kept.
pub const MAX: usize = 10;
/// Longer texts are not kept (bytes).
const MAX_LEN: usize = 1 << 20;
/// The text types asked for, best first.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];
/// Marks a password (KeePassXC, KDE): never kept.
const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// The text of a new selection, read by a thread.
pub struct Copied(pub String);

pub struct Clipboard {
    manager: Option<ZwlrDataControlManagerV1>,
    device: Option<ZwlrDataControlDeviceV1>,
    /// Where the reading threads send what they read.
    tx: Sender<Copied>,
    /// The selection the shell offers (an entry picked again), until another replaces it.
    source: Option<ZwlrDataControlSourceV1>,
    /// Newest first.
    pub history: Vec<String>,
}

impl Clipboard {
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<Shell>, tx: Sender<Copied>) -> Self {
        let manager = globals
            .bind::<ZwlrDataControlManagerV1, _, _>(qh, 1..=2, ManagerData)
            .map_err(|e| log::info!("no clipboard history: zwlr_data_control_manager_v1 missing ({e})"))
            .ok();
        Self {
            manager,
            device: None,
            tx,
            source: None,
            history: Vec::new(),
        }
    }

    /// Follow the clipboard of `seat` (once: the first seat).
    pub fn attach(&mut self, seat: &WlSeat, qh: &QueueHandle<Shell>) {
        if self.device.is_some() {
            return;
        }
        if let Some(m) = &self.manager {
            self.device = Some(m.get_data_device(seat, qh, DeviceData));
            log::debug!("clipboard: following the selection");
        }
    }

    /// A text read from the clipboard: first in the history (moved there when it was in).
    /// True when the history changed.
    pub fn add(&mut self, text: String) -> bool {
        if text.trim().is_empty() || self.history.first() == Some(&text) {
            return false;
        }
        self.history.retain(|t| t != &text);
        self.history.insert(0, text);
        self.history.truncate(MAX);
        true
    }

    /// Entry `i` out of the history.
    pub fn remove(&mut self, i: usize) {
        if i < self.history.len() {
            self.history.remove(i);
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
    }

    /// Offer entry `i` as the clipboard (it moves to the top when it is read back).
    pub fn use_entry(&mut self, i: usize, qh: &QueueHandle<Shell>) {
        if let Some(text) = self.history.get(i).cloned() {
            self.offer(&text, qh);
            log::debug!("clipboard: entry {i} offered again");
        }
    }

    /// Put `text` on the clipboard.
    pub fn offer(&mut self, text: &str, qh: &QueueHandle<Shell>) {
        let (Some(m), Some(d)) = (&self.manager, &self.device) else {
            return;
        };
        let source = m.create_data_source(qh, SourceData(Arc::from(text)));
        for t in TEXT_TYPES {
            source.offer(t.to_string());
        }
        d.set_selection(Some(&source));
        if let Some(old) = self.source.replace(source) {
            old.destroy();
        }
    }

    /// The selection changed to `offer` (None: cleared).
    fn selection(&mut self, offer: Option<ZwlrDataControlOfferV1>, conn: &Connection) {
        let Some(offer) = offer else { return };
        let types = offer
            .data::<OfferData>()
            .and_then(|d| d.0.lock().ok().map(|t| t.clone()))
            .unwrap_or_default();
        let Some(kind) = text_type(&types) else {
            offer.destroy();
            return;
        };
        if types.iter().any(|t| t == SECRET_HINT) {
            log::debug!("clipboard: a password, not kept");
            offer.destroy();
            return;
        }
        let (mut reader, writer) = match std::io::pipe() {
            Ok(p) => p,
            Err(e) => {
                log::warn!("clipboard: no pipe to read the selection: {e}");
                offer.destroy();
                return;
            }
        };
        {
            use std::os::fd::AsFd;
            offer.receive(kind.to_string(), writer.as_fd());
        }
        // The request has to leave with the pipe before our end is closed.
        if let Err(e) = conn.flush() {
            log::debug!("clipboard: flush: {e}");
        }
        drop(writer);
        offer.destroy();
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                match (&mut reader).take(MAX_LEN as u64 + 1).read_to_end(&mut bytes) {
                    Ok(_) if bytes.len() > MAX_LEN => log::debug!("clipboard: text too long to keep"),
                    Ok(_) => match String::from_utf8(bytes) {
                        Ok(text) => {
                            let _ = tx.send(Copied(text));
                        }
                        Err(_) => log::debug!("clipboard: not UTF-8, not kept"),
                    },
                    Err(e) => log::debug!("clipboard: reading the selection: {e}"),
                }
            });
        if let Err(e) = spawned {
            log::warn!("clipboard: cannot start a thread: {e}");
        }
    }

    fn cancelled(&mut self, source: &ZwlrDataControlSourceV1) {
        if self.source.as_ref() == Some(source) {
            self.source = None;
        }
        source.destroy();
    }

    /// The device is gone (the seat went away): a new seat attaches again.
    fn finished(&mut self) {
        if let Some(d) = self.device.take() {
            d.destroy();
        }
    }
}

/// The best text type among `types`.
fn text_type(types: &[String]) -> Option<&'static str> {
    TEXT_TYPES.into_iter().find(|t| types.iter().any(|x| x == t))
}

/// The first line of `text` for a list, cut to `max` characters, and how many more
/// lines there are.
pub fn preview(text: &str, max: usize) -> (String, usize) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or_default();
    let more = lines.count();
    let mut line: String = first
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    if first.chars().count() > max {
        line.push('…');
    }
    (line, more)
}

pub struct ManagerData;

impl Dispatch2<ZwlrDataControlManagerV1, Shell> for ManagerData {
    fn event(
        &self,
        _: &mut Shell,
        _: &ZwlrDataControlManagerV1,
        _: <ZwlrDataControlManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

pub struct DeviceData;

impl Dispatch2<ZwlrDataControlDeviceV1, Shell> for DeviceData {
    fn event(
        &self,
        shell: &mut Shell,
        _: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        conn: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::Selection { id } => shell.clipboard_mut().selection(id, conn),
            zwlr_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            zwlr_data_control_device_v1::Event::Finished => shell.clipboard_mut().finished(),
            _ => {}
        }
    }

    fn event_created_child(opcode: u16, qh: &QueueHandle<Shell>) -> Arc<dyn ObjectData> {
        if opcode != zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE {
            log::warn!("clipboard: unexpected object from event {opcode}");
        }
        qh.make_data::<ZwlrDataControlOfferV1, _>(OfferData::default())
    }
}

/// The types an offer has, as it lists them.
#[derive(Default)]
pub struct OfferData(Mutex<Vec<String>>);

impl Dispatch2<ZwlrDataControlOfferV1, Shell> for OfferData {
    fn event(
        &self,
        _: &mut Shell,
        _: &ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event
            && let Ok(mut types) = self.0.lock()
        {
            types.push(mime_type);
        }
    }
}

/// The text a source offers.
pub struct SourceData(Arc<str>);

impl Dispatch2<ZwlrDataControlSourceV1, Shell> for SourceData {
    fn event(
        &self,
        shell: &mut Shell,
        source: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        match event {
            zwlr_data_control_source_v1::Event::Send { fd, .. } => {
                let text = self.0.clone();
                // In a thread: the program reading may take its time.
                let spawned = std::thread::Builder::new()
                    .name("clipboard-send".into())
                    .spawn(move || {
                        let mut file = std::fs::File::from(fd);
                        if let Err(e) = file.write_all(text.as_bytes()) {
                            log::debug!("clipboard: giving the text: {e}");
                        }
                    });
                if let Err(e) = spawned {
                    log::warn!("clipboard: cannot start a thread: {e}");
                }
            }
            zwlr_data_control_source_v1::Event::Cancelled => shell.clipboard_mut().cancelled(source),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay_client_toolkit::reexports::calloop::channel::channel;

    fn board() -> Clipboard {
        let (tx, _rx) = channel();
        Clipboard {
            manager: None,
            device: None,
            tx,
            source: None,
            history: Vec::new(),
        }
    }

    #[test]
    fn history() {
        let mut c = board();
        assert!(!c.add("  \n".into()));
        for i in 0..12 {
            assert!(c.add(format!("t{i}")));
        }
        assert_eq!(c.history.len(), MAX);
        assert_eq!(c.history[0], "t11");
        assert_eq!(c.history[MAX - 1], "t2");
        // The same again: no change; an older one moves to the top.
        assert!(!c.add("t11".into()));
        assert!(c.add("t5".into()));
        assert_eq!(c.history[..3], ["t5", "t11", "t10"]);
        assert_eq!(c.history.len(), MAX);
        c.remove(1);
        assert_eq!(c.history[..2], ["t5", "t10"]);
        c.remove(99);
        c.clear();
        assert!(c.history.is_empty());
    }

    #[test]
    fn types() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(text_type(&t(&["image/png"])), None);
        assert_eq!(text_type(&t(&["STRING", "text/plain"])), Some("text/plain"));
        assert_eq!(
            text_type(&t(&["UTF8_STRING", "text/plain;charset=utf-8"])),
            Some("text/plain;charset=utf-8")
        );
    }

    #[test]
    fn previews() {
        assert_eq!(
            preview("  \n  hello\tworld \nsecond\n\nthird", 40),
            ("hello world".into(), 2)
        );
        assert_eq!(preview("abcdef", 3), ("abc…".into(), 0));
        assert_eq!(preview("", 3), (String::new(), 0));
    }
}
