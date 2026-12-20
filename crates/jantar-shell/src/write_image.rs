//! Writing a disk image to a USB stick, the shell's side: which stick (asked when there
//! are several), a question before anything is overwritten, then one notification with a
//! progress bar (Cancel while writing, Skip the check while reading back) and one with
//! the result. The copying itself runs in the disks thread's helper (`disks::flash`).
//!
//! The image comes from the disks popup's "Write image…" (a file chooser) or from the
//! `write-image PATH` command (the file manager's "Write to USB stick…").

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::disks::{Cmd, human_size};
use crate::flash::{Flags, Outcome, Progress, Refused, Stage};
use crate::notifications::{self, Note};
use crate::tr::{self, Msg};

use super::Shell;

/// The notification about writing an image (one at a time: a question, the progress,
/// the result).
pub(super) const FLASH_NOTE: u32 = u32::MAX - 8;
const PICK: &str = "drive:";
const WRITE: &str = "write";
const CANCEL: &str = "cancel";
const SKIP: &str = "skip";
const EJECT: &str = "eject";
/// Sticks offered as buttons when there are several (more do not fit in the note).
const MAX_CHOICES: usize = 3;

/// A stick an image can go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    drive: String,
    name: String,
    size: u64,
}

#[derive(Debug)]
enum State {
    /// Asked which stick.
    Choosing(Vec<Target>),
    /// Asked whether to overwrite it.
    Confirming(Target),
    Running {
        target: Target,
        flags: Arc<Flags>,
        progress: Progress,
        /// Its notification was closed: the popup still shows how far it got.
        hidden: bool,
    },
    /// Written (the note offers Eject).
    Done(Target),
}

#[derive(Debug)]
pub(super) struct Job {
    image: PathBuf,
    size: u64,
    state: State,
}

