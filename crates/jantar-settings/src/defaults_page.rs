//! The "Default applications" page: the browser, mail, files, text, images, music, video
//! and PDF programs, kept in `~/.config/mimeapps.list` (the freedesktop standard, read by
//! every desktop and by xdg-open), not in jantar.toml.

use iced::widget::{column, pick_list, row, rule, text};
use iced::{Element, Task};
use jantar_config::Lang;
use jantar_xdg::apps::{self, App};
use jantar_xdg::defaults;

use crate::tr::{Msg, tr};

/// A kind of program and the types it opens; the first type tells the current default.
struct Role {
    label: Msg,
    mimes: &'static [&'static str],
}

const ROLES: [Role; 8] = [
    Role {
        label: Msg::DefBrowser,
        mimes: &[
            "x-scheme-handler/http",
            "x-scheme-handler/https",
            "text/html",
            "application/xhtml+xml",
        ],
    },
    Role {
        label: Msg::DefMail,
        mimes: &["x-scheme-handler/mailto"],
    },
    Role {
        label: Msg::DefFiles,
        mimes: &["inode/directory"],
    },
    Role {
        label: Msg::DefText,
        mimes: &["text/plain"],
    },
    Role {
        label: Msg::DefImages,
        mimes: &[
            "image/jpeg",
            "image/png",
            "image/gif",
            "image/webp",
            "image/bmp",
            "image/tiff",
            "image/svg+xml",
        ],
    },
    Role {
        label: Msg::DefMusic,
        mimes: &[
            "audio/mpeg",
            "audio/ogg",
            "audio/x-vorbis+ogg",
            "audio/flac",
            "audio/x-flac",
            "audio/x-opus+ogg",
            "audio/mp4",
            "audio/aac",
            "audio/wav",
            "audio/x-wav",
        ],
    },
    Role {
        label: Msg::DefVideo,
        mimes: &[
            "video/mp4",
            "video/x-matroska",
            "video/webm",
            "video/mpeg",
            "video/ogg",
            "video/quicktime",
            "video/x-msvideo",
        ],
    },
    Role {
        label: Msg::DefPdf,
        mimes: &["application/pdf"],
    },
];

/// A program in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    id: String,
    name: String,
    /// The role's types this program says it opens.
    opens: Vec<&'static str>,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Debug, Clone)]
pub struct Slot {
    choices: Vec<Choice>,
    current: Option<Choice>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Vec<Slot>),
    Pick(usize, Choice),
}

#[derive(Default)]
pub struct DefaultsPage {
    slots: Option<Vec<Slot>>,
    loading: bool,
    error: Option<String>,
}

fn load(lang: String) -> Vec<Slot> {
    let all = apps::scan(&lang);
    let dirs = apps::dirs();
    let installed = |id: &str| all.iter().any(|a| a.id == id) || dirs.iter().any(|d| d.join(id).is_file());
    ROLES
        .iter()
        .map(|role| {
            let choices = candidates(&all, role.mimes);
            let current = defaults::default_for(role.mimes[0], installed).map(|id| {
                choices
                    .iter()
                    .find(|c| c.id == id)
                    .cloned()
                    .unwrap_or_else(|| Choice {
                        name: id.trim_end_matches(".desktop").to_string(),
                        id,
                        opens: Vec::new(),
                    })
            });
            Slot { choices, current }
        })
        .collect()
}

/// The programs that open at least one of `mimes`, by name.
fn candidates(all: &[App], mimes: &'static [&'static str]) -> Vec<Choice> {
    all.iter()
        .filter_map(|app| {
            let opens: Vec<&'static str> = mimes
                .iter()
                .copied()
                .filter(|m| app.entry.mime_types.iter().any(|t| t == m))
                .collect();
            (!opens.is_empty()).then(|| Choice {
                id: app.id.clone(),
                name: app.entry.name.clone(),
                opens,
            })
        })
        .collect()
}

impl DefaultsPage {
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        if self.loading {
            return Task::none();
        }
        self.loading = true;
        let lang = std::env::var("LANG").unwrap_or_default();
        Task::perform(async move { load(lang) }, Message::Loaded)
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Loaded(slots) => {
                self.loading = false;
                self.slots = Some(slots);
            }
            Message::Pick(i, choice) => {
                let Some(role) = ROLES.get(i) else { return };
                // Only the types the program opens; the role's main one always.
                let mut mimes = choice.opens.clone();
                if !mimes.contains(&role.mimes[0]) {
                    mimes.insert(0, role.mimes[0]);
                }
                match defaults::set_default(&mimes, &choice.id) {
                    Ok(()) => {
                        self.error = None;
                        if let Some(slot) = self.slots.as_mut().and_then(|s| s.get_mut(i)) {
                            slot.current = Some(choice);
                        }
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let mut page = column![text(t(Msg::DefaultApps)).size(22), rule::horizontal(1)].spacing(16);
        let Some(slots) = &self.slots else {
            return page.push(text(t(Msg::Loading))).into();
        };
        for (i, (role, slot)) in ROLES.iter().zip(slots).enumerate() {
            let list: Element<'_, Message> = if slot.choices.is_empty() && slot.current.is_none() {
                text(t(Msg::DefNone)).style(text::secondary).into()
            } else {
                let mut choices = slot.choices.clone();
                if let Some(c) = slot.current.as_ref().filter(|c| !choices.contains(c)) {
                    choices.insert(0, c.clone());
                }
                pick_list(choices, slot.current.clone(), move |c| Message::Pick(i, c))
                    .placeholder(t(Msg::DefUnset))
                    .width(320)
                    .into()
            };
            page = page.push(
                row![text(t(role.label)).width(170), list]
                    .spacing(12)
                    .align_y(iced::Center),
            );
        }
        if let Some(e) = &self.error {
            page = page.push(text(e.clone()).style(text::danger));
        }
        page.push(text(t(Msg::DefHelp)).size(12).style(text::secondary))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_say_what_they_open() {
        let dir = std::env::temp_dir().join(format!("jantar-defaults-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for (id, mimes) in [
            ("player.desktop", "audio/mpeg;video/mp4;"),
            ("viewer.desktop", "image/png;"),
            ("editor.desktop", ""),
        ] {
            let text = format!("[Desktop Entry]\nType=Application\nName={id}\nExec=true\nMimeType={mimes}\n");
            std::fs::write(dir.join(id), text).expect("write");
        }
        let all = apps::scan_dirs(std::slice::from_ref(&dir), "C", &[]);
        let music = candidates(&all, ROLES[5].mimes);
        assert_eq!(music.len(), 1);
        assert_eq!(music[0].opens, ["audio/mpeg"]);
        assert_eq!(candidates(&all, ROLES[4].mimes)[0].id, "viewer.desktop");
        assert!(candidates(&all, ROLES[7].mimes).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
