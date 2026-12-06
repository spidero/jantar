//! Clipboard (Ctrl+Shift+C/V) and primary selection (select to copy, middle click to
//! paste), through wl_data_device and zwp_primary_selection.
//!
//! Everything runs in the event loop: what we offer is written to the receiving
//! program's pipe as it accepts it, a paste is read from the pipe as it arrives, so a
//! slow or stuck program never blocks the terminal.

use std::io::Write;

use smithay_client_toolkit::{
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler},
    },
    primary_selection::{
        PrimarySelectionManagerState,
        device::{PrimarySelectionDevice, PrimarySelectionDeviceHandler},
        selection::{PrimarySelectionSource, PrimarySelectionSourceHandler},
    },
    reexports::{
        calloop::PostAction,
        client::{
            Connection, QueueHandle,
            globals::GlobalList,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_seat::WlSeat, wl_surface::WlSurface,
            },
        },
        protocols::wp::primary_selection::zv1::client::{
            zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
            zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
        },
    },
};

use crate::app::App;

/// Text types we offer and accept, best first.
const MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
/// A paste larger than this is cut (a runaway program offering endless data).
const MAX_PASTE: usize = 16 << 20;

#[derive(Default)]
pub struct Clipboard {
    data: Option<DataDeviceManagerState>,
    primary: Option<PrimarySelectionManagerState>,
    device: Option<DataDevice>,
    primary_device: Option<PrimarySelectionDevice>,
    source: Option<CopyPasteSource>,
    primary_source: Option<PrimarySelectionSource>,
    /// What we offer on the clipboard and as the primary selection.
    text: String,
    primary_text: String,
}

/// Where a paste comes from.
pub enum Paste {
    /// We own the selection: no need to ask ourselves through a pipe.
    Own(String),
    Pipe(smithay_client_toolkit::data_device_manager::ReadPipe),
    Nothing,
}

impl Clipboard {
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<App>) -> Self {
        let data = DataDeviceManagerState::bind(globals, qh)
            .map_err(|e| log::warn!("no clipboard: {e}"))
            .ok();
        let primary = PrimarySelectionManagerState::bind(globals, qh)
            .map_err(|e| log::info!("no primary selection: {e}"))
            .ok();
        Self {
            data,
            primary,
            ..Self::default()
        }
    }

    pub fn add_seat(&mut self, qh: &QueueHandle<App>, seat: &WlSeat) {
        if self.device.is_none()
            && let Some(data) = &self.data
        {
            self.device = Some(data.get_data_device(qh, seat));
        }
        if self.primary_device.is_none()
            && let Some(primary) = &self.primary
        {
            self.primary_device = Some(primary.get_selection_device(qh, seat));
        }
    }

    /// Offer `text` on the clipboard (`serial`: the input event that asked for it).
    pub fn copy(&mut self, qh: &QueueHandle<App>, text: String, serial: u32) {
        let (Some(data), Some(device)) = (&self.data, &self.device) else {
            return;
        };
        let source = data.create_copy_paste_source(qh, MIMES);
        source.set_selection(device, serial);
        log::debug!("clipboard: offering {} bytes (serial {serial})", text.len());
        self.source = Some(source);
        self.text = text;
    }

    /// Offer `text` as the primary selection (what is selected with the mouse).
    pub fn copy_primary(&mut self, qh: &QueueHandle<App>, text: String, serial: u32) {
        let (Some(primary), Some(device)) = (&self.primary, &self.primary_device) else {
            return;
        };
        let source = primary.create_selection_source(qh, MIMES);
        source.set_selection(device, serial);
        log::debug!(
            "primary selection: offering {} bytes (serial {serial})",
            text.len()
        );
        self.primary_source = Some(source);
        self.primary_text = text;
    }

    pub fn paste(&self, primary: bool) -> Paste {
        if primary {
            if self.primary_source.is_some() {
                return Paste::Own(self.primary_text.clone());
            }
            let Some(offer) = self
                .primary_device
                .as_ref()
                .and_then(|d| d.data().selection_offer())
            else {
                return Paste::Nothing;
            };
            let Some(mime) = offer.with_mime_types(best_mime) else {
                return Paste::Nothing;
            };
            offer.receive(mime).map_or(Paste::Nothing, Paste::Pipe)
        } else {
            if self.source.is_some() {
                return Paste::Own(self.text.clone());
            }
            let Some(offer) = self.device.as_ref().and_then(|d| d.data().selection_offer()) else {
                return Paste::Nothing;
            };
            let Some(mime) = offer.with_mime_types(best_mime) else {
                return Paste::Nothing;
            };
            offer.receive(mime).map_or(Paste::Nothing, Paste::Pipe)
        }
    }
}

