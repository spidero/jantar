//! Leaving the session: lock, sleep, log out, restart and power off, from the application
//! menu's buttons or `jantar-shell msg …`.
//!
//! Sleep, restart and power off go to systemd-logind (`interactive = true`: polkit lets
//! the active local user do it, or asks). The call runs on a short-lived thread, so a slow
//! system bus never stalls the shell. Logging out asks labwc to exit, which ends the
//! session started by `jantar-session`.

use std::process::{Command, Stdio};

use zbus::Connection;

use crate::tr::Msg;

const LOGIND: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Lock,
    Sleep,
    LogOut,
    Restart,
    PowerOff,
}

impl Action {
    /// In the order of the menu's buttons.
    pub const ALL: [Action; 5] = [
        Action::Lock,
        Action::Sleep,
        Action::LogOut,
        Action::Restart,
        Action::PowerOff,
    ];

    /// The button's name.
    pub fn label(self) -> Msg {
        match self {
            Action::Lock => Msg::LockScreen,
            Action::Sleep => Msg::Sleep,
            Action::LogOut => Msg::LogOut,
            Action::Restart => Msg::Restart,
            Action::PowerOff => Msg::PowerOff,
        }
    }

    /// Ends what the user has open, so the menu asks first.
    pub fn needs_confirm(self) -> bool {
        matches!(self, Action::LogOut | Action::Restart | Action::PowerOff)
    }

    /// The question asked before it, and the button that confirms it.
    pub fn question(self) -> (Msg, Msg) {
        match self {
            Action::LogOut => (Msg::AskLogOut, Msg::LogOut),
            Action::Restart => (Msg::AskRestart, Msg::Restart),
            _ => (Msg::AskPowerOff, Msg::PowerOff),
        }
    }

    fn logind_method(self) -> Option<&'static str> {
        match self {
            Action::Sleep => Some("Suspend"),
            Action::Restart => Some("Reboot"),
            Action::PowerOff => Some("PowerOff"),
            Action::Lock | Action::LogOut => None,
        }
    }
}

/// Do `action` (all but `Lock`, which the shell does itself).
pub fn run(action: Action) {
    log::info!("session: {action:?}");
    if action == Action::LogOut {
        let quit = Command::new("labwc")
            .arg("--exit")
            .stdin(Stdio::null())
            .spawn()
            .and_then(|mut c| c.wait());
        match quit {
            Ok(status) if status.success() => {}
            Ok(status) => log::warn!("session: labwc --exit: {status}"),
            Err(e) => log::warn!("session: cannot run labwc --exit: {e}"),
        }
        return;
    }
    let Some(method) = action.logind_method() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("jantar-session".into())
        .spawn(move || {
            let call = async {
                let conn = Connection::system().await?;
                conn.call_method(Some(LOGIND), PATH, Some(MANAGER), method, &(true,))
                    .await
            };
            if let Err(e) = zbus::block_on(call) {
                log::warn!("session: logind {method}: {e}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("session: cannot start a thread: {e}");
    }
}
