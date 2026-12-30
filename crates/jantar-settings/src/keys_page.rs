//! The "Keyboard shortcuts" page: the keys of `[keys]`, the quake terminal's key
//! (`[term.quake] key`), the desktops' keys (`[desktops] keys`) and the user's own keys
//! that run a command (`[[keys.custom]]`).
//!
//! A shortcut is changed by clicking it and pressing the new keys (Esc cancels). Two
//! shortcuts with the same keys are marked: labwc keeps only one of them. The shell writes
//! labwc's configuration again at once.

use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::{button, column, container, pick_list, radio, row, rule, text, text_input};
use iced::{Element, Length as ILength};
use jantar_config::edit::ConfigDoc;
use jantar_config::{Config, CustomKey, DesktopKeys, KeyCombo, Lang, ScreenshotEditor, default_key};

use crate::tr::{Msg, tr};

/// The default key of the quake terminal (`[term.quake] key`).
const QUAKE_DEFAULT: &str = "F12";

/// The width of the keys column (the key, "Default" and "Turn off"), so the keys line up.
const KEYS_WIDTH: f32 = 290.0;

/// What a key is recorded for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Action(&'static str),
    Quake,
    Custom(usize),
}

#[derive(Debug, Clone)]
pub enum Message {
    Record(Target),
    /// A key pressed while recording.
    Pressed(Key, Modifiers),
    Clear(Target),
    Reset(Target),
    DesktopKeys(DesktopKeys),
    CustomName(usize, String),
    CustomCommand(usize, String),
    /// An action or a program chosen from the list for an own shortcut.
    CustomPick(usize, Pick),
    AddCustom,
    RemoveCustom(usize),
    /// What Shift+Print opens (`[screenshot] editor`), and the program for "command".
    ShotEditor(ScreenshotEditor),
    ShotCommand(String),
}

/// A change of `jantar.toml`.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// `[keys] <id>` (`""` = no key).
    Action(&'static str, String),
    /// `[keys] <id>` removed: its default again.
    ActionDefault(&'static str),
    Quake(String),
    QuakeDefault,
    DesktopKeys(DesktopKeys),
    Custom(Vec<CustomKey>),
    ShotEditor(ScreenshotEditor),
    ShotCommand(String),
}

impl Edit {
    pub fn apply(self, d: &mut ConfigDoc) {
        match self {
            Edit::Action(id, key) => d.set(&["keys", id], key),
            Edit::ActionDefault(id) => d.remove(&["keys", id]),
            Edit::Quake(key) => d.set(&["term", "quake", "key"], key),
            Edit::QuakeDefault => d.remove(&["term", "quake", "key"]),
            Edit::DesktopKeys(keys) => d.set(
                &["desktops", "keys"],
                match keys {
                    DesktopKeys::Ctrl => "ctrl",
                    DesktopKeys::Super => "super",
                    DesktopKeys::Off => "off",
                },
            ),
            Edit::Custom(list) => d.set_custom_keys(&list),
            Edit::ShotEditor(editor) => d.set(
                &["screenshot", "editor"],
                match editor {
                    ScreenshotEditor::Builtin => "builtin",
                    ScreenshotEditor::None => "none",
                    ScreenshotEditor::Command => "command",
                },
            ),
            Edit::ShotCommand(command) => d.set(&["screenshot", "command"], command),
        }
    }
}

/// A row of the user's own shortcuts as edited: saved once it has a key and a command.
#[derive(Debug, Clone, Default, PartialEq)]
struct Draft {
    name: String,
    command: String,
    key: Option<String>,
}

/// Something an own shortcut can do, from the list: Jantar's actions, then the installed
/// programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    label: String,
    pub command: String,
}

