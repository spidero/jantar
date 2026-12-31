//! The quick view (Ctrl+Shift+Q): the file under the cursor shown in place of the other
//! panel, following the cursor. The files are read in a thread, one at a time, once the
//! cursor rests; the keys keep working in the active panel. Shift+PageUp and
//! Shift+PageDown, or the wheel over it, scroll it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use jantar_config::Lang;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::app::App;
use crate::menu::Cmd;
use crate::ops::Report;
use crate::panel::{Entry, list_dir};
use crate::tr::{Msg, tr};
use crate::viewer::{self, Body, Preview, Viewer};

/// The cursor rests this long before the file is read.
const REST: Duration = Duration::from_millis(80);

/// Names shown of a folder.
const MAX_NAMES: usize = 2000;

/// What is shown: another path, size or time is read anew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    path: PathBuf,
    size: u64,
    mtime: i64,
    /// In an archive: not on the disk.
    arc: bool,
    hidden: bool,
}

#[derive(Default)]
pub struct Quick {
    pub viewer: Option<Viewer>,
    /// Under the cursor now.
    wanted: Option<Shown>,
    /// A file is being read.
    reading: bool,
    /// Waiting for the cursor to rest.
    waiting: bool,
}

impl App {
    /// Ctrl+Shift+Q: on, or off again. It needs the place of the second panel.
    pub(crate) fn toggle_quick(&mut self) {
        self.quick = match self.quick {
            Some(_) => None,
            None => Some(Quick::default()),
        };
        if self.quick.is_some() {
            self.single = false;
        }
        log::info!("quick view: {}", self.quick.is_some());
    }

    /// The cursor may have moved: what is under it is read once it rests.
    pub(crate) fn follow_quick(&mut self) {
        let p = &self.panels[self.active];
        let Some(q) = &mut self.quick else { return };
        let wanted = p.current().filter(|e| !e.is_parent()).map(|e| Shown {
            path: p.dir.join(&e.name),
            // A folder's changes only when it is counted.
            size: if e.dir { 0 } else { e.size },
            mtime: e.mtime,
            arc: p.arc.is_some(),
            hidden: p.show_hidden,
        });
        if wanted == q.wanted {
            return;
        }
        q.wanted = wanted;
        if q.wanted.is_none() {
            q.viewer = None;
        } else if !q.waiting {
            q.waiting = true;
            let timer = Timer::from_duration(REST);
            let _ = self.handle.insert_source(timer, |_, _, app: &mut App| {
                if let Some(q) = &mut app.quick {
                    q.waiting = false;
                }
                app.read_quick();
                TimeoutAction::Drop
            });
        }
    }

    fn read_quick(&mut self) {
        let Some(q) = self.quick.as_mut().filter(|q| !q.reading) else {
            return;
        };
        let Some(what) = q.wanted.clone() else { return };
        q.reading = true;
        let (tx, lang) = (self.reports.clone(), self.lang);
        std::thread::spawn(move || {
            let viewer = Box::new(open(&what, lang));
            let _ = tx.send(Report::Quick { what, viewer });
        });
    }

    /// Read: shown, unless the cursor is elsewhere by now.
    pub(crate) fn quick_read(&mut self, what: Shown, mut v: Viewer) {
        let Some(q) = &mut self.quick else { return };
        q.reading = false;
        if q.wanted.as_ref() != Some(&what) {
            if !q.waiting {
                self.read_quick();
            }
            return;
        }
        if v.of_file() {
            let name = what.path.file_name().unwrap_or_default().to_string_lossy();
            let mime = self.icons.mime_of(&name).map(str::to_owned);
            v.preview = self
                .plugins
                .ask_preview(&what.path, &name, what.size, what.mtime, mime)
                .map(|(plugin, title)| Preview::waiting(plugin, title));
        }
        let lang = self.lang;
        v.beside = Some(format!(
            "{} · {}",
            tr(lang, Msg::QuickView),
            self.keys.shown(Cmd::QuickView)
        ));
        log::debug!("quick view: {}", what.path.display());
        // The same file, changed: read on from the same place.
        let top = q
            .viewer
            .as_ref()
            .filter(|old| old.path == v.path)
            .map(|old| old.top);
        q.viewer = Some(v);
        if let Some(top) = top.filter(|t| *t > 0) {
            self.scroll_quick(top as isize, false);
        }
    }

    /// Scroll it by `by` lines, or pages.
    pub(crate) fn scroll_quick(&mut self, by: isize, pages: bool) {
        let (s, h) = (
            self.scale_factor() as f32,
            self.layout.cover_rect().map_or(0, |r| r.h),
        );
        let rows = Viewer::rows(h, s, &self.look);
        if let Some(v) = self.quick.as_mut().and_then(|q| q.viewer.as_mut()) {
            v.scroll(if pages { by * rows as isize } else { by }, rows);
        }
    }
}

/// `what` in a viewer: a file (a picture decoded), a folder as what it holds. Nothing
/// that is not a plain file is read (a pipe would wait for ever).
fn open(what: &Shown, lang: Lang) -> Viewer {
    let meta = if what.arc { None } else { what.path.metadata().ok() };
    match meta {
        Some(m) if m.is_dir() => folder(&what.path, what.hidden, lang),
        Some(m) if m.is_file() => {
            let mut v = Viewer::open(&what.path, lang);
            if matches!(v.body, Body::Loading) {
                v.body = match viewer::decode(&what.path) {
                    Ok(p) => Body::Picture(p),
                    Err(e) => Body::Error(e),
                };
            }
            v
        }
        _ => Viewer::of_lines(&what.path, what.size, Vec::new(), lang),
    }
}

fn folder(path: &Path, hidden: bool, lang: Lang) -> Viewer {
    let mut entries: Vec<Entry> = match list_dir(path, hidden) {
        Ok(e) => e,
        Err(e) => {
            let mut v = Viewer::of_lines(path, 0, Vec::new(), lang);
            v.body = Body::Error(e.to_string());
            return v;
        }
    };
    entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
    let dirs = entries.iter().filter(|e| e.dir).count();
    let size = entries.iter().filter(|e| !e.dir).map(|e| e.size).sum();
    let mut lines = vec![
        format!(
            "{}: {dirs} · {}: {}",
            tr(lang, Msg::Folders),
            tr(lang, Msg::Files),
            entries.len() - dirs
        ),
        String::new(),
    ];
    let more = entries.len().saturating_sub(MAX_NAMES);
    lines.extend(entries.into_iter().take(MAX_NAMES).map(|e| {
        let end = if e.dir { "/" } else { "" };
        format!("{}{end}", e.name)
    }));
    if more > 0 {
        lines.push(tr(lang, Msg::AndMore).replace("{n}", &more.to_string()));
    }
    Viewer::of_lines(path, size, lines, lang)
}
