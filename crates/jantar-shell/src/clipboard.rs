//! The clipboard history (wlr-data-control-unstable-v1): the text or picture of every new
//! clipboard selection, newest first, at most `MAX` entries, kept in memory only. Picking
//! an entry makes the shell offer it as the clipboard again.
//!
//! Pictures are kept as the program gave them (PNG, JPEG or WebP, not decoded) with a
//! small preview, as many and as large as `[panel.widget.clipboard]` allows; when a
//! program offers a text too, the text is kept.
//!
//! The selection is read in a thread (a program may be slow to write it); what a password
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

use jantar_config::ClipboardSettings;
use tiny_skia::Pixmap;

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

/// The picture types kept, best first.
const IMAGE_TYPES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];
/// On the shell's own offers of a picture: it is in the history already, not read back.
const OWN: &str = "application/x-jantar-clipboard";
/// The preview's size at most: the popup's row at twice the scale.
const PREVIEW: (u32, u32) = (128, 60);
/// A picture that takes more memory than this to decode is not kept.
const MAX_DECODED: u64 = 256 << 20;

/// What the selection held, read by a thread.
pub struct Copied(pub Entry);

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Text(String),
    Image(Arc<Image>),
}

/// A copied picture.
pub struct Image {
    /// The file as the program gave it.
    pub bytes: Arc<[u8]>,
    kind: &'static str,
    pub width: u32,
    pub height: u32,
    /// At most [`PREVIEW`], premultiplied.
    pub preview: Pixmap,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {}×{}, {} B",
            self.kind,
            self.width,
            self.height,
            self.bytes.len()
        )
    }
}

impl Image {
    fn read(bytes: Vec<u8>, kind: &'static str) -> Result<Self, String> {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(MAX_DECODED);
        reader.limits(limits);
        let full = reader.decode().map_err(|e| e.to_string())?;
        let (width, height) = (full.width(), full.height());
        // Only made smaller.
        let small = if width > PREVIEW.0 || height > PREVIEW.1 {
            full.thumbnail(PREVIEW.0, PREVIEW.1)
        } else {
            full
        };
        let small = small.into_rgba8();
        let preview = crate::render::rgba_pixmap(small.width(), small.height(), small.as_raw())
            .ok_or("an empty picture")?;
        Ok(Self {
            bytes: bytes.into(),
            kind,
            width,
            height,
            preview,
        })
    }
}

pub struct Clipboard {
    manager: Option<ZwlrDataControlManagerV1>,
    device: Option<ZwlrDataControlDeviceV1>,
    /// Where the reading threads send what they read.
    tx: Sender<Copied>,
    /// The selection the shell offers (an entry picked again), until another replaces it.
    source: Option<ZwlrDataControlSourceV1>,
    /// Newest first.
    pub history: Vec<Entry>,
    /// What of pictures is kept.
    pub images: ClipboardSettings,
}