impl std::fmt::Display for Pick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// Jantar's own actions for an own shortcut: the command and its name.
const JANTAR_ACTIONS: &[(&str, Msg)] = &[
    ("jantar-shell msg run", Msg::KeyRun),
    ("jantar-term --tab", Msg::PickTermTab),
    ("jantar-settings", Msg::PickSettings),
    ("jantar-shell msg edit-panel", Msg::PickEditPanel),
    ("jantar-shell msg wallpaper-next", Msg::PickWallNext),
    ("jantar-shell msg wallpaper-prev", Msg::PickWallPrev),
    ("jantar-shell msg lock", Msg::KeyLock),
    ("jantar-shell msg sleep", Msg::PickSleep),
];

#[derive(Default)]
pub struct KeysPage {
    /// The shortcut waiting for its new keys.
    recording: Option<Target>,
    /// The user's own shortcuts, complete or not (taken from the configuration when the
    /// page opens).
    custom: Vec<Draft>,
    /// The choices for own shortcuts (read when the page opens first).
    picks: Vec<Pick>,
}

impl KeysPage {
    /// The page is opened: its own shortcuts as saved.
    pub fn load(&mut self, config: &Config, lang: Lang) {
        self.recording = None;
        if self.picks.is_empty() {
            self.picks = picks(lang);
        }
        self.custom = config
            .keys
            .custom
            .iter()
            .map(|c| Draft {
                name: c.name.clone(),
                command: c.command.clone(),
                key: Some(c.key.as_str().to_owned()),
            })
            .collect();
    }

    /// Keys are being recorded (the window then listens to the keyboard).
    pub fn recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn update(&mut self, message: Message, config: &Config) -> Option<Edit> {
        match message {
            Message::Record(target) => {
                self.recording = (self.recording != Some(target)).then_some(target);
                None
            }
            Message::Pressed(key, mods) => {
                let target = self.recording?;
                if matches!(key, Key::Named(Named::Escape)) && mods.is_empty() {
                    self.recording = None;
                    return None;
                }
                // A modifier alone: wait for the key it goes with.
                let combo = combo(&key, mods)?;
                self.recording = None;
                self.set(target, Some(combo), config)
            }
            Message::Clear(target) => {
                self.recording = None;
                self.set(target, None, config)
            }
            Message::Reset(target) => {
                self.recording = None;
                match target {
                    Target::Action(id) => Some(Edit::ActionDefault(id)),
                    Target::Quake => Some(Edit::QuakeDefault),
                    Target::Custom(_) => None,
                }
            }
            Message::DesktopKeys(keys) => Some(Edit::DesktopKeys(keys)),
            Message::CustomName(i, name) => {
                self.custom.get_mut(i)?.name = name.chars().filter(|c| !c.is_control()).collect();
                self.save_custom(config)
            }
            Message::CustomCommand(i, command) => {
                self.custom.get_mut(i)?.command = command.chars().filter(|c| !c.is_control()).collect();
                self.save_custom(config)
            }
            Message::CustomPick(i, pick) => {
                let draft = self.custom.get_mut(i)?;
                if draft.name.trim().is_empty() || self.picks.iter().any(|p| p.label == draft.name) {
                    draft.name = pick.label;
                }
                draft.command = pick.command;
                self.save_custom(config)
            }
            Message::AddCustom => {
                self.custom.push(Draft::default());
                None
            }
            Message::RemoveCustom(i) => {
                if i < self.custom.len() {
                    self.custom.remove(i);
                }
                self.recording = None;
                self.save_custom(config)
            }
            Message::ShotEditor(editor) => Some(Edit::ShotEditor(editor)),
            Message::ShotCommand(command) => Some(Edit::ShotCommand(
                command.chars().filter(|c| !c.is_control()).collect(),
            )),
        }
    }

    /// The edit giving `target` the key `combo` (None: no key).
    fn set(&mut self, target: Target, combo: Option<String>, config: &Config) -> Option<Edit> {
        match target {
            Target::Action(id) => Some(Edit::Action(id, combo.unwrap_or_default())),
            // The quake terminal always has a key.
            Target::Quake => combo.map(Edit::Quake),
            Target::Custom(i) => {
                self.custom.get_mut(i)?.key = combo;
                self.save_custom(config)
            }
        }
    }

