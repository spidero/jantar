//! Drag and drop of files (wl_data_device, `text/uri-list`), to and from other programs
//! and between the two panels.
//!
//! Out: a press on an entry and a move of a few pixels drags it, or all the marked
//! entries when it is one of them. In: files let go on a folder row go into that folder,
//! anywhere else on a panel into the panel's folder, as a copy or move job with the same
//! progress and questions as F5 and F6. On one file system files are moved, between file
//! systems copied, unless the program they come from offers only one of the two.
//!
//! Out of an archive: files dragged to another program are taken out to a folder of
//! their own first, when the program asks for them (the list is sent once they are
//! there, with the progress in the window meanwhile); let go on the other panel they
//! are taken out straight into its folder, as F5 does. Only copied, never moved.
//!
//! The clipboard uses the same device: Ctrl+C and Ctrl+X offer the files as
//! `x-special/gnome-copied-files` (with "copy" or "cut", as GTK file managers read it),
//! `text/uri-list` and plain paths; Ctrl+V reads them from any program into the panel.

use std::io;
use std::path::{Path, PathBuf};

use smithay_client_toolkit::{
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler, DragSource},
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
    },
    shell::WaylandSurface,
};

use crate::app::App;
use crate::archive::{Format, Pick};
use crate::draw::Hit;
use crate::ops::Kind;
use crate::panel::Entry;

const URI_LIST: &str = "text/uri-list";
/// Files on the clipboard as GTK file managers put them: "copy" or "cut", then URIs.
const GNOME_FILES: &str = "x-special/gnome-copied-files";
/// Dolphin's mark of files cut (not copied): "1".
const KDE_CUT: &str = "application/x-kde-cutselection";
/// Paths, one per line, for programs that take text only.
const TEXT: &str = "text/plain;charset=utf-8";
/// The names plain text goes by, the best first.
const TEXTS: [&str; 3] = [TEXT, "UTF8_STRING", "text/plain"];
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
    /// The files we put on the clipboard, while they are there.
    clip: Option<Clip>,
    /// The serial of the last key or button press (the clipboard needs one).
    pub serial: u32,
    /// Programs waiting for the list of files being taken out of an archive.
    waiting: Vec<(String, WritePipe)>,
}

struct Clip {
    source: CopyPasteSource,
    files: Vec<PathBuf>,
    cut: bool,
    /// A text in place of files.
    text: Option<String>,
}

/// The label beside the pointer during a drag, gone with it.
struct Label(WlSurface);

impl Drop for Label {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

struct Outgoing {
    source: DragSource,
    _label: Label,
    files: Vec<PathBuf>,
    /// Dragged out of an archive: `files` are where they will be taken out to.
    arc: Option<ArcDrag>,
}

/// What a drag out of an archive takes out, and how far it got.
pub struct ArcDrag {
    pub file: PathBuf,
    pub format: Format,
    pub pick: Pick,
    /// The folder they are taken out to for other programs.
    pub dest: PathBuf,
    state: Taken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    No,
    Going,
    Done,
    Failed,
}

impl ArcDrag {
    pub fn new(file: PathBuf, format: Format, pick: Pick, dest: PathBuf) -> Self {
        Self {
            file,
            format,
            pick,
            dest,
            state: Taken::No,
        }
    }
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
    /// Our own drag out of an archive: taken out straight to the drop's folder.
    own_arc: bool,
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
            clip: None,
            serial: 0,
            waiting: Vec::new(),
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
    /// Start dragging `files` out, from the press with `serial` on `entry` of `panel`;
    /// out of an archive with `arc` (only copied then).
    pub(crate) fn dnd_start(
        &mut self,
        files: Vec<PathBuf>,
        (panel, entry): (usize, &Entry),
        serial: u32,
        arc: Option<ArcDrag>,
    ) {
        let (Some(manager), Some(device)) = (&self.dnd.manager, &self.dnd.device) else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let source = manager.create_drag_and_drop_source(
            &self.qh,
            [URI_LIST, TEXT],
            if arc.is_some() {
                DndAction::Copy
            } else {
                DndAction::Copy | DndAction::Move
            },
        );
        let label = Label(self.compositor.create_surface(&self.qh));
        source.start_drag(device, self.window.wl_surface(), Some(&label.0), serial);
        self.draw_drag_label(&label.0, panel, entry, files.len());
        log::debug!("drag and drop: dragging {} file(s)", files.len());
        // A drag left before is over: nobody waits for its files any more.
        self.dnd.waiting.clear();
        self.dnd.outgoing = Some(Outgoing {
            source,
            _label: label,
            files,
            arc,
        });
    }

