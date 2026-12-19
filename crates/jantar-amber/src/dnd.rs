//! Drag and drop of files (wl_data_device, `text/uri-list`), to and from other programs
//! and between the two panels.
//!
//! Out: a press on an entry and a move of a few pixels drags it, or all the marked
//! entries when it is one of them. In: files let go on a folder row go into that folder,
//! anywhere else on a panel into the panel's folder, as a copy or move job with the same
//! progress and questions as F5 and F6. On one file system files are moved, between file
//! systems copied, unless the program they come from offers only one of the two.

use std::io;
use std::path::{Path, PathBuf};

use smithay_client_toolkit::{
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{DataSourceHandler, DragSource},
    },
    reexports::{
        calloop::PostAction,
        client::{
            Connection, QueueHandle,
            globals::GlobalList,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_seat::WlSeat,
            },
        },
    },
    shell::WaylandSurface,
};

use crate::app::App;
use crate::draw::Hit;
use crate::ops::Kind;

const URI_LIST: &str = "text/uri-list";
/// Paths, one per line, for programs that take text only.
const TEXT: &str = "text/plain;charset=utf-8";
/// A list longer than this is not a list of files someone dragged.
const MAX_LIST: usize = 1 << 20;
/// Logical pixels the pointer moves with the button down before a drag starts.
pub const DRAG_START: f64 = 8.0;

pub struct Dnd {
    manager: Option<DataDeviceManagerState>,
    device: Option<DataDevice>,
    incoming: Option<Incoming>,
    /// Counts drags coming in, so a list read for an earlier one is ignored.
    generation: u64,
    outgoing: Option<Outgoing>,
}

struct Outgoing {
    source: DragSource,
    files: Vec<PathBuf>,
}

/// A drag over the window (from another program or from our own panels).
struct Incoming {
    generation: u64,
    offer: DragOffer,
    /// The local files it carries, once read.
    files: Option<Vec<PathBuf>>,
    /// Where a drop would go: panel and the folder row (None: the panel's folder).
    target: Option<(usize, Option<usize>)>,
    dropped: bool,
}

impl Dnd {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<App>) -> Self {
        let manager = DataDeviceManagerState::bind(globals, qh)
            .map_err(|e| log::info!("no drag and drop: {e}"))
            .ok();
        Self {
            manager,
            device: None,
            incoming: None,
            generation: 0,
            outgoing: None,
        }
    }

    pub fn add_seat(&mut self, qh: &QueueHandle<App>, seat: &WlSeat) {
        if self.device.is_none()
            && let Some(manager) = &self.manager
        {
            self.device = Some(manager.get_data_device(qh, seat));
        }
    }

    fn offer(&self, device: &WlDataDevice) -> Option<DragOffer> {
        let d = self.device.as_ref().filter(|d| d.inner() == device)?;
        d.data().drag_offer()
    }

    /// The row or panel a drop would go into, for drawing.
    pub fn target(&self) -> Option<(usize, Option<usize>)> {
        self.incoming.as_ref().and_then(|i| i.target)
    }
}

/// Move when all `files` are on the file system of `dir`, otherwise copy.
fn preferred(files: &[PathBuf], dir: &Path) -> DndAction {
    if files.iter().all(|f| jantar_xdg::files::same_device(f, dir)) {
        DndAction::Move
    } else {
        DndAction::Copy
    }
}

impl App {
    /// Start dragging `files` out, from the press with `serial`.
    pub(crate) fn dnd_start(&mut self, files: Vec<PathBuf>, serial: u32) {
        let (Some(manager), Some(device)) = (&self.dnd.manager, &self.dnd.device) else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let source = manager.create_drag_and_drop_source(
            &self.qh,
            [URI_LIST, TEXT],
            DndAction::Copy | DndAction::Move,
        );
        source.start_drag(device, self.window.wl_surface(), None, serial);
        log::debug!("drag and drop: dragging {} file(s)", files.len());
        self.dnd.outgoing = Some(Outgoing { source, files });
    }