    /// The complete rows of the user's own shortcuts.
    fn complete(&self) -> Vec<CustomKey> {
        self.custom
            .iter()
            .filter_map(|d| {
                let key = KeyCombo::try_from(d.key.clone()?).ok()?;
                let command = d.command.trim();
                (!command.is_empty()).then(|| CustomKey {
                    key,
                    command: command.to_owned(),
                    name: d.name.trim().to_owned(),
                })
            })
            .collect()
    }

    /// The edit saving the complete rows, when they differ from the file.
    fn save_custom(&self, config: &Config) -> Option<Edit> {
        let list = self.complete();
        (list != config.keys.custom).then_some(Edit::Custom(list))
    }

    pub fn view<'a>(&'a self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let bound = bound_keys(config, &self.custom, lang);
        // The other shortcut with the same keys, if any.
        let clash = |target: Target, key: &str| -> Option<String> {
            let norm = KeyCombo::try_from(key.to_owned()).ok()?.normalized();
            bound
                .iter()
                .find(|(other, n, _)| *other != Some(target) && *n == norm)
                .map(|(_, _, label)| label.clone())
        };
        let key_row = |target: Target, label: String, key: Option<&str>, default: Option<&str>| {
            let recording = self.recording == Some(target);
            let shown = if recording {
                t(Msg::KeyPress).to_owned()
            } else {
                key.map_or_else(|| t(Msg::KeyNone).to_owned(), readable)
            };
            let mut keys = row![
                button(text(shown).size(13))
                    .width(150)
                    .style(if recording {
                        button::primary
                    } else {
                        button::secondary
                    })
                    .on_press(Message::Record(target)),
            ]
            .spacing(6)
            .align_y(iced::Center);
            if default.is_some() && key != default {
                keys = keys.push(
                    button(text(t(Msg::KeyDefault)).size(12))
                        .style(button::text)
                        .on_press(Message::Reset(target)),
                );
            }
            if key.is_some() && target != Target::Quake {
                keys = keys.push(
                    button(text(t(Msg::KeyOff)).size(12))
                        .style(button::text)
                        .on_press(Message::Clear(target)),
                );
            }
            let mut line = column![
                row![
                    text(label).width(ILength::Fill),
                    container(keys).width(KEYS_WIDTH)
                ]
                .spacing(12)
                .align_y(iced::Center)
            ];
            if let Some(other) = key.and_then(|k| clash(target, k)) {
                line = line.push(
                    text(t(Msg::KeyClash).replace("{}", &other))
                        .size(12)
                        .style(text::danger),
                );
            }
            Element::from(line.spacing(2))
        };
        let action = |id: &'static str| {
            key_row(
                Target::Action(id),
                action_label(id, lang).to_owned(),
                config.keys.get(id).map(KeyCombo::as_str),
                default_key(id),
            )
        };

        let apps = column![
            action("terminal"),
            key_row(
                Target::Quake,
                t(Msg::Quake).to_owned(),
                Some(config.term.quake.key.as_str()),
                Some(QUAKE_DEFAULT),
            ),
            action("menu"),
            action("run"),
            action("files"),
            action("lock"),
            action("reload"),
            action("screenshot"),
            action("screenshot-area"),
        ]
        .spacing(8);
        let editor = config.screenshot.editor;
        let mut shot = column![
            text(t(Msg::ShotEditor)),
            radio(
                t(Msg::ShotBuiltin),
                ScreenshotEditor::Builtin,
                Some(editor),
                Message::ShotEditor
            ),
            radio(
                t(Msg::ShotNone),
                ScreenshotEditor::None,
                Some(editor),
                Message::ShotEditor
            ),
            radio(
                t(Msg::ShotCommand),
                ScreenshotEditor::Command,
                Some(editor),
                Message::ShotEditor
            ),
        ]
        .spacing(8);
        if editor == ScreenshotEditor::Command {
            shot = shot.push(
                text_input("flameshot gui", &config.screenshot.command)
                    .on_input(Message::ShotCommand)
                    .size(13)
                    .width(ILength::Fill),
            );
        }
        let shot = shot.push(text(t(Msg::ShotHelp)).size(12).style(text::secondary));
        let windows = column(
            [
                "next-window",
                "previous-window",
                "close",
                "maximize",
                "window-menu",
                "snap-left",
                "snap-right",
                "snap-up",
                "snap-down",
                "third-left",
                "third-center",
                "third-right",
                "two-thirds-left",
                "two-thirds-right",
            ]
            .into_iter()
            .map(action),
        )
        .spacing(8);
        let access = column(
            ["magnifier", "zoom-in", "zoom-out", "speech", "speak-status"]
                .into_iter()
                .map(action),
        )
        .spacing(8);
        let d = config.desktops.keys;
        let desktops = column![
            radio(t(Msg::KeysCtrl), DesktopKeys::Ctrl, Some(d), Message::DesktopKeys),
            radio(
                t(Msg::KeysSuper),
                DesktopKeys::Super,
                Some(d),
                Message::DesktopKeys
            ),
            radio(t(Msg::KeysOff), DesktopKeys::Off, Some(d), Message::DesktopKeys),
            text(t(Msg::KeyDesktopsHelp)).size(12).style(text::secondary),
        ]
        .spacing(8);
        let own = column(self.custom.iter().enumerate().map(|(i, c)| {
            let target = Target::Custom(i);
            let recording = self.recording == Some(target);
            let shown = if recording {
                t(Msg::KeyPress).to_owned()
            } else {
                c.key
                    .as_deref()
                    .map_or_else(|| t(Msg::KeyChoose).to_owned(), readable)
            };
            let chosen = self.picks.iter().find(|p| p.command == c.command.trim()).cloned();
            let label = |m: Msg| text(t(m)).size(12).style(text::secondary).width(110);
            let mut line = column![
                row![
                    text_input(t(Msg::KeyName), &c.name)
                        .on_input(move |s| Message::CustomName(i, s))
                        .width(ILength::Fill),
                    button(text(shown).size(13))
                        .width(150)
                        .style(if recording {
                            button::primary
                        } else {
                            button::secondary
                        })
                        .on_press(Message::Record(target)),
                    button(text(t(Msg::Remove)).size(12))
                        .style(button::text)
                        .on_press(Message::RemoveCustom(i)),
                ]
                .spacing(6)
                .align_y(iced::Center),
                row![
                    label(Msg::KeyDoes),
                    pick_list(self.picks.as_slice(), chosen, move |p| Message::CustomPick(i, p))
                        .placeholder(t(Msg::KeyPick))
                        .text_size(13)
                        .width(ILength::Fill),
                ]
                .spacing(6)
                .align_y(iced::Center),
                row![
                    label(Msg::KeyCommand),
                    text_input("", &c.command)
                        .on_input(move |s| Message::CustomCommand(i, s))
                        .size(13)
                        .width(ILength::Fill),
                ]
                .spacing(6)
                .align_y(iced::Center),
            ]
            .spacing(4);
            if c.key.is_none() || c.command.trim().is_empty() {
                line = line.push(text(t(Msg::KeyIncomplete)).size(12).style(text::secondary));
            } else if let Some(other) = c.key.as_deref().and_then(|k| clash(target, k)) {
                line = line.push(
                    text(t(Msg::KeyClash).replace("{}", &other))
                        .size(12)
                        .style(text::danger),
                );
            }
            line.into()
        }))
        .spacing(8);

        column![
            text(t(Msg::Shortcuts)).size(22),
            rule::horizontal(1),
            text(t(Msg::KeysHelp)).size(12).style(text::secondary),
            text(t(Msg::KeyApps)).size(18),
            apps,
            shot,
            text(t(Msg::KeyWindows)).size(18),
            windows,
            text(t(Msg::Access)).size(18),
            access,
            text(t(Msg::WDesktops)).size(18),
            desktops,
            text(t(Msg::KeyOwn)).size(18),
            own,
            row![
                button(text(t(Msg::KeyAdd)))
                    .style(button::secondary)
                    .on_press(Message::AddCustom)
            ],
            text(t(Msg::KeyOwnHelp)).size(12).style(text::secondary),
        ]
        .spacing(16)
        .into()
    }
}