    /// A program asked for the files of a drag out of an archive: send their list once
    /// they are taken out (start that now, if not yet).
    fn dnd_arc_send(&mut self, mime: String, pipe: WritePipe) {
        let Some(out) = self.dnd.outgoing.as_mut() else {
            return;
        };
        let Some(arc) = out.arc.as_mut() else { return };
        match arc.state {
            Taken::Done => {
                let data = offered(&out.files, false, &mime);
                send(pipe, data);
            }
            // Nothing to give: the program gets an empty list.
            Taken::Failed => {}
            Taken::Going => self.dnd.waiting.push((mime, pipe)),
            Taken::No => {
                if self.job.is_some() {
                    return;
                }
                if let Err(e) = std::fs::create_dir_all(&arc.dest) {
                    log::warn!("drag and drop: {}: {e}", arc.dest.display());
                    arc.state = Taken::Failed;
                    return;
                }
                arc.state = Taken::Going;
                let (file, format, pick, dest) =
                    (arc.file.clone(), arc.format, arc.pick.clone(), arc.dest.clone());
                let n = pick.wanted.len().max(1);
                self.dnd.waiting.push((mime, pipe));
                self.run_archive(Kind::Extract, n, move |w, tools| {
                    crate::archive::extract(w, &file, format, tools, &pick, &dest);
                });
            }
        }
    }

    /// The job ended: when it took out the files of a drag, send their list to the
    /// programs waiting (or nothing, when it failed). Whether it was such a job.
    pub(crate) fn dnd_taken(&mut self, ok: bool) -> bool {
        let Some(arc) = self
            .dnd
            .outgoing
            .as_mut()
            .and_then(|o| o.arc.as_mut())
            .filter(|a| a.state == Taken::Going)
        else {
            return false;
        };
        arc.state = if ok { Taken::Done } else { Taken::Failed };
        let files = self
            .dnd
            .outgoing
            .as_ref()
            .map(|o| o.files.clone())
            .unwrap_or_default();
        for (mime, pipe) in std::mem::take(&mut self.dnd.waiting) {
            if ok {
                send(pipe, offered(&files, false, &mime));
            }
        }
        true
    }