    /// The folder a drop on `target` goes into.
    fn dnd_dir(&self, target: (usize, Option<usize>)) -> Option<PathBuf> {
        let panel = &self.panels[target.0];
        if panel.in_trash() {
            return None;
        }
        match target.1.and_then(|i| panel.entries.get(i)) {
            Some(e) if e.is_parent() => panel.dir.parent().map(Path::to_path_buf),
            Some(e) => Some(panel.dir.join(&e.name)),
            None => Some(panel.dir.clone()),
        }
    }

    /// What is under (`x`, `y`) in logical pixels: a folder row, else a panel.
    fn dnd_target_at(&self, x: f64, y: f64) -> Option<(usize, Option<usize>)> {
        let (x, y) = self.device((x, y));
        match self.layout.hit(x, y) {
            Hit::Row { panel, row } => {
                let p = &self.panels[panel];
                let index = p.top + row;
                let folder = p.entries.get(index).is_some_and(|e| e.dir);
                Some((panel, folder.then_some(index)))
            }
            Hit::Panel(panel) => Some((panel, None)),
            _ => None,
        }
    }

    /// Tell the dragging program what a drop here would do.
    fn dnd_offer_actions(&self) {
        let Some(inc) = &self.dnd.incoming else { return };
        let dir = inc.target.and_then(|t| self.dnd_dir(t));
        let action = match (&inc.files, dir) {
            _ if self.job.is_some() => None,
            (_, None) => None,
            (Some(files), _) if files.is_empty() => None,
            (Some(files), Some(dir)) => Some(preferred(files, &dir)),
            // Not read yet: copy is always safe.
            (None, Some(_)) => Some(DndAction::Copy),
        };
        match action {
            Some(pref) => {
                inc.offer
                    .accept_mime_type(inc.offer.serial, Some(URI_LIST.into()));
                inc.offer.set_actions(DndAction::Copy | DndAction::Move, pref);
            }
            None => {
                inc.offer.accept_mime_type(inc.offer.serial, None);
                inc.offer.set_actions(DndAction::empty(), DndAction::empty());
            }
        }
    }