/// Jantar's actions, then the installed programs.
fn picks(lang: Lang) -> Vec<Pick> {
    let actions = JANTAR_ACTIONS.iter().map(|(command, msg)| Pick {
        label: format!("Jantar: {}", tr(lang, *msg)),
        command: (*command).to_owned(),
    });
    actions.chain(programs()).collect()
}

/// The installed programs with the command that starts them.
pub fn programs() -> Vec<Pick> {
    let mut out = Vec::new();
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default();
    for app in jantar_xdg::apps::scan(&locale) {
        let Some(cmd) = app.command() else { continue };
        let Some(cmd) = jantar_xdg::terminal::command_for(cmd, app.entry.terminal) else {
            continue;
        };
        out.push(Pick {
            label: app.entry.name.clone(),
            command: join_command(&cmd),
        });
    }
    out
}

/// A command line labwc splits back into these words (double quotes where needed).
fn join_command(args: &[String]) -> String {
    let word = |a: &String| {
        if !a.is_empty() && !a.contains(|c: char| c.is_whitespace() || "\"'\\$`".contains(c)) {
            return a.clone();
        }
        let mut q = String::from('"');
        for c in a.chars() {
            if "\"\\$`".contains(c) {
                q.push('\\');
            }
            q.push(c);
        }
        q.push('"');
        q
    };
    args.iter().map(word).collect::<Vec<_>>().join(" ")
}