impl Job {
    fn name(&self) -> String {
        self.image
            .file_name()
            .unwrap_or(self.image.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

impl Shell {
    fn flash_note(&mut self, summary: String, body: String, icon: &str, actions: Vec<(String, String)>) {
        self.flash_note_with(summary, body, icon, actions, None);
    }

    fn flash_note_with(
        &mut self,
        summary: String,
        body: String,
        icon: &str,
        actions: Vec<(String, String)>,
        progress: Option<u8>,
    ) {
        let asking = !actions.is_empty();
        self.notification(notifications::Event::Show(Note {
            id: FLASH_NOTE,
            app: "Jantar".into(),
            summary,
            body,
            icon: Some(icon.into()),
            image: None,
            actions,
            // Questions and the progress stay until answered or done.
            timeout: if asking || progress.is_some() {
                Some(None)
            } else {
                None
            },
            // Asked for by the user: shown in "do not disturb" too.
            critical: true,
            transient: progress.is_some() || asking,
            progress,
        }));
    }

    fn t(&self, m: Msg) -> String {
        tr::tr(self.lang, m).to_string()
    }

    /// Start writing `path`: check it, then ask which stick or whether to overwrite it.
    /// Err: why not (also shown in a notification).
    pub(super) fn flash_start(&mut self, path: PathBuf) -> Result<(), String> {
        if matches!(self.flash.as_ref().map(|j| &j.state), Some(State::Running { .. })) {
            let why = self.t(Msg::FlashBusy);
            self.flash_note(why.clone(), String::new(), "dialog-information", Vec::new());
            return Err(why);
        }
        let size = match crate::flash::check_image(&path) {
            Ok(size) => size,
            Err(refused) => {
                let (summary, body) = match &refused {
                    Refused::Kind => (Msg::FlashNotImage, self.t(Msg::FlashNotImageBody)),
                    Refused::Empty => (Msg::FlashFailed, self.t(Msg::FlashEmpty)),
                    Refused::Unreadable(e) => (Msg::FlashFailed, e.clone()),
                    Refused::NotHybrid => (Msg::FlashNotHybrid, self.t(Msg::FlashNotHybridBody)),
                };
                let summary = self.t(summary);
                log::info!("image {}: not written ({refused:?})", path.display());
                self.flash_note(summary.clone(), body, "dialog-warning", Vec::new());
                return Err(summary);
            }
        };
        // One entry per drive (its file systems are rows of the popup).
        let mut sticks: Vec<Target> = Vec::new();
        for d in self.shared.disks.borrow().iter() {
            if !sticks.iter().any(|t| t.drive == d.drive) {
                sticks.push(Target {
                    drive: d.drive.clone(),
                    name: d.name.clone(),
                    size: d.drive_size,
                });
            }
        }
        let job = Job {
            image: path,
            size,
            state: State::Choosing(Vec::new()),
        };
        let image = format!("{} ({})", job.name(), human_size(size));
        if sticks.is_empty() || self.disks.is_none() {
            let summary = self.t(Msg::FlashNoStick);
            let body = format!("{image}\n{}", self.t(Msg::FlashNoStickBody));
            self.flash_note(summary.clone(), body, "drive-removable-media", Vec::new());
            return Err(summary);
        }
        // A size of 0: UDisks did not say; the write itself fails if it does not fit.
        sticks.retain(|t| t.size == 0 || t.size >= size);
        if sticks.is_empty() {
            let summary = self.t(Msg::FlashTooBig);
            self.flash_note(summary.clone(), image, "dialog-warning", Vec::new());
            return Err(summary);
        }
        log::info!(
            "image {} ({size} bytes): {} stick(s) it fits on",
            job.image.display(),
            sticks.len()
        );
        self.flash = Some(job);
        if let [one] = sticks.as_slice() {
            let one = one.clone();
            self.flash_confirm(one);
        } else {
            sticks.truncate(MAX_CHOICES);
            let mut actions = vec![(CANCEL.into(), self.t(Msg::Cancel))];
            actions.extend((sticks.iter().enumerate()).map(|(i, t)| {
                (
                    format!("{PICK}{i}"),
                    format!("{} ({})", t.name, human_size(t.size)),
                )
            }));
            self.flash_note(self.t(Msg::FlashPick), image, "drive-removable-media", actions);
            if let Some(job) = self.flash.as_mut() {
                job.state = State::Choosing(sticks);
            }
        }
        Ok(())
    }

    fn flash_confirm(&mut self, target: Target) {
        let Some(job) = self.flash.as_mut() else { return };
        let body = format!(
            "{} ({}) → {} ({})\n{}",
            job.name(),
            human_size(job.size),
            target.name,
            human_size(target.size),
            tr::tr(self.lang, Msg::FlashWarning)
        );
        job.state = State::Confirming(target);
        let actions = vec![
            (CANCEL.into(), self.t(Msg::Cancel)),
            (WRITE.into(), self.t(Msg::FlashWrite)),
        ];
        self.flash_note(self.t(Msg::FlashConfirm), body, "dialog-warning", actions);
    }

    /// A button of the note.
    pub(super) fn flash_action(&mut self, key: &str) {
        let Some(job) = self.flash.as_mut() else { return };
        match (&mut job.state, key) {
            (State::Choosing(sticks), k) if k.starts_with(PICK) => {
                let picked = k[PICK.len()..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| sticks.get(i).cloned());
                match picked {
                    Some(t) => self.flash_confirm(t),
                    None => self.flash = None,
                }
            }
            (State::Confirming(target), WRITE) => {
                let target = target.clone();
                let flags = Arc::new(Flags::default());
                let Some(control) = self.disks.as_ref() else {
                    self.flash = None;
                    return;
                };
                log::info!("image {} → {}: writing", job.image.display(), target.drive);
                control.send(Cmd::Write {
                    drive: target.drive.clone(),
                    image: job.image.clone(),
                    flags: flags.clone(),
                });
                let progress = Progress {
                    stage: Stage::Writing,
                    done: 0,
                    total: job.size,
                };
                job.state = State::Running {
                    target,
                    flags,
                    progress,
                    hidden: false,
                };
                self.flash_show_progress();
            }
            (State::Running { flags, hidden, .. }, CANCEL) => {
                flags.cancel.store(true, Ordering::Relaxed);
                *hidden = false;
            }
            (State::Running { flags, progress, .. }, SKIP) => {
                flags.skip_check.store(true, Ordering::Relaxed);
                progress.done = progress.total;
            }
            (State::Done(target), EJECT) => {
                if let Some(control) = self.disks.as_ref() {
                    control.send(Cmd::Eject(target.drive.clone()));
                }
                self.flash = None;
            }
            (State::Running { .. }, _) => {}
            _ => self.flash = None,
        }
    }

    /// × on the note: a question is answered "no"; the progress only goes out of sight.
    pub(super) fn flash_closed(&mut self) {
        match self.flash.as_mut().map(|j| &mut j.state) {
            Some(State::Running { hidden, .. }) => *hidden = true,
            Some(_) => self.flash = None,
            None => {}
        }
    }

    fn flash_show_progress(&mut self) {
        let Some(job) = self.flash.as_ref() else { return };
        let State::Running {
            target,
            progress,
            hidden,
            ..
        } = &job.state
        else {
            return;
        };
        let p = *progress;
        // The popup's rows of that stick follow it, even with the note closed.
        let flash = Some((target.drive.clone(), p));
        if let Some(menu) = self.menu.as_mut() {
            menu.disks(&self.globals, &mut self.text, &self.config.theme, |d| {
                (d.set_flash(flash), ())
            });
        }
        if *hidden {
            return;
        }
        let body = format!(
            "{} → {}\n{} / {}",
            job.name(),
            target.name,
            human_size(p.done),
            human_size(p.total)
        );
        let (summary, actions) = match p.stage {
            Stage::Writing => (Msg::FlashWriting, vec![(CANCEL.to_string(), self.t(Msg::Cancel))]),
            Stage::Checking => (
                Msg::FlashChecking,
                vec![
                    (CANCEL.to_string(), self.t(Msg::Cancel)),
                    (SKIP.to_string(), self.t(Msg::FlashSkip)),
                ],
            ),
        };
        self.flash_note_with(
            self.t(summary),
            body,
            "drive-removable-media",
            actions,
            Some(p.percent()),
        );
    }

    /// The image being written now: to which drive, how far.
    pub(super) fn flash_now(&self) -> Option<(String, Progress)> {
        match &self.flash.as_ref()?.state {
            State::Running { target, progress, .. } => Some((target.drive.clone(), *progress)),
            _ => None,
        }
    }

    /// How far the copy got.
    pub(super) fn flash_progress(&mut self, p: Progress) {
        if let Some(State::Running { progress, .. }) = self.flash.as_mut().map(|j| &mut j.state) {
            *progress = p;
            self.flash_show_progress();
        }
    }

    /// The copy ended.
    pub(super) fn flash_finished(&mut self, result: Result<Outcome, String>) {
        let Some(job) = self.flash.take() else { return };
        let State::Running { target, .. } = job.state else {
            return;
        };
        if let Some(menu) = self.menu.as_mut() {
            menu.disks(&self.globals, &mut self.text, &self.config.theme, |d| {
                (d.set_flash(None), ())
            });
        }
        match result {
            Ok(Outcome::Done { checked }) => {
                log::info!(
                    "image {} → {}: done (checked: {checked})",
                    job.image.display(),
                    target.drive
                );
                let body = format!(
                    "{}\n{}",
                    target.name,
                    self.t(if checked {
                        Msg::FlashChecked
                    } else {
                        Msg::FlashUnchecked
                    })
                );
                let actions = vec![(EJECT.into(), self.t(Msg::DiskEject))];
                self.flash_note(self.t(Msg::FlashDone), body, "drive-removable-media", actions);
                self.flash = Some(Job {
                    state: State::Done(target),
                    ..job
                });
            }
            Ok(Outcome::Cancelled) => {
                log::info!("image {} → {}: cancelled", job.image.display(), target.drive);
                let body = self.t(Msg::FlashCancelledBody);
                self.flash_note(self.t(Msg::FlashCancelled), body, "dialog-warning", Vec::new());
            }
            Err(e) => {
                log::warn!("image {} → {}: {e}", job.image.display(), target.drive);
                self.flash_note(self.t(Msg::FlashFailed), e, "dialog-error", Vec::new());
            }
        }
    }

    /// "Write image…" in the popup: a file chooser (the portal) in a thread; the file
    /// chosen comes back through `flash_pick_tx`.
    pub(super) fn flash_choose(&mut self) {
        let tx = self.flash_pick_tx.clone();
        let kind = jantar_xdg::portal::Kind::Files {
            name: self.t(Msg::FlashImages),
            extensions: &crate::flash::EXTENSIONS,
        };
        let title = self.t(Msg::FlashChoose);
        let folder = jantar_config::download_dir().filter(|d| d.is_dir());
        let spawned = std::thread::Builder::new()
            .name("jantar-choose".into())
            .spawn(move || {
                let _ = tx.send(zbus::block_on(jantar_xdg::portal::choose(kind, title, folder)));
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the file chooser: {e}");
        }
    }

    /// The file chooser answered.
    pub(super) fn flash_picked(&mut self, picked: Result<Option<PathBuf>, String>) {
        match picked {
            Ok(Some(path)) => {
                let _ = self.flash_start(path);
            }
            Ok(None) => log::debug!("no image chosen"),
            Err(e) => {
                log::warn!("file chooser: {e}");
                self.flash_note(self.t(Msg::FlashFailed), e, "dialog-error", Vec::new());
            }
        }
    }
}
