//! Files dragged in from other programs (wl_data_device, `text/uri-list`): dropped on the
//! desktop they go to the Desktop folder, in the cell where they were let go; on a folder
//! icon into that folder; on the trash to the trash, after a question.
//!
//! On one file system files are moved, between file systems copied (as file managers
//! do), unless the program they come from offers only one of the two. The list of files
//! is read as soon as the drag comes over the desktop, so the program learns early which
//! of the two will happen; copying runs in a thread, so big files never stop the shell.
//!
//! Desktop icons dragged out go to other programs as a real drag (the program moves or
//! copies the files; the desktop sees the change through inotify). Over the desktop the
//! same drag moves the icons, from the shell's own drag events: the compositor takes the
//! pointer away for the whole drag.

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
        calloop::{LoopHandle, PostAction, channel},
        client::{
            Connection, QueueHandle,
            globals::GlobalList,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_seat::WlSeat, wl_surface::WlSurface,
            },
        },
    },
};

use super::{Shell, TRASH_ACTION, TRASH_NOTE};
use crate::desktop::Spot;
use crate::menu::Action;
use crate::{notifications, tr, tr::Msg};

const URI_LIST: &str = "text/uri-list";
/// Paths, one per line, for programs that take text only.
const TEXT: &str = "text/plain;charset=utf-8";
/// A list longer than this is not a list of files someone dragged.
const MAX_LIST: usize = 1 << 20;
/// File names listed in the trash question; the rest are counted.
const LISTED: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Move,
    Copy,
}

/// What a file thread reports: the operation and the files it failed on.
pub struct Done {
    op: Op,
    failed: Vec<(PathBuf, io::Error)>,
}

pub struct Dnd {
    manager: Option<DataDeviceManagerState>,
    device: Option<DataDevice>,
    incoming: Option<Incoming>,
    /// Counts drags coming in, so a list read for an earlier one is ignored.
    generation: u64,
    done_tx: channel::Sender<Done>,
    /// Files dropped on the trash, waiting for the answer to the question.
    pub trash_pending: Vec<PathBuf>,
    outgoing: Option<Outgoing>,
}

/// Desktop icons being dragged (maybe out to other programs).
struct Outgoing {
    source: DragSource,
    /// The image under the pointer outside the desktop.
    icon: WlSurface,
    /// The grab offset was set on `icon`.
    placed: bool,
    files: Vec<PathBuf>,
    /// Over the dragged icons' monitor (the icons follow the pointer, no image); false at
    /// first, until the first enter here.
    over: bool,
    /// Over the desktop on any monitor (a drop there is taken).
    desk: bool,
    /// Dropped on the desktop: the shell did what the drop asked.
    done: bool,
    /// The action the target chose last.
    action: DndAction,
    /// Counts leaves (and enters), so a late check after a leave sees one followed.
    leaves: u64,
}

/// A drag from another program over the desktop.
struct Incoming {
    generation: u64,
    offer: DragOffer,
    /// The local files it carries, once read (empty: nothing we take).
    files: Option<Vec<PathBuf>>,
    /// The pointer on the desktop (None: over another surface of ours).
    at: Option<Spot>,
    /// The icon under the pointer that takes files (trash or folder).
    target: Option<usize>,
    dropped: bool,
}

impl Dnd {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Shell>, handle: &LoopHandle<'static, Shell>) -> Self {
        let manager = DataDeviceManagerState::bind(globals, qh)
            .map_err(|e| log::info!("no drag and drop: {e}"))
            .ok();
        let (done_tx, done_rx) = channel::channel::<Done>();
        let watched = handle.insert_source(done_rx, |event, _, shell: &mut Shell| {
            if let channel::Event::Msg(done) = event {
                shell.dnd_done(done);
            }
        });
        if let Err(e) = watched {
            log::warn!("drag and drop: {e}");
        }
        Self {
            manager,
            device: None,
            incoming: None,
            generation: 0,
            done_tx,
            trash_pending: Vec::new(),
            outgoing: None,
        }
    }

    pub fn add_seat(&mut self, qh: &QueueHandle<Shell>, seat: &WlSeat) {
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
}