fn best_mime(offered: &[String]) -> Option<String> {
    MIMES
        .iter()
        .find(|m| offered.iter().any(|o| o == *m))
        .map(|m| (*m).to_string())
}

impl App {
    /// Write `text` to a program that asked for our selection, as fast as it reads.
    fn send_selection(&mut self, text: String, pipe: WritePipe) {
        log::debug!("sending {} bytes of our selection", text.len());
        if let Err(e) = rustix::fs::fcntl_setfl(&pipe, rustix::fs::OFlags::NONBLOCK) {
            log::warn!("clipboard pipe: {e}");
            return;
        }
        let bytes = text.into_bytes();
        let mut done = 0;
        let inserted = self.handle.insert_source(pipe, move |(), file, _| {
            let mut f: &std::fs::File = file;
            loop {
                match f.write(&bytes[done..]) {
                    Ok(0) => return PostAction::Remove,
                    Ok(n) => {
                        done += n;
                        if done == bytes.len() {
                            return PostAction::Remove;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return PostAction::Continue,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return PostAction::Remove,
                }
            }
        });
        if let Err(e) = inserted {
            log::warn!("clipboard: {e}");
        }
    }

    /// Paste the clipboard (or the primary selection) into the terminal.
    pub fn paste_from(&mut self, primary: bool) {
        let paste = self.clip.paste(primary);
        log::debug!(
            "paste ({}): {}",
            if primary { "primary" } else { "clipboard" },
            match &paste {
                Paste::Own(_) => "own",
                Paste::Pipe(_) => "pipe",
                Paste::Nothing => "nothing offered",
            }
        );
        match paste {
            Paste::Own(text) => self.paste_text(&text),
            Paste::Nothing => {}
            Paste::Pipe(pipe) => {
                // Read only what has arrived: a slow program must not stop the terminal.
                if let Err(e) = rustix::fs::fcntl_setfl(&pipe, rustix::fs::OFlags::NONBLOCK) {
                    log::warn!("paste pipe: {e}");
                    return;
                }
                let mut got = Vec::new();
                let inserted = self.handle.insert_source(pipe, move |(), file, app| {
                    let mut f: &std::fs::File = file;
                    let mut buf = [0u8; 16 * 1024];
                    loop {
                        match std::io::Read::read(&mut f, &mut buf) {
                            Ok(0) => {
                                app.paste_text(&String::from_utf8_lossy(&got));
                                return PostAction::Remove;
                            }
                            Ok(n) => {
                                got.extend_from_slice(&buf[..n]);
                                if got.len() > MAX_PASTE {
                                    log::warn!("paste cut at {MAX_PASTE} bytes");
                                    got.truncate(MAX_PASTE);
                                    app.paste_text(&String::from_utf8_lossy(&got));
                                    return PostAction::Remove;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                return PostAction::Continue;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(_) => return PostAction::Remove,
                        }
                    }
                });
                if let Err(e) = inserted {
                    log::warn!("paste: {e}");
                }
            }
        }
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        _: f64,
        _: f64,
        _: &WlSurface,
    ) {
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}

impl DataOfferHandler for App {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl DataSourceHandler for App {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: Option<String>) {}

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: String,
        pipe: WritePipe,
    ) {
        let text = self.clip.text.clone();
        self.send_selection(text, pipe);
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self.clip.source.as_ref().is_some_and(|s| s.inner() == source) {
            self.clip.source = None;
            self.clip.text.clear();
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl PrimarySelectionDeviceHandler for App {
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &ZwpPrimarySelectionDeviceV1) {}
}

impl PrimarySelectionSourceHandler for App {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionSourceV1,
        _: String,
        pipe: WritePipe,
    ) {
        let text = self.clip.primary_text.clone();
        self.send_selection(text, pipe);
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &ZwpPrimarySelectionSourceV1) {
        if self
            .clip
            .primary_source
            .as_ref()
            .is_some_and(|s| s.inner() == source)
        {
            self.clip.primary_source = None;
            self.clip.primary_text.clear();
        }
    }
}