impl Clipboard {
    pub fn bind(
        globals: &GlobalList,
        qh: &QueueHandle<Shell>,
        tx: Sender<Copied>,
        images: ClipboardSettings,
    ) -> Self {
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
            images,
        }
    }

    /// The settings changed: what is over the limits now goes. True when anything did.
    pub fn set_images(&mut self, images: ClipboardSettings) -> bool {
        self.images = images;
        let before = self.history.len();
        self.trim();
        self.history.len() != before
    }

    /// Pictures over the limits go, the oldest first; then what is over [`MAX`].
    fn trim(&mut self) {
        let (mut count, mut bytes) = (0, 0);
        let (max, most) = (self.images.max_images.get() as usize, self.images.max_bytes());
        let on = self.images.images;
        self.history.retain(|e| match e {
            Entry::Text(_) => true,
            Entry::Image(i) => {
                count += 1;
                bytes += i.bytes.len();
                on && count <= max && bytes <= most
            }
        });
        self.history.truncate(MAX);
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

    /// A text or picture read from the clipboard: first in the history (moved there when
    /// it was in). True when the history changed.
    pub fn add(&mut self, entry: Entry) -> bool {
        let blank = matches!(&entry, Entry::Text(t) if t.trim().is_empty());
        if blank || self.history.first() == Some(&entry) {
            return false;
        }
        self.history.retain(|e| e != &entry);
        self.history.insert(0, entry);
        self.trim();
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
        match self.history.get(i).cloned() {
            Some(Entry::Text(text)) => self.offer(&text, qh),
            Some(Entry::Image(image)) => {
                // Not read back, so it moves up here.
                let entry = self.history.remove(i);
                self.history.insert(0, entry);
                self.put(image.bytes.clone(), &[image.kind, OWN], qh);
            }
            None => return,
        }
        log::debug!("clipboard: entry {i} offered again");
    }

    /// Put `text` on the clipboard.
    pub fn offer(&mut self, text: &str, qh: &QueueHandle<Shell>) {
        self.put(Arc::from(text.as_bytes()), &TEXT_TYPES, qh);
    }

    fn put(&mut self, bytes: Arc<[u8]>, types: &[&str], qh: &QueueHandle<Shell>) {
        let (Some(m), Some(d)) = (&self.manager, &self.device) else {
            return;
        };
        let source = m.create_data_source(qh, SourceData(bytes));
        for t in types {
            source.offer((*t).to_string());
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
        let text = text_type(&types);
        let image = first_of(&IMAGE_TYPES, &types).filter(|_| self.images.images);
        let Some(kind) = text.or(image).filter(|_| !types.iter().any(|t| t == OWN)) else {
            offer.destroy();
            return;
        };
        let most = if text.is_some() {
            MAX_LEN
        } else {
            self.images.max_bytes()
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
                match (&mut reader).take(most as u64 + 1).read_to_end(&mut bytes) {
                    Ok(_) if bytes.len() > most => log::debug!("clipboard: {kind} too long to keep"),
                    Ok(_) if text.is_none() => match Image::read(bytes, kind) {
                        Ok(image) => {
                            let _ = tx.send(Copied(Entry::Image(Arc::new(image))));
                        }
                        Err(e) => log::debug!("clipboard: a picture not kept: {e}"),
                    },
                    Ok(_) => match String::from_utf8(bytes) {
                        Ok(text) => {
                            let _ = tx.send(Copied(Entry::Text(text)));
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
    first_of(&TEXT_TYPES, types)
}

/// The first of `wanted` that is among `types`.
fn first_of(wanted: &[&'static str], types: &[String]) -> Option<&'static str> {
    wanted.iter().copied().find(|t| types.iter().any(|x| x == t))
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

/// The text or picture a source offers.
pub struct SourceData(Arc<[u8]>);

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
                let bytes = self.0.clone();
                // In a thread: the program reading may take its time.
                let spawned = std::thread::Builder::new()
                    .name("clipboard-send".into())
                    .spawn(move || {
                        let mut file = std::fs::File::from(fd);
                        if let Err(e) = file.write_all(&bytes) {
                            log::debug!("clipboard: giving it: {e}");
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
            images: ClipboardSettings::default(),
        }
    }

    /// A picture `w` pixels wide, 100 high.
    fn picture(w: u32) -> Entry {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, 100, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("png");
        Entry::Image(Arc::new(
            Image::read(png.into_inner(), "image/png").expect("picture"),
        ))
    }

    #[test]
    fn pictures_within_their_limits() {
        let mut c = board();
        let Entry::Image(i) = picture(400) else { panic!() };
        assert_eq!((i.width, i.height), (400, 100));
        assert_eq!((i.preview.width(), i.preview.height()), (128, 32));
        assert!(Image::read(b"not a picture".to_vec(), "image/png").is_err());

        c.add(Entry::Text("text".into()));
        for w in 10..18 {
            assert!(c.add(picture(w)));
        }
        // Five of them, the newest; the text stays.
        let widths = |c: &Clipboard| -> Vec<u32> {
            c.history
                .iter()
                .filter_map(|e| match e {
                    Entry::Image(i) => Some(i.width),
                    Entry::Text(_) => None,
                })
                .collect()
        };
        assert_eq!(widths(&c), [17, 16, 15, 14, 13]);
        assert_eq!(c.history.last(), Some(&Entry::Text("text".into())));
        // The same again: only moved up.
        assert!(c.add(picture(15)));
        assert_eq!(widths(&c), [15, 17, 16, 14, 13]);
        // Turned off: none is left.
        let off = ClipboardSettings {
            images: false,
            ..ClipboardSettings::default()
        };
        assert!(c.set_images(off));
        assert_eq!(c.history, [Entry::Text("text".into())]);
    }

    #[test]
    fn pictures_within_their_memory() {
        let mut c = board();
        let big = |n: u8| {
            let Entry::Image(i) = picture(10) else { panic!() };
            let i = Image {
                bytes: vec![n; 9 << 20].into(),
                kind: i.kind,
                width: 1,
                height: 1,
                preview: i.preview.clone(),
            };
            Entry::Image(Arc::new(i))
        };
        for n in 0..3 {
            c.add(big(n));
        }
        // Two of 9 MiB fit in the 20 MB, three do not.
        assert_eq!(c.history, [big(2), big(1)]);
    }

    #[test]
    fn history() {
        let mut c = board();
        let text = |t: &str| Entry::Text(t.into());
        assert!(!c.add(text("  \n")));
        for i in 0..12 {
            assert!(c.add(text(&format!("t{i}"))));
        }
        assert_eq!(c.history.len(), MAX);
        assert_eq!(c.history[0], text("t11"));
        assert_eq!(c.history[MAX - 1], text("t2"));
        // The same again: no change; an older one moves to the top.
        assert!(!c.add(text("t11")));
        assert!(c.add(text("t5")));
        assert_eq!(c.history[..3], ["t5", "t11", "t10"].map(text));
        assert_eq!(c.history.len(), MAX);
        c.remove(1);
        assert_eq!(c.history[..2], ["t5", "t10"].map(text));
        c.remove(99);
        c.clear();
        assert!(c.history.is_empty());
    }

    #[test]
    fn types() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(text_type(&t(&["image/png"])), None);
        assert_eq!(
            first_of(&IMAGE_TYPES, &t(&["image/bmp", "image/jpeg"])),
            Some("image/jpeg")
        );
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