/// Every bound key: its row, the key normalized, and the row's name.
fn bound_keys(config: &Config, custom: &[Draft], lang: Lang) -> Vec<(Option<Target>, String, String)> {
    let mut out = Vec::new();
    for (id, key) in config.keys.actions() {
        if let Some(key) = key {
            out.push((
                Some(Target::Action(id)),
                key.normalized(),
                action_label(id, lang).to_owned(),
            ));
        }
    }
    out.push((
        Some(Target::Quake),
        config.term.quake.key.normalized(),
        tr(lang, Msg::Quake).to_owned(),
    ));
    for (i, c) in custom.iter().enumerate() {
        if let Some(key) = c.key.clone().and_then(|k| KeyCombo::try_from(k).ok()) {
            let name = if c.name.trim().is_empty() {
                &c.command
            } else {
                &c.name
            };
            out.push((Some(Target::Custom(i)), key.normalized(), name.trim().to_owned()));
        }
    }
    let d = &config.desktops;
    let count = d.count.get();
    let desktops = tr(lang, Msg::WDesktops).to_owned();
    let mut desktop_keys: Vec<String> = match d.keys {
        DesktopKeys::Off => Vec::new(),
        DesktopKeys::Ctrl => (1..=count.min(12))
            .flat_map(|n| [format!("C-F{n}"), format!("C-S-F{n}")])
            .collect(),
        DesktopKeys::Super => (1..=count.min(10))
            .flat_map(|n| [format!("W-{}", n % 10), format!("W-S-{}", n % 10)])
            .collect(),
    };
    if count >= 2 && d.keys != DesktopKeys::Off {
        desktop_keys.extend(["C-A-Left", "C-A-Right", "C-A-S-Left", "C-A-S-Right"].map(String::from));
    }
    for key in desktop_keys {
        if let Ok(key) = KeyCombo::try_from(key) {
            out.push((None, key.normalized(), desktops.clone()));
        }
    }
    out
}