/// Move when all `files` are on the file system of `dir`, otherwise copy.
fn preferred(files: &[PathBuf], dir: Option<&Path>) -> Op {
    match dir {
        Some(dir) if files.iter().all(|f| jantar_xdg::files::same_device(f, dir)) => Op::Move,
        _ => Op::Copy,
    }
}

fn actions(op: Op) -> (DndAction, DndAction) {
    let preferred = match op {
        Op::Move => DndAction::Move,
        Op::Copy => DndAction::Copy,
    };
    (DndAction::Copy | DndAction::Move, preferred)
}

impl Shell {
    /// Icons with `files` started moving on the desktop: drag them to other programs
    /// too, from the press with `serial` on icon `origin`.
    pub(super) fn dnd_start(
        &mut self,
        qh: &QueueHandle<Self>,
        origin: &WlSurface,
        serial: u32,
        files: Vec<PathBuf>,
    ) {
        let (Some(manager), Some(device)) = (&self.dnd.manager, &self.dnd.device) else {
            return;
        };
        let source =
            manager.create_drag_and_drop_source(qh, [URI_LIST, TEXT], DndAction::Copy | DndAction::Move);
        let icon = self.globals.compositor.create_surface(qh);
        source.start_drag(device, origin, Some(&icon), serial);
        self.desktop.drag_pass_through(&self.globals);
        log::debug!("drag and drop: dragging {} file(s) from the desktop", files.len());
        // The image shows from the start, right over the pressed icon: a quick move out to
        // another window may bring no event here at all. Over the desktop it goes.
        let mut placed = false;
        self.desktop
            .drag_image(&self.globals, &self.config, &icon, true, &mut placed);
        if let Some(old) = self.dnd.outgoing.replace(Outgoing {
            source,
            icon,
            placed,
            files,
            over: false,
            desk: false,
            done: false,
            action: DndAction::empty(),
            leaves: 0,
        }) {
            old.icon.destroy();
        }
    }

    /// Our own drag is over `at` on the desktop (None: elsewhere): on the icons' own
    /// monitor they follow, elsewhere they wait in their cells while the image of the
    /// icon is shown instead.
    fn dnd_own_moved(&mut self, at: Option<Spot>) {
        self.desktop
            .drag_motion(&self.globals, &mut self.text, &self.config, at);
        let over = self.desktop.on_drag_host(at);
        let Some(out) = self.dnd.outgoing.as_mut() else {
            return;
        };
        if out.over != over {
            out.over = over;
            self.desktop
                .drag_image(&self.globals, &self.config, &out.icon, !over, &mut out.placed);
        }
    }

    /// Our own drag ended (finished elsewhere or cancelled): forget it, the icons go back.
    fn dnd_own_end(&mut self) {
        let Some(out) = self.dnd.outgoing.take() else {
            return;
        };
        if !out.done {
            let qh = self.qh.clone();
            self.desktop
                .drag_end(&self.globals, &qh, &mut self.text, &self.config, None);
        }
        out.icon.destroy();
    }

    /// Where the files under the pointer would go: the folder icon's folder, else the
    /// Desktop folder (the trash: None).
    fn dnd_dir(&self, target: Option<usize>) -> Option<PathBuf> {
        match target.and_then(|t| self.desktop.item(t)) {
            Some((_, _, true)) => None,
            Some((_, crate::desktop::Open::Path(dir), _)) => Some(dir.clone()),
            _ => self.desktop.dir().map(Path::to_path_buf),
        }
    }

