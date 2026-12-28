//! The page of a kiosk (`[kiosk] url`): which browser shows it and how it is started, for the
//! session (`jantar-shell kiosk`) and the settings page.

use std::fmt;

use crate::{Kiosk, find_program};

/// A browser that can fill the screen with one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Browser {
    pub program: &'static str,
    pub name: &'static str,
    firefox: bool,
}

const fn firefox(program: &'static str, name: &'static str) -> Browser {
    Browser {
        program,
        name,
        firefox: true,
    }
}

const fn chromium(program: &'static str, name: &'static str) -> Browser {
    Browser {
        program,
        name,
        firefox: false,
    }
}

/// The ones known, the first installed is taken.
const BROWSERS: &[Browser] = &[
    firefox("firefox", "Firefox"),
    firefox("firefox-esr", "Firefox ESR"),
    firefox("librewolf", "LibreWolf"),
    chromium("chromium", "Chromium"),
    chromium("chromium-browser", "Chromium"),
    chromium("google-chrome-stable", "Google Chrome"),
    chromium("google-chrome", "Google Chrome"),
    chromium("brave-browser", "Brave"),
    chromium("microsoft-edge-stable", "Microsoft Edge"),
    chromium("vivaldi-stable", "Vivaldi"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KioskError {
    /// Not an address of a page.
    Address,
    /// None of the known browsers is installed.
    NoBrowser,
    /// `browser` names one that is unknown or not installed.
    Browser(String),
}

impl fmt::Display for KioskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address => write!(f, "[kiosk] url is not the address of a page"),
            Self::NoBrowser => write!(f, "[kiosk] url: no known browser is installed"),
            Self::Browser(b) => write!(f, "[kiosk] browser: \"{b}\" is not a known, installed browser"),
        }
    }
}

/// A known browser by a program's name that `installed_browsers` leaves out, because the same
/// browser has another one too (google-chrome beside google-chrome-stable).
fn other_name(program: &str) -> Option<&'static Browser> {
    BROWSERS
        .iter()
        .find(|b| b.program == program && find_program(b.program, &[]).is_some())
}

/// The known browsers that are installed, one entry a name.
pub fn installed_browsers() -> Vec<Browser> {
    let mut found: Vec<Browser> = Vec::new();
    for b in BROWSERS {
        if !found.iter().any(|f| f.name == b.name) && find_program(b.program, &[]).is_some() {
            found.push(*b);
        }
    }
    found
}

impl Browser {
    fn command(&self, url: String, private: bool) -> Vec<String> {
        let mut words = vec![self.program, "--kiosk"];
        if self.firefox {
            words.extend(private.then_some("--private-window"));
        } else {
            words.extend(private.then_some("--incognito"));
            // Nothing over the page: no welcome, no "restore pages", no keyring's password.
            words.extend([
                "--no-first-run",
                "--disable-session-crashed-bubble",
                "--noerrdialogs",
                "--password-store=basic",
            ]);
        }
        let mut words: Vec<String> = words.into_iter().map(str::to_owned).collect();
        words.push(url);
        words
    }
}

/// The address as typed, made whole: "example.org" is https, "/srv/a.html" a file. Always
/// with a scheme in front, so a browser never takes it for an option.
fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    if let Some((scheme, rest)) = typed.split_once("://") {
        let known = ["http", "https", "file"].contains(&scheme.to_ascii_lowercase().as_str());
        return (known && !rest.is_empty()).then(|| typed.to_owned());
    }
    Some(if typed.starts_with('/') {
        format!("file://{typed}")
    } else {
        format!("https://{typed}")
    })
}

impl Kiosk {
    /// The command that shows `url`; None: there is none, `command` counts.
    pub fn page(&self) -> Option<Result<Vec<String>, KioskError>> {
        self.page_in(&installed_browsers())
    }

    /// `page` with the browsers in `installed`.
    pub fn page_in(&self, installed: &[Browser]) -> Option<Result<Vec<String>, KioskError>> {
        if self.url.trim().is_empty() {
            return None;
        }
        Some(self.show(installed))
    }

    fn show(&self, installed: &[Browser]) -> Result<Vec<String>, KioskError> {
        let url = address(&self.url).ok_or(KioskError::Address)?;
        let wanted = self.browser.trim();
        let browser = if wanted.is_empty() {
            installed.first().ok_or(KioskError::NoBrowser)?
        } else {
            installed
                .iter()
                .find(|b| b.program == wanted)
                .or_else(|| other_name(wanted))
                .ok_or_else(|| KioskError::Browser(wanted.to_owned()))?
        };
        Ok(browser.command(url, self.private))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (typed, whole) in [
            ("example.org", "https://example.org"),
            (" http://10.0.0.1:8080/a ", "http://10.0.0.1:8080/a"),
            ("/srv/a.html", "file:///srv/a.html"),
            ("--version", "https://--version"),
        ] {
            assert_eq!(address(typed).as_deref(), Some(whole), "{typed}");
        }
        for bad in ["", " ", "a b", "ftp://a", "https://", "a\nb"] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_page_in_a_browser() {
        let installed = [BROWSERS[1], BROWSERS[3]];
        let mut k = Kiosk::default();
        assert_eq!(k.page_in(&installed), None);
        k.url = "example.org".into();
        let words = |k: &Kiosk| k.page_in(&installed).map(|r| r.map(|w| w.join(" ")));
        assert_eq!(
            words(&k),
            Some(Ok(
                "firefox-esr --kiosk --private-window https://example.org".into()
            ))
        );
        assert_eq!(k.page_in(&[]), Some(Err(KioskError::NoBrowser)));
        k.browser = "chromium".into();
        k.private = false;
        let chromium = words(&k).and_then(Result::ok).unwrap_or_default();
        assert!(
            chromium.starts_with("chromium --kiosk --no-first-run"),
            "{chromium}"
        );
        assert!(chromium.ends_with(" https://example.org"), "{chromium}");
        k.browser = "sh".into();
        assert_eq!(words(&k), Some(Err(KioskError::Browser("sh".into()))));
    }
}