    /// The folder a drop on `target` goes into.
    fn dnd_dir(&self, target: (usize, Option<usize>)) -> Option<PathBuf> {
        let panel = &self.panels[target.0];
        // Not into an archive (F5 adds to a ZIP).
        if panel.in_trash() || panel.arc.is_some() {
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
            _ if inc.own_arc => Some(DndAction::Copy),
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
        match offer.receive(URI_LIST.into()) {
            Ok(pipe) => self.read_pipe(pipe, move |app, list| app.dnd_list(generation, &list)),
            Err(e) => log::warn!("drag and drop: cannot read the files: {e}"),
        }
    }

    /// Read `pipe` to its end without blocking the window, then hand the bytes to
    /// `done` (nothing on an error or when too long).
    fn read_pipe(
        &mut self,
        pipe: smithay_client_toolkit::data_device_manager::ReadPipe,
        done: impl FnOnce(&mut App, Vec<u8>) + 'static,
    ) {
        // The pipe comes blocking: a source that stalls must not stall the window.
        let flags = rustix::fs::fcntl_getfl(&pipe).map(|f| f | rustix::fs::OFlags::NONBLOCK);
        if let Err(e) = flags.and_then(|f| rustix::fs::fcntl_setfl(&pipe, f)) {
            log::warn!("reading files offered: {e}");
            return;
        }
        let mut got = Vec::new();
        let mut done = Some(done);
        let read = self.handle.insert_source(pipe, move |(), file, app| {
            let mut f: &std::fs::File = file;
            let mut buf = [0u8; 16 * 1024];
            let mut finish = |app: &mut App, data: Vec<u8>| {
                if let Some(done) = done.take() {
                    done(app, data);
                }
                PostAction::Remove
            };
            loop {
                match io::Read::read(&mut f, &mut buf) {
                    Ok(0) => return finish(app, std::mem::take(&mut got)),
                    Ok(n) if got.len() + n <= MAX_LIST => got.extend_from_slice(&buf[..n]),
                    Ok(_) => {
                        log::warn!("list of files offered too long");
                        return finish(app, Vec::new());
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return PostAction::Continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        log::warn!("reading files offered: {e}");
                        return finish(app, Vec::new());
                    }
                }
            }
        });
        if let Err(e) = read {
            log::warn!("reading files offered: {e}");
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
        if inc.own_arc {
            let Some(arc) = self.dnd.outgoing.as_ref().and_then(|o| o.arc.as_ref()) else {
                return;
            };
            let (file, format, pick) = (arc.file.clone(), arc.format, arc.pick.clone());
            log::info!(
                "drag and drop: taking {} out to {}",
                file.display(),
                dir.display()
            );
            let n = pick.wanted.len().max(1);
            self.run_archive(Kind::Extract, n, move |w, tools| {
                crate::archive::extract(w, &file, format, tools, &pick, &dir);
            });
            return;
        }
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

impl App {
    /// Put `files` on the clipboard, to copy or (`cut`) to move where they are pasted.
    pub(crate) fn clip_put(&mut self, files: Vec<PathBuf>, cut: bool) {
        let (Some(manager), Some(device)) = (&self.dnd.manager, &self.dnd.device) else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let mut mimes = vec![GNOME_FILES, URI_LIST, TEXT];
        if cut {
            mimes.push(KDE_CUT);
        }
        let source = manager.create_copy_paste_source(&self.qh, mimes);
        source.set_selection(device, self.dnd.serial);
        log::info!(
            "clipboard: {} {} file(s)",
            if cut { "cut" } else { "copied" },
            files.len()
        );
        self.dnd.clip = Some(Clip {
            source,
            files,
            cut,
            text: None,
        });
    }

    /// Put `text` on the clipboard.
    pub(crate) fn clip_put_text(&mut self, text: String) {
        let (Some(manager), Some(device)) = (&self.dnd.manager, &self.dnd.device) else {
            return;
        };
        let source = manager.create_copy_paste_source(&self.qh, TEXTS);
        source.set_selection(device, self.dnd.serial);
        self.dnd.clip = Some(Clip {
            source,
            files: Vec::new(),
            cut: false,
            text: Some(text),
        });
    }

    /// Hand the first line of the text on the clipboard to `then` (not called when
    /// there is none).
    pub(crate) fn clip_text(&mut self, then: impl FnOnce(&mut App, &str) + 'static) {
        fn first(text: &str) -> &str {
            text.trim_start().lines().next().unwrap_or_default().trim_end()
        }
        if let Some(clip) = &self.dnd.clip {
            let text = clip
                .text
                .clone()
                .unwrap_or_else(|| offered(&clip.files, clip.cut, TEXT));
            then(self, first(&text));
            return;
        }
        let Some(offer) = self.dnd.device.as_ref().and_then(|d| d.data().selection_offer()) else {
            return;
        };
        let mime = offer.with_mime_types(|m| TEXTS.into_iter().find(|t| m.iter().any(|x| x == t)));
        let Some(mime) = mime else { return };
        match offer.receive(mime.into()) {
            Ok(pipe) => self.read_pipe(pipe, move |app, data| {
                let text = String::from_utf8_lossy(&data);
                if !first(&text).is_empty() {
                    then(app, first(&text));
                    app.redraw();
                }
            }),
            Err(e) => log::warn!("clipboard: {e}"),
        }
    }

    /// Paste the files on the clipboard into `dir`: a copy, or a move when they were cut.
    pub(crate) fn clip_paste(&mut self, dir: PathBuf) {
        // Our own: no need to go through a pipe.
        if let Some(clip) = &self.dnd.clip {
            if clip.text.is_some() {
                return;
            }
            let (files, cut) = (clip.files.clone(), clip.cut);
            if cut {
                // Moved away: the clipboard would point at nothing.
                self.dnd.clip = None;
                if let Some(device) = &self.dnd.device {
                    device.unset_selection(self.dnd.serial);
                }
            }
            self.clip_pasted(files, cut, dir);
            return;
        }
        let Some(offer) = self.dnd.device.as_ref().and_then(|d| d.data().selection_offer()) else {
            return;
        };
        let (gnome, uris, kde_cut) = offer.with_mime_types(|m| {
            let has = |t: &str| m.iter().any(|x| x == t);
            (has(GNOME_FILES), has(URI_LIST), has(KDE_CUT))
        });
        let mime = if gnome {
            GNOME_FILES
        } else if uris {
            URI_LIST
        } else {
            return;
        };
        match offer.receive(mime.into()) {
            Ok(pipe) => self.read_pipe(pipe, move |app, data| {
                let (files, cut) = parse_clipboard(&String::from_utf8_lossy(&data), gnome);
                // Dolphin marks a cut by a mime type of its own, without reading it.
                app.clip_pasted(files, cut || (!gnome && kde_cut), dir);
            }),
            Err(e) => log::warn!("clipboard: {e}"),
        }
    }

    fn clip_pasted(&mut self, files: Vec<PathBuf>, cut: bool, dir: PathBuf) {
        // A folder into itself would never end.
        let files: Vec<PathBuf> = files.into_iter().filter(|f| !dir.starts_with(f)).collect();
        if files.is_empty() {
            return;
        }
        if self.job.is_some() {
            if self.dialog.is_none() {
                let text = crate::tr::tr(self.lang, crate::tr::Msg::Busy).to_string();
                self.dialog = Some(crate::dialog::Dialog::message(text, Vec::new()));
            }
            return;
        }
        // Moving within one folder changes nothing; a copy there asks for a new name.
        if cut && files.iter().all(|f| f.parent() == Some(dir.as_path())) {
            return;
        }
        log::info!(
            "clipboard: pasting {} file(s) into {}",
            files.len(),
            dir.display()
        );
        let kind = if cut { Kind::Move } else { Kind::Copy };
        self.start_job(kind, files, Some(dir));
    }
}

/// The files of a clipboard text: GNOME's ("copy" or "cut", then a URI a line) when
/// `gnome`, else a URI list. Whether they were cut.
fn parse_clipboard(text: &str, gnome: bool) -> (Vec<PathBuf>, bool) {
    if !gnome {
        return (jantar_xdg::files::parse_uri_list(text), false);
    }
    let mut lines = text.lines();
    let cut = lines.next().is_some_and(|l| l.trim() == "cut");
    let rest: Vec<&str> = lines.collect();
    (jantar_xdg::files::parse_uri_list(&rest.join("\n")), cut)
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
        // Our own drag out of an archive: asking for its list would take the files out
        // to the side folder just for crossing our window.
        let own_arc = self.dnd.outgoing.as_ref().is_some_and(|o| o.arc.is_some());
        self.dnd.incoming = Some(Incoming {
            generation,
            offer: offer.clone(),
            files: own_arc.then(Vec::new),
            target: None,
            dropped: false,
            own_arc,
        });
        if !own_arc {
            self.dnd_read_list(&offer, generation);
        }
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
        pipe: WritePipe,
    ) {
        if self
            .dnd
            .outgoing
            .as_ref()
            .is_some_and(|o| o.source.inner() == source && o.arc.is_some())
        {
            self.dnd_arc_send(mime, pipe);
            return;
        }
        if let Some(text) = self
            .dnd
            .clip
            .as_ref()
            .filter(|c| c.source.inner() == source)
            .and_then(|c| c.text.clone())
        {
            send(pipe, text);
            return;
        }
        let (files, cut) =
            if let Some(out) = self.dnd.outgoing.as_ref().filter(|o| o.source.inner() == source) {
                (&out.files, false)
            } else if let Some(clip) = self.dnd.clip.as_ref().filter(|c| c.source.inner() == source) {
                (&clip.files, clip.cut)
            } else {
                return;
            };
        let data = offered(files, cut, &mime);
        send(pipe, data);
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        // Another program took the clipboard.
        if self.dnd.clip.as_ref().is_some_and(|c| c.source.inner() == source) {
            self.dnd.clip = None;
        }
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

/// Write `data` to a program; one slow to read must not stop the window (nor our own
/// panels reading it).
fn send(mut pipe: WritePipe, data: String) {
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

/// `files` as the program asked for them in `mime`.
fn offered(files: &[PathBuf], cut: bool, mime: &str) -> String {
    let uris = || files.iter().map(|f| jantar_xdg::files::to_uri(f));
    match mime {
        URI_LIST => uris().map(|u| u + "\r\n").collect(),
        GNOME_FILES => {
            let head = if cut { "cut" } else { "copy" };
            std::iter::once(head.to_string())
                .chain(uris())
                .collect::<Vec<_>>()
                .join("\n")
        }
        KDE_CUT => "1".into(),
        _ => {
            let paths: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
            paths.join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_formats_round_trip() {
        let files = vec![PathBuf::from("/home/a/x y.txt"), PathBuf::from("/tmp/ż")];
        let gnome = offered(&files, true, GNOME_FILES);
        assert!(gnome.starts_with("cut\nfile:///home/a/x%20y.txt\n"));
        assert_eq!(parse_clipboard(&gnome, true), (files.clone(), true));
        let copy = offered(&files, false, GNOME_FILES);
        assert_eq!(parse_clipboard(&copy, true), (files.clone(), false));
        let list = offered(&files, false, URI_LIST);
        assert_eq!(parse_clipboard(&list, false), (files.clone(), false));
        assert_eq!(offered(&files, false, TEXT), "/home/a/x y.txt\n/tmp/ż");
        assert_eq!(offered(&files, true, KDE_CUT), "1");
    }
}