    /// Tell the dragging program what a drop here would do (or that it would do nothing).
    fn dnd_offer_actions(&self) {
        let Some(inc) = &self.dnd.incoming else { return };
        let op = match &inc.files {
            Some(files) if files.is_empty() || inc.at.is_none() => None,
            // The trash takes files by moving them.
            Some(_)
                if inc
                    .target
                    .is_some_and(|t| self.desktop.item(t).is_some_and(|i| i.2)) =>
            {
                Some(Op::Move)
            }
            // None with desktop icons off: nowhere to put them.
            Some(files) => self.dnd_dir(inc.target).map(|dir| preferred(files, Some(&dir))),
            // Not read yet: copy is always safe.
            None => Some(Op::Copy),
        };
        match op {
            Some(op) => {
                let (all, pref) = actions(op);
                inc.offer
                    .accept_mime_type(inc.offer.serial, Some(URI_LIST.into()));
                inc.offer.set_actions(all, pref);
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
        // The pipe comes blocking: a source that stalls must not stall the shell.
        let flags = rustix::fs::fcntl_getfl(&pipe).map(|f| f | rustix::fs::OFlags::NONBLOCK);
        if let Err(e) = flags.and_then(|f| rustix::fs::fcntl_setfl(&pipe, f)) {
            log::warn!("drag and drop: {e}");
            return;
        }
        let mut got = Vec::new();
        let read = self.handle.insert_source(pipe, move |(), file, shell| {
            let mut f: &std::fs::File = file;
            let mut buf = [0u8; 16 * 1024];
            loop {
                match io::Read::read(&mut f, &mut buf) {
                    Ok(0) => {
                        shell.dnd_list(generation, &got);
                        return PostAction::Remove;
                    }
                    Ok(n) if got.len() + n <= MAX_LIST => got.extend_from_slice(&buf[..n]),
                    Ok(_) => {
                        log::warn!("drag and drop: list of files too long");
                        shell.dnd_list(generation, &[]);
                        return PostAction::Remove;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return PostAction::Continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        log::warn!("drag and drop: {e}");
                        shell.dnd_list(generation, &[]);
                        return PostAction::Remove;
                    }
                }
            }
        });
        if let Err(e) = read {
            log::warn!("drag and drop: {e}");
        }
    }

    /// The list of files of drag `generation` arrived.
    fn dnd_list(&mut self, generation: u64, list: &[u8]) {
        let Some(inc) = self.dnd.incoming.as_mut().filter(|i| i.generation == generation) else {
            return;
        };
        let files = jantar_xdg::files::parse_uri_list(&String::from_utf8_lossy(list));
        log::debug!("drag and drop: {} files offered", files.len());
        inc.files = Some(files);
        if inc.dropped {
            self.dnd_perform();
        } else {
            self.dnd_offer_actions();
        }
    }

    /// The pointer moved to `at` on the desktop (None: elsewhere).
    fn dnd_moved(&mut self, at: Option<Spot>) {
        let target = self
            .desktop
            .dnd_hover(&self.globals, &mut self.text, &self.config, at);
        let Some(inc) = self.dnd.incoming.as_mut() else {
            return;
        };
        let changed = inc.at.is_some() != at.is_some() || inc.target != target;
        inc.at = at;
        inc.target = target;
        if changed {
            self.dnd_offer_actions();
        }
    }

    /// The files were let go and their list is here: do what the drop asks.
    fn dnd_perform(&mut self) {
        let Some(inc) = self.dnd.incoming.take() else {
            return;
        };
        self.desktop
            .dnd_hover(&self.globals, &mut self.text, &self.config, None);
        let action = inc.offer.selected_action;
        let files = inc.files.unwrap_or_default();
        let (Some(at), false) = (inc.at, files.is_empty()) else {
            return;
        };
        let op = if action == DndAction::Move {
            Op::Move
        } else if action == DndAction::Copy {
            Op::Copy
        } else {
            log::debug!("drag and drop: dropped with action {action:?}, nothing done");
            return;
        };
        // What is under the pointer now: the icons may have changed since the last motion.
        let target = self.desktop.dnd_target_at(&self.config, at);
        let trash = target.and_then(|t| self.desktop.item(t)).is_some_and(|i| i.2);
        let dir = if trash { None } else { self.dnd_dir(target) };
        if !trash && dir.is_none() {
            log::debug!("drag and drop: nowhere to put the files");
            return;
        }
        // The data is read and has a place: the program may let the drag go.
        inc.offer.finish();
        let Some(dir) = dir else {
            self.dnd_ask_trash(files);
            return;
        };
        let mut jobs: Vec<(PathBuf, PathBuf)> = Vec::new();
        for f in files {
            let Some(name) = f.file_name() else { continue };
            // Already there (dragged from a window showing this folder): nothing to do.
            if f.parent() == Some(dir.as_path()) || f == dir {
                continue;
            }
            let taken: Vec<PathBuf> = jobs.iter().map(|(_, to)| to.clone()).collect();
            match jantar_xdg::files::free_name_besides(&dir, name, &taken) {
                Ok(to) => jobs.push((f, to)),
                Err(e) => {
                    let failed = vec![self.file_error(&f, &e)];
                    self.desktop_error(not_done(op), failed);
                }
            }
        }
        if jobs.is_empty() {
            return;
        }
        // New icons appear where the files were let go.
        if target.is_none() {
            let names: Vec<String> = jobs
                .iter()
                .filter_map(|(_, to)| to.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            let ids: Vec<&str> = names.iter().map(String::as_str).collect();
            self.desktop.place_new_many(&self.config, &ids, at);
        }
        log::info!(
            "drag and drop: {} {} file(s) to {}",
            if op == Op::Move { "moving" } else { "copying" },
            jobs.len(),
            dir.display()
        );
        let tx = self.dnd.done_tx.clone();
        let spawned = std::thread::Builder::new()
            .name("jantar-dnd".into())
            .spawn(move || {
                let mut failed = Vec::new();
                for (from, to) in jobs {
                    let done = match op {
                        Op::Move => jantar_xdg::files::move_to(&from, &to),
                        Op::Copy => jantar_xdg::files::copy_tree(&from, &to),
                    };
                    match done {
                        Ok(()) => log::info!("drag and drop: {} -> {}", from.display(), to.display()),
                        Err(e) => failed.push((from, e)),
                    }
                }
                let _ = tx.send(Done { op, failed });
            });
        if let Err(e) = spawned {
            log::warn!("drag and drop: cannot start copying: {e}");
        }
    }

    /// A file thread finished.
    fn dnd_done(&mut self, done: Done) {
        let failed = done.failed.iter().map(|(f, e)| self.file_error(f, e)).collect();
        self.desktop_error(not_done(done.op), failed);
    }

    /// Files from another program let go on the trash: ask first (a note with a button;
    /// a menu needs a fresh button press, which a drop does not give).
    fn dnd_ask_trash(&mut self, files: Vec<PathBuf>) {
        let mut names: Vec<String> = files
            .iter()
            .take(LISTED)
            .map(|f| {
                f.file_name()
                    .unwrap_or(f.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        if files.len() > LISTED {
            names.push(format!("… (+{})", files.len() - LISTED));
        }
        log::info!(
            "drag and drop: {} file(s) dropped on the trash, asking",
            files.len()
        );
        self.dnd.trash_pending = files;
        self.notification(notifications::Event::Show(notifications::Note {
            id: TRASH_NOTE,
            app: "Jantar".into(),
            summary: tr::tr(self.lang, Msg::TrashQuestion).into(),
            body: names.join("\n"),
            icon: Some("user-trash".into()),
            image: None,
            actions: vec![(
                TRASH_ACTION.to_string(),
                tr::tr(self.lang, Msg::TrashButton).to_string(),
            )],
            timeout: Some(None),
            critical: false,
            transient: false,
            progress: None,
        }));
    }

    /// The trash question was answered with the button.
    pub(super) fn dnd_trash_confirmed(&mut self) {
        let files = std::mem::take(&mut self.dnd.trash_pending);
        if !files.is_empty() {
            self.run_action(Action::Trash(files));
        }
    }
}

fn not_done(op: Op) -> Msg {
    match op {
        Op::Move => Msg::NotMoved,
        Op::Copy => Msg::NotCopied,
    }
}

impl DataDeviceHandler for Shell {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        x: f64,
        y: f64,
        surface: &WlSurface,
    ) {
        // None: a drag inside one program that keeps its data to itself.
        let Some(offer) = self.dnd.offer(device) else {
            return;
        };
        let at = self.desktop.dnd_point(surface, (x, y));
        if let Some(out) = self.dnd.outgoing.as_mut() {
            out.leaves += 1; // a pending leave is over
            out.desk = at.is_some();
            // Our own icons: over the desktop they move, a drop there places them.
            let action = if at.is_some() {
                DndAction::Move
            } else {
                DndAction::empty()
            };
            offer.accept_mime_type(offer.serial, at.map(|_| URI_LIST.into()));
            offer.set_actions(action, action);
            self.dnd_own_moved(at);
            return;
        }
        let files = offer.with_mime_types(|m| m.iter().any(|m| m == URI_LIST));
        if at.is_none() || !files {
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
            at: None,
            target: None,
            dropped: false,
        });
        self.dnd_read_list(&offer, generation);
        self.dnd_moved(at);
        self.dnd_offer_actions();
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        if let Some(out) = self.dnd.outgoing.as_mut().filter(|o| !o.done) {
            // Between two of our surfaces a leave comes right before the next enter: the
            // icons go back only when none follows.
            out.leaves += 1;
            let leave = out.leaves;
            self.handle.insert_idle(move |shell| {
                if shell
                    .dnd
                    .outgoing
                    .as_ref()
                    .is_some_and(|o| o.leaves == leave && !o.done)
                {
                    shell.dnd_own_moved(None);
                }
            });
            return;
        }
        // After a drop the list may still be on its way.
        if self.dnd.incoming.as_ref().is_some_and(|i| !i.dropped) {
            self.dnd.incoming = None;
            self.desktop
                .dnd_hover(&self.globals, &mut self.text, &self.config, None);
        }
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice, x: f64, y: f64) {
        let Some(offer) = self.dnd.offer(device) else {
            return;
        };
        let at = self.desktop.dnd_point(&offer.surface, (x, y));
        if self.dnd.outgoing.is_some() {
            let was = self
                .dnd
                .outgoing
                .as_mut()
                .map(|o| std::mem::replace(&mut o.desk, at.is_some()));
            if was != Some(at.is_some()) {
                let action = if at.is_some() {
                    DndAction::Move
                } else {
                    DndAction::empty()
                };
                offer.accept_mime_type(offer.serial, at.map(|_| URI_LIST.into()));
                offer.set_actions(action, action);
            }
            self.dnd_own_moved(at);
        } else if self.dnd.incoming.is_some() {
            self.dnd_moved(at);
        }
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        let offer = self.dnd.offer(device);
        if let Some(out) = self.dnd.outgoing.as_mut() {
            // Our own icons let go on the desktop.
            out.done = true;
            let at = offer
                .as_ref()
                .and_then(|o| self.desktop.dnd_point(&o.surface, (o.x, o.y)));
            if let Some(o) = &offer
                && !o.selected_action.is_empty()
            {
                o.finish();
            }
            let qh = self.qh.clone();
            let event = self
                .desktop
                .drag_end(&self.globals, &qh, &mut self.text, &self.config, at);
            if let Some(crate::desktop::Event::Drop { target, files, at }) = event {
                self.drop_on_icon(target, files, at);
            }
            return;
        }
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

impl DataOfferHandler for Shell {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

/// Desktop files dragged out to other programs.
impl DataSourceHandler for Shell {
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
        // A program slow to read must not stop the shell.
        let spawned = std::thread::Builder::new()
            .name("jantar-dnd-send".into())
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
        // labwc sends this after dnd_finished too: by then the drag is forgotten.
        if self
            .dnd
            .outgoing
            .as_ref()
            .is_some_and(|o| o.source.inner() == source)
        {
            log::debug!("drag and drop: dragging from the desktop cancelled");
            self.dnd_own_end();
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        let Some(out) = self.dnd.outgoing.as_ref().filter(|o| o.source.inner() == source) else {
            return;
        };
        if !out.done {
            log::info!(
                "drag and drop: {} file(s) taken by another program ({:?})",
                out.files.len(),
                out.action
            );
        }
        self.dnd_own_end();
    }

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource, action: DndAction) {
        if let Some(out) = self.dnd.outgoing.as_mut().filter(|o| o.source.inner() == source) {
            out.action = action;
        }
    }
}