    /// Read the offered list of files without waiting for it.
    fn dnd_read_list(&mut self, offer: &DragOffer, generation: u64) {
        let pipe = match offer.receive(URI_LIST.into()) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("drag and drop: cannot read the files: {e}");
                return;
            }
        };
        // The pipe comes blocking: a source that stalls must not stall the window.
        let flags = rustix::fs::fcntl_getfl(&pipe).map(|f| f | rustix::fs::OFlags::NONBLOCK);
        if let Err(e) = flags.and_then(|f| rustix::fs::fcntl_setfl(&pipe, f)) {
            log::warn!("drag and drop: {e}");
            return;
        }
        let mut got = Vec::new();
        let read = self.handle.insert_source(pipe, move |(), file, app| {
            let mut f: &std::fs::File = file;
            let mut buf = [0u8; 16 * 1024];
            loop {
                match io::Read::read(&mut f, &mut buf) {
                    Ok(0) => {
                        app.dnd_list(generation, &got);
                        return PostAction::Remove;
                    }
                    Ok(n) if got.len() + n <= MAX_LIST => got.extend_from_slice(&buf[..n]),
                    Ok(_) => {
                        log::warn!("drag and drop: list of files too long");
                        app.dnd_list(generation, &[]);
                        return PostAction::Remove;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return PostAction::Continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        log::warn!("drag and drop: {e}");
                        app.dnd_list(generation, &[]);
                        return PostAction::Remove;
                    }
                }
            }
        });
        if let Err(e) = read {
            log::warn!("drag and drop: {e}");
        }
    }

    fn dnd_list(&mut self, generation: u64, list: &[u8]) {
        let Some(inc) = self.dnd.incoming.as_mut().filter(|i| i.generation == generation) else {
            return;
        };
        let files = jantar_xdg::files::parse_uri_list(&String::from_utf8_lossy(list));
        inc.files = Some(files);
        if inc.dropped {
            self.dnd_perform();
        } else {
            self.dnd_offer_actions();
        }
    }

    fn dnd_moved(&mut self, x: f64, y: f64) {
        let target = self.dnd_target_at(x, y);
        let Some(inc) = self.dnd.incoming.as_mut() else {
            return;
        };
        if inc.target != target {
            inc.target = target;
            self.dnd_offer_actions();
            self.redraw();
        }
    }

    /// The files were let go and their list is here: copy or move them.
    fn dnd_perform(&mut self) {
        let Some(inc) = self.dnd.incoming.take() else {
            return;
        };
        self.redraw();
        let action = inc.offer.selected_action;
        let files = inc.files.unwrap_or_default();
        let Some(dir) = inc.target.and_then(|t| self.dnd_dir(t)) else {
            return;
        };
        let kind = if action == DndAction::Move {
            Kind::Move
        } else if action == DndAction::Copy {
            Kind::Copy
        } else {
            return;
        };
        if self.job.is_some() {
            if self.dialog.is_none() {
                let text = crate::tr::tr(self.lang, crate::tr::Msg::Busy).to_string();
                self.dialog = Some(crate::dialog::Dialog::message(text, Vec::new()));
            }
            return;
        }
        inc.offer.finish();
        // Already there (dragged within one folder), or a folder into itself: nothing to do.
        let files: Vec<PathBuf> = files
            .into_iter()
            .filter(|f| f.parent() != Some(dir.as_path()) && !dir.starts_with(f))
            .collect();
        log::info!(
            "drag and drop: {} {} file(s) to {}",
            if kind == Kind::Move { "moving" } else { "copying" },
            files.len(),
            dir.display()
        );
        self.start_job(kind, files, Some(dir));
    }
}

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
        _: &smithay_client_toolkit::reexports::client::protocol::wl_surface::WlSurface,
    ) {
        let Some(offer) = self.dnd.offer(device) else {
            return;
        };
        if !offer.with_mime_types(|m| m.iter().any(|m| m == URI_LIST)) {
            offer.accept_mime_type(offer.serial, None);
            offer.set_actions(DndAction::empty(), DndAction::empty());
            return;
        }
        self.dnd.generation += 1;
        let generation = self.dnd.generation;
        self.dnd.incoming = Some(Incoming {
            generation,
            offer: offer.clone(),
            files: None,
            target: None,
            dropped: false,
        });
        self.dnd_read_list(&offer, generation);
        self.dnd_moved(x, y);
        self.dnd_offer_actions();
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        // After a drop the list may still be on its way.
        if self.dnd.incoming.as_ref().is_some_and(|i| !i.dropped) {
            self.dnd.incoming = None;
            self.redraw();
        }
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, x: f64, y: f64) {
        self.dnd_moved(x, y);
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        let offer = self.dnd.offer(device);
        let Some(inc) = self.dnd.incoming.as_mut() else {
            return;
        };
        // The action chosen last counts.
        if let Some(offer) = offer {
            inc.offer = offer;
        }
        inc.dropped = true;
        if inc.files.is_some() {
            self.dnd_perform();
        }
    }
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
        source: &WlDataSource,
        mime: String,
        mut pipe: WritePipe,
    ) {
        let Some(out) = self.dnd.outgoing.as_ref().filter(|o| o.source.inner() == source) else {
            return;
        };
        let data: String = if mime == URI_LIST {
            out.files
                .iter()
                .map(|f| jantar_xdg::files::to_uri(f) + "\r\n")
                .collect()
        } else {
            let paths: Vec<_> = out.files.iter().map(|f| f.to_string_lossy()).collect();
            paths.join("\n")
        };
        // A program slow to read must not stop the window (nor our own panels reading it).
        let spawned = std::thread::Builder::new()
            .name("amber-dnd-send".into())
            .spawn(move || {
                if let Err(e) = io::Write::write_all(&mut pipe, data.as_bytes()) {
                    log::debug!("drag and drop: sending the files: {e}");
                }
            });
        if let Err(e) = spawned {
            log::warn!("drag and drop: {e}");
        }
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self
            .dnd
            .outgoing
            .as_ref()
            .is_some_and(|o| o.source.inner() == source)
        {
            self.dnd.outgoing = None;
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self
            .dnd
            .outgoing
            .as_ref()
            .is_some_and(|o| o.source.inner() == source)
        {
            self.dnd.outgoing = None;
            // The other program moved or copied them: inotify shows the change.
        }
    }

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}