/// The name of an action of `[keys]`.
fn action_label(id: &str, lang: Lang) -> &'static str {
    let msg = match id {
        "terminal" => Msg::KeyTerminal,
        "menu" => Msg::KeyMenu,
        "run" => Msg::KeyRun,
        "files" => Msg::KeyFiles,
        "lock" => Msg::KeyLock,
        "reload" => Msg::KeyReload,
        "screenshot" => Msg::KeyScreenshot,
        "screenshot-area" => Msg::KeyScreenshotArea,
        "next-window" => Msg::KeyNextWindow,
        "previous-window" => Msg::KeyPreviousWindow,
        "close" => Msg::KeyClose,
        "maximize" => Msg::KeyMaximize,
        "window-menu" => Msg::KeyWindowMenu,
        "snap-left" => Msg::KeySnapLeft,
        "snap-right" => Msg::KeySnapRight,
        "snap-up" => Msg::KeySnapUp,
        "snap-down" => Msg::KeySnapDown,
        "third-left" => Msg::KeyThirdLeft,
        "third-center" => Msg::KeyThirdCenter,
        "third-right" => Msg::KeyThirdRight,
        "two-thirds-left" => Msg::KeyTwoThirdsLeft,
        "two-thirds-right" => Msg::KeyTwoThirdsRight,
        "magnifier" => Msg::KeyMagnifier,
        "zoom-in" => Msg::KeyZoomIn,
        "zoom-out" => Msg::KeyZoomOut,
        "speech" => Msg::KeySpeech,
        "speak-status" => Msg::KeySpeakStatus,
        _ => return "",
    };
    tr(lang, msg)
}

/// A pressed key in labwc's syntax ("W-S-r"), None for a modifier alone or a key labwc's
/// syntax here does not take.
fn combo(key: &Key, mods: Modifiers) -> Option<String> {
    let name: String = match key {
        Key::Named(named) => match named {
            Named::Enter => "Return".into(),
            Named::Space => "space".into(),
            Named::Tab => "Tab".into(),
            Named::Backspace => "BackSpace".into(),
            Named::Delete => "Delete".into(),
            Named::Insert => "Insert".into(),
            Named::Home => "Home".into(),
            Named::End => "End".into(),
            Named::PageUp => "Prior".into(),
            Named::PageDown => "Next".into(),
            Named::ArrowLeft => "Left".into(),
            Named::ArrowRight => "Right".into(),
            Named::ArrowUp => "Up".into(),
            Named::ArrowDown => "Down".into(),
            Named::Escape => "Escape".into(),
            Named::PrintScreen => "Print".into(),
            Named::Pause => "Pause".into(),
            Named::ScrollLock => "Scroll_Lock".into(),
            Named::ContextMenu => "Menu".into(),
            other => {
                // F1…F35.
                let debug = format!("{other:?}");
                let n = debug.strip_prefix('F')?.parse::<u8>().ok()?;
                format!("F{n}")
            }
        },
        Key::Character(s) => {
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            match c {
                c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase().to_string(),
                '`' => "grave".into(),
                '-' => "minus".into(),
                '=' => "equal".into(),
                '[' => "bracketleft".into(),
                ']' => "bracketright".into(),
                ';' => "semicolon".into(),
                '\'' => "apostrophe".into(),
                ',' => "comma".into(),
                '.' => "period".into(),
                '/' => "slash".into(),
                '\\' => "backslash".into(),
                _ => return None,
            }
        }
        Key::Unidentified => return None,
    };
    let mut out = String::new();
    for (on, m) in [
        (mods.logo(), "W-"),
        (mods.control(), "C-"),
        (mods.alt(), "A-"),
        (mods.shift(), "S-"),
    ] {
        if on {
            out.push_str(m);
        }
    }
    out.push_str(&name);
    Some(out)
}

