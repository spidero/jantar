//! "Add from file…" in the network popup, the shell's side: a file chooser for a
//! WireGuard configuration, then a thread that reads it and gives it to NetworkManager
//! (`wifi::import_wireguard`), then a notification with the result. The new connection
//! does not connect by itself; the popup's options change that.

use std::path::PathBuf;

use crate::notifications::{self, Note};
use crate::tr::{self, Msg};
use crate::wifi::ImportError;
use crate::wireguard::WgError;

use super::Shell;

/// The notification about adding a VPN.
pub(super) const VPN_NOTE: u32 = u32::MAX - 9;
const EXTENSIONS: [&str; 1] = ["conf"];

/// What comes back from the chooser and the import threads.
#[derive(Debug)]
pub(super) enum Event {
    Picked(Result<Option<PathBuf>, String>),
    Added(Result<(String, Vec<String>), ImportError>),
}

impl Shell {
    /// A file chooser (the portal) in a thread; its answer comes back as `Event::Picked`.
    pub(super) fn vpn_choose(&mut self) {
        let tx = self.vpn_tx.clone();
        let kind = jantar_xdg::portal::Kind::Files {
            name: tr::tr(self.lang, Msg::VpnFiles).to_string(),
            extensions: &EXTENSIONS,
        };
        let title = tr::tr(self.lang, Msg::VpnChoose).to_string();
        let folder = jantar_config::download_dir().filter(|d| d.is_dir());
        let spawned = std::thread::Builder::new()
            .name("jantar-choose".into())
            .spawn(move || {
                let picked = zbus::block_on(jantar_xdg::portal::choose(kind, title, folder));
                let _ = tx.send(Event::Picked(picked));
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the file chooser: {e}");
        }
    }

    pub(super) fn vpn_event(&mut self, event: Event) {
        match event {
            Event::Picked(Ok(Some(path))) => {
                log::info!("vpn: adding {}", path.display());
                let tx = self.vpn_tx.clone();
                let spawned = std::thread::Builder::new()
                    .name("jantar-vpn-add".into())
                    .spawn(move || {
                        let _ = tx.send(Event::Added(crate::wifi::import_wireguard(&path, false)));
                    });
                if let Err(e) = spawned {
                    log::warn!("vpn: cannot start the import: {e}");
                }
            }
            Event::Picked(Ok(None)) => log::debug!("vpn: no file chosen"),
            Event::Picked(Err(e)) => {
                log::warn!("file chooser: {e}");
                self.vpn_note(Msg::VpnAddFailed, e, "dialog-error");
            }
            Event::Added(Ok((name, ignored))) => {
                let mut body = format!("{name}\n{}", tr::tr(self.lang, Msg::VpnAddedBody));
                if !ignored.is_empty() {
                    let left_out = tr::tr(self.lang, Msg::VpnIgnored);
                    body.push_str(&format!("\n{left_out} {}", ignored.join(", ")));
                }
                self.vpn_note(Msg::VpnAdded, body, "network-vpn");
            }
            Event::Added(Err(e)) => {
                log::warn!("vpn: not added: {e:?}");
                let body = match e {
                    ImportError::Read(why) => format!("{} ({why})", tr::tr(self.lang, Msg::VpnUnreadable)),
                    ImportError::NotWireguard(WgError::NoKey) => tr::tr(self.lang, Msg::VpnNoKey).into(),
                    ImportError::NotWireguard(WgError::NoPeer) => tr::tr(self.lang, Msg::VpnNoPeer).into(),
                    ImportError::NotWireguard(WgError::BadLine(n)) => {
                        format!("{} {n}", tr::tr(self.lang, Msg::VpnBadLine))
                    }
                    ImportError::NetworkManager(why) => why,
                };
                self.vpn_note(Msg::VpnAddFailed, body, "dialog-error");
            }
        }
    }

    fn vpn_note(&mut self, summary: Msg, body: String, icon: &str) {
        log::debug!("vpn: notification {summary:?}: {body:?}");
        self.notification(notifications::Event::Show(Note {
            id: VPN_NOTE,
            app: "Jantar".into(),
            summary: tr::tr(self.lang, summary).into(),
            body,
            icon: Some(icon.into()),
            image: None,
            actions: Vec::new(),
            timeout: None,
            // Asked for by the user: shown in "do not disturb" too.
            critical: true,
            transient: false,
            progress: None,
        }));
    }
}
