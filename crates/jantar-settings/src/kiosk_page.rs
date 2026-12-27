//! The "Kiosk" page (`[kiosk]`): what the session "Jantar Kiosk" shows, a web page in a
//! browser or a program, and when it starts again. The session belongs to the account whose
//! settings these are; the page says what else a kiosk needs.

use iced::widget::{checkbox, column, pick_list, radio, row, rule, text, text_input};
use iced::{Element, Length as ILength};
use jantar_config::{Browser, Config, KioskError, Lang, find_program, installed_browsers};

use crate::keys_page::{Pick, programs};
use crate::panel_page::Write;
use crate::tr::{Msg, tr};

/// Minutes offered; one written by hand shows too.
const AFTER: [u32; 9] = [0, 1, 2, 3, 5, 10, 15, 30, 60];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    Page,
    Program,
}

/// An entry of the browser list; an empty program is the first one installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserChoice {
    program: String,
    label: String,
}

impl std::fmt::Display for BrowserChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct After(u32, &'static str);

impl std::fmt::Display for After {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            0 => f.write_str(self.1),
            m => write!(f, "{m} min"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Shows(Shows),
    Url(String),
    Browser(BrowserChoice),
    Private(bool),
    Pick(Pick),
    Command(String),
    After(After),
}

#[derive(Default)]
pub struct KioskPage {
    /// Chosen here; None: as the file says.
    shows: Option<Shows>,
    /// The address while a program is shown: it comes back with "a web page".
    url: String,
    browsers: Vec<Browser>,
    programs: Vec<Pick>,
    account: String,
}

impl KioskPage {
    /// Look for browsers and programs, whenever the page opens.
    pub fn load(&mut self) {
        self.browsers = installed_browsers();
        self.programs = programs();
        self.account = std::env::var("USER").unwrap_or_default();
    }

    fn shows(&self, config: &Config) -> Shows {
        let k = &config.kiosk;
        self.shows
            .unwrap_or(if k.url.trim().is_empty() && !k.command.trim().is_empty() {
                Shows::Program
            } else {
                Shows::Page
            })
    }

    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config) -> Option<Write> {
        let k = &config.kiosk;
        Some(match message {
            Message::Shows(Shows::Program) => {
                self.shows = Some(Shows::Program);
                if k.url.is_empty() {
                    return None;
                }
                // The address comes first: with it the program would not be shown.
                self.url.clone_from(&k.url);
                Write::Remove(&["kiosk", "url"])
            }
            Message::Shows(Shows::Page) => {
                self.shows = Some(Shows::Page);
                if self.url.is_empty() || !k.url.is_empty() {
                    return None;
                }
                Write::Str(&["kiosk", "url"], std::mem::take(&mut self.url))
            }
            Message::Url(u) if u.is_empty() => {
                self.shows = Some(Shows::Page);
                Write::Remove(&["kiosk", "url"])
            }
            Message::Url(u) => Write::Str(&["kiosk", "url"], u),
            Message::Browser(b) if b.program.is_empty() => Write::Remove(&["kiosk", "browser"]),
            Message::Browser(b) => Write::Str(&["kiosk", "browser"], b.program),
            Message::Private(on) => Write::Bool(&["kiosk", "private"], on),
            Message::Pick(p) => Write::Str(&["kiosk", "command"], p.command),
            Message::Command(c) => {
                self.shows = Some(Shows::Program);
                Write::Str(&["kiosk", "command"], c)
            }
            Message::After(a) => Write::Int(&["kiosk", "restart_after"], i64::from(a.0)),
        })
    }

    /// What the session would start, or why it would not.
    fn result(&self, shows: Shows, config: &Config, lang: Lang) -> Result<String, String> {
        let t = |m| tr(lang, m);
        let k = &config.kiosk;
        if shows == Shows::Page {
            return match k.page_in(&self.browsers) {
                None => Err(t(Msg::KioskEmpty).into()),
                Some(Ok(words)) => Ok(words.join(" ")),
                Some(Err(KioskError::Address)) => Err(t(Msg::KioskBadUrl).into()),
                Some(Err(KioskError::NoBrowser)) => Err(t(Msg::KioskNoBrowser).into()),
                Some(Err(KioskError::Browser(b))) => Err(t(Msg::KioskNoProgram).replace("{}", &b)),
            };
        }
        let words =
            jantar_xdg::entry::split_args(&k.command).ok_or_else(|| t(Msg::KioskBadCommand).to_owned())?;
        match words.first() {
            None => Err(t(Msg::KioskEmpty).into()),
            Some(p) if find_program(p, &[]).is_none() => Err(t(Msg::KioskNoProgram).replace("{}", p)),
            Some(_) => Ok(k.command.trim().to_owned()),
        }
    }

    fn browser_choices(&self, current: &str, lang: Lang) -> Vec<BrowserChoice> {
        let first = self.browsers.first().map_or("—", |b| b.name);
        let mut list = vec![BrowserChoice {
            program: String::new(),
            label: tr(lang, Msg::KioskFirst).replace("{}", first),
        }];
        list.extend(self.browsers.iter().map(|b| BrowserChoice {
            program: b.program.into(),
            label: b.name.into(),
        }));
        if !list.iter().any(|b| b.program == current) {
            list.push(BrowserChoice {
                program: current.into(),
                label: current.into(),
            });
        }
        list
    }

    pub fn view<'a>(&'a self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let k = &config.kiosk;
        let labeled = |label: Msg, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(t(label)).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let help = |words: String| text(words).size(12).style(text::secondary);
        let shows = self.shows(config);
        let mut page = column![
            text(t(Msg::Kiosk)).size(22),
            rule::horizontal(1),
            help(t(Msg::KioskHelp).into()),
            labeled(
                Msg::KioskShows,
                column![
                    radio(t(Msg::KioskPage), Shows::Page, Some(shows), Message::Shows),
                    radio(t(Msg::KioskProgram), Shows::Program, Some(shows), Message::Shows),
                ]
                .spacing(8)
                .into()
            ),
        ]
        .spacing(16);
        page = match shows {
            Shows::Page => {
                let browsers = self.browser_choices(&k.browser, lang);
                let chosen = browsers.iter().find(|b| b.program == k.browser).cloned();
                page.push(labeled(
                    Msg::KioskUrl,
                    text_input("https://example.org", &k.url)
                        .on_input(Message::Url)
                        .width(ILength::Fill)
                        .into(),
                ))
                .push(labeled(
                    Msg::KioskBrowser,
                    pick_list(browsers, chosen, Message::Browser)
                        .width(ILength::Fill)
                        .into(),
                ))
                .push(
                    column![
                        checkbox(k.private)
                            .label(t(Msg::KioskPrivate))
                            .on_toggle(Message::Private),
                        help(t(Msg::KioskPrivateHelp).into()),
                    ]
                    .spacing(6),
                )
            }
            Shows::Program => {
                let chosen = self
                    .programs
                    .iter()
                    .find(|p| p.command == k.command.trim())
                    .cloned();
                page.push(labeled(
                    Msg::KioskInstalled,
                    pick_list(self.programs.as_slice(), chosen, Message::Pick)
                        .placeholder(t(Msg::KioskPick))
                        .width(ILength::Fill)
                        .into(),
                ))
                .push(labeled(
                    Msg::KeyCommand,
                    text_input("", &k.command)
                        .on_input(Message::Command)
                        .width(ILength::Fill)
                        .into(),
                ))
            }
        };
        let now = k.restart_after.get();
        let mut minutes = AFTER.to_vec();
        if !minutes.contains(&now) {
            minutes.push(now);
            minutes.sort_unstable();
        }
        let never = t(Msg::KioskNever);
        let minutes: Vec<After> = minutes.into_iter().map(|m| After(m, never)).collect();
        let result = match self.result(shows, config, lang) {
            Ok(command) => text(t(Msg::KioskRuns).replace("{}", &command)).size(13),
            Err(e) => text(e).size(13).style(text::danger),
        };
        page.push(
            column![
                labeled(
                    Msg::KioskAfter,
                    pick_list(minutes, Some(After(now, never)), Message::After)
                        .width(120)
                        .into()
                ),
                help(t(Msg::KioskAfterHelp).into()),
            ]
            .spacing(6),
        )
        .push(result)
        .push(rule::horizontal(1))
        .push(text(t(Msg::KioskBefore)).size(18))
        .push(text(t(Msg::KioskExit)).size(13))
        .push(text(t(Msg::KioskAccount).replace("{}", &self.account)).size(13))
        .push(text(t(Msg::KioskBoot)).size(13))
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_config::edit::ConfigDoc;

    #[test]
    fn a_page_or_a_program() {
        let mut doc = ConfigDoc::from_text(
            std::path::Path::new("x.toml"),
            "version = 1\n[kiosk]\ncommand = \"foot -F\"\n",
        )
        .expect("parses");
        let mut page = KioskPage::default();
        let mut send = |page: &mut KioskPage, m: Message| {
            let config = doc.config().expect("valid");
            if let Some(w) = page.update(m, &config) {
                w.apply(&mut doc);
            }
            doc.config().expect("valid")
        };
        let c = send(&mut page, Message::After(After(5, "")));
        assert_eq!(page.shows(&c), Shows::Program);
        // Nothing is written before there is an address: the program still counts.
        let c = send(&mut page, Message::Shows(Shows::Page));
        assert_eq!((page.shows(&c), c.kiosk.url.as_str()), (Shows::Page, ""));
        let c = send(&mut page, Message::Url("example.org".into()));
        assert_eq!(c.kiosk.url, "example.org");
        // The address goes out of the way of the program, and comes back.
        let c = send(&mut page, Message::Shows(Shows::Program));
        assert_eq!((c.kiosk.url.as_str(), c.kiosk.command.as_str()), ("", "foot -F"));
        let c = send(&mut page, Message::Shows(Shows::Page));
        assert_eq!(c.kiosk.url, "example.org");
        assert_eq!(c.kiosk.restart_after.get(), 5);
        // Emptied while typing: the page's fields stay.
        let c = send(&mut page, Message::Url(String::new()));
        assert_eq!(page.shows(&c), Shows::Page);
    }

    #[test]
    fn says_what_would_not_start() {
        let config = |text: &str| {
            jantar_config::parse(&format!("version = 1\n[kiosk]\n{text}\n"))
                .expect("valid")
                .config
        };
        let page = KioskPage::default();
        let result = |shows, text: &str| page.result(shows, &config(text), Lang::En);
        assert_eq!(
            result(Shows::Program, "command = \"sh -c true\""),
            Ok("sh -c true".into())
        );
        for (shows, text) in [
            (Shows::Program, ""),
            (Shows::Program, "command = 'sh \"open'"),
            (Shows::Program, "command = \"no-such-program-here\""),
            (Shows::Page, ""),
            (Shows::Page, "url = \"a b\""),
            // No browsers found.
            (Shows::Page, "url = \"example.org\""),
        ] {
            assert!(result(shows, text).is_err(), "{text}");
        }
    }
}