/// A combination as people write it: "W-S-r" is "Super+Shift+R".
pub fn readable(combo: &str) -> String {
    let (mods, key) = combo.rsplit_once('-').unwrap_or(("", combo));
    let mut out = String::new();
    for m in mods.split('-').filter(|m| !m.is_empty()) {
        out.push_str(match m {
            "W" => "Super",
            "C" => "Ctrl",
            "A" => "Alt",
            "S" => "Shift",
            other => other,
        });
        out.push('+');
    }
    out.push_str(match key {
        "Return" => "Enter",
        "space" => "Space",
        "grave" => "`",
        "minus" => "-",
        "equal" => "=",
        "bracketleft" => "[",
        "bracketright" => "]",
        "semicolon" => ";",
        "apostrophe" => "'",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "backslash" => "\\",
        "BackSpace" => "Backspace",
        "Prior" => "PageUp",
        "Next" => "PageDown",
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "Escape" => "Esc",
        "Scroll_Lock" => "Scroll Lock",
        k if k.len() == 1 => {
            out.push_str(&k.to_uppercase());
            return out;
        }
        k => k,
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_commands() {
        let words = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            join_command(&words(&["firefox", "--new-window"])),
            "firefox --new-window"
        );
        assert_eq!(
            join_command(&words(&["foot", "-e", "htop -d 5", "a\"b", ""])),
            r#"foot -e "htop -d 5" "a\"b" """#
        );
        // labwc splits it back the same way.
        let line = join_command(&words(&["sh", "-c", "echo $HOME && ls"]));
        assert_eq!(
            jantar_xdg::entry::split_args(&line).expect("splits"),
            words(&["sh", "-c", "echo $HOME && ls"])
        );
    }

    fn config(text: &str) -> Config {
        jantar_config::parse(text).expect("valid").config
    }

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn pressed_keys_become_labwc_combinations() {
        let mods = Modifiers::LOGO | Modifiers::SHIFT;
        assert_eq!(combo(&ch("R"), mods).as_deref(), Some("W-S-r"));
        assert_eq!(combo(&ch("`"), Modifiers::CTRL).as_deref(), Some("C-grave"));
        assert_eq!(
            combo(&Key::Named(Named::F5), Modifiers::ALT).as_deref(),
            Some("A-F5")
        );
        assert_eq!(
            combo(&Key::Named(Named::Enter), Modifiers::LOGO).as_deref(),
            Some("W-Return")
        );
        assert_eq!(combo(&Key::Named(Named::Shift), Modifiers::SHIFT), None);
        assert_eq!(combo(&ch("ą"), Modifiers::empty()), None);
        // Every combination made here is one jantar.toml takes.
        for (key, mods) in [
            (ch("1"), Modifiers::CTRL | Modifiers::ALT),
            (Key::Named(Named::PageDown), Modifiers::empty()),
            (Key::Named(Named::F12), Modifiers::empty()),
        ] {
            let c = combo(&key, mods).expect("a combination");
            assert!(KeyCombo::try_from(c.clone()).is_ok(), "{c}");
        }
        assert_eq!(readable("W-S-r"), "Super+Shift+R");
        assert_eq!(readable("W-Return"), "Super+Enter");
        assert_eq!(readable("C-A-Left"), "Ctrl+Alt+←");
        assert_eq!(readable("F12"), "F12");
    }

    #[test]
    fn recording_writes_the_key() {
        let c = Config::default();
        let mut page = KeysPage::default();
        page.load(&c, Lang::En);
        // Nothing is recorded without a click; a modifier alone waits; Esc cancels.
        assert_eq!(page.update(Message::Pressed(ch("t"), Modifiers::LOGO), &c), None);
        page.update(Message::Record(Target::Action("terminal")), &c);
        assert_eq!(
            page.update(Message::Pressed(Key::Named(Named::Control), Modifiers::CTRL), &c),
            None
        );
        assert!(page.recording());
        assert_eq!(
            page.update(Message::Pressed(ch("t"), Modifiers::CTRL | Modifiers::ALT), &c),
            Some(Edit::Action("terminal", "C-A-t".into()))
        );
        assert!(!page.recording());
        page.update(Message::Record(Target::Quake), &c);
        assert_eq!(
            page.update(
                Message::Pressed(Key::Named(Named::Escape), Modifiers::empty()),
                &c
            ),
            None
        );
        assert!(!page.recording());
        assert_eq!(
            page.update(Message::Clear(Target::Action("close")), &c),
            Some(Edit::Action("close", String::new()))
        );
        assert_eq!(page.update(Message::Clear(Target::Quake), &c), None);
        assert_eq!(
            page.update(Message::Reset(Target::Quake), &c),
            Some(Edit::QuakeDefault)
        );
    }

    #[test]
    fn own_shortcuts_are_saved_when_complete() -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("jantar-keys-page-{}.toml", std::process::id()));
        let mut doc = ConfigDoc::from_text(&path, "")?;
        let mut c = doc.config()?;
        let mut page = KeysPage::default();
        page.load(&c, Lang::En);
        assert_eq!(page.update(Message::AddCustom, &c), None);
        // A command without a key is not saved yet.
        assert_eq!(page.update(Message::CustomCommand(0, "firefox".into()), &c), None);
        page.update(Message::Record(Target::Custom(0)), &c);
        let edit = page
            .update(Message::Pressed(ch("f"), Modifiers::LOGO), &c)
            .ok_or("no edit")?;
        c = doc.change(|d| edit.apply(d))?;
        assert_eq!(c.keys.custom.len(), 1);
        assert_eq!(c.keys.custom[0].key.as_str(), "W-f");
        let edit = page
            .update(Message::CustomName(0, "Web".into()), &c)
            .ok_or("no edit")?;
        c = doc.change(|d| edit.apply(d))?;
        assert_eq!(c.keys.custom[0].name, "Web");
        // The other edits load back too.
        for edit in [
            Edit::Action("lock", "W-x".into()),
            Edit::Action("close", String::new()),
            Edit::Quake("W-grave".into()),
            Edit::DesktopKeys(DesktopKeys::Super),
        ] {
            c = doc.change(|d| edit.apply(d))?;
        }
        assert_eq!(c.keys.get("lock").map(KeyCombo::as_str), Some("W-x"));
        assert_eq!(c.keys.get("close"), None);
        assert_eq!(c.term.quake.key.as_str(), "W-grave");
        assert_eq!(c.desktops.keys, DesktopKeys::Super);
        c = doc.change(|d| Edit::ActionDefault("lock").apply(d))?;
        assert_eq!(c.keys.get("lock").map(KeyCombo::as_str), Some("W-l"));
        let edit = page.update(Message::RemoveCustom(0), &c).ok_or("no edit")?;
        c = doc.change(|d| edit.apply(d))?;
        assert!(c.keys.custom.is_empty());
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    #[test]
    fn the_same_keys_twice_are_found() {
        let c = config("[keys]\nlock = \"C-F2\"\nfiles = \"S-W-L\"\n");
        let bound = bound_keys(&c, &[], Lang::En);
        let norm = |k: &str| KeyCombo::new_unchecked(k).normalized();
        // Ctrl+F2 is also a desktop's key, Super+Shift+L only the files' one.
        assert_eq!(bound.iter().filter(|(_, n, _)| *n == norm("C-F2")).count(), 2);
        assert_eq!(bound.iter().filter(|(_, n, _)| *n == norm("W-S-l")).count(), 1);
        assert!(
            jantar_config::KEY_ACTIONS
                .iter()
                .all(|(id, _)| !action_label(id, Lang::En).is_empty())
        );
    }
}
