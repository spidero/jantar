//! Programs that ask systemd-logind to keep the computer from going idle, as
//! `systemd-inhibit --what=idle COMMAND` does (the live image's installer): meanwhile there
//! is no screensaver, the screens stay on and nothing locks by itself. Windows ask the
//! compositor instead (see `idle`).
//!
//! A thread of its own follows logind's `BlockInhibited` property on the system D-Bus.

use futures_util::StreamExt;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::Connection;

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Manager {
    /// What is blocked now, as `idle:sleep`.
    #[zbus(property)]
    fn block_inhibited(&self) -> zbus::Result<String>;
}

/// Start the watcher thread; it sends whether idleness is blocked, on every change.
pub fn watch(tx: Sender<bool>) {
    let spawned = std::thread::Builder::new()
        .name("jantar-inhibit".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx)) {
                log::info!("idle: no logind ({e}); its idle inhibitors are not known");
            }
        });
    if let Err(e) = spawned {
        log::warn!("idle: cannot start the inhibitor thread: {e}");
    }
}

async fn run(tx: &Sender<bool>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let manager = ManagerProxy::new(&conn).await?;
    // The first item is the value now.
    let mut changes = manager.receive_block_inhibited_changed().await;
    let mut last = false;
    while let Some(change) = changes.next().await {
        let blocked = blocks_idle(&change.get().await?);
        if blocked != last {
            last = blocked;
            if tx.send(blocked).is_err() {
                break;
            }
        }
    }
    Ok(())
}

fn blocks_idle(what: &str) -> bool {
    what.split(':').any(|w| w == "idle")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_among_what_is_blocked() {
        assert!(blocks_idle("idle"));
        assert!(blocks_idle("sleep:idle"));
        assert!(!blocks_idle(""));
        assert!(!blocks_idle("shutdown:sleep"));
        assert!(!blocks_idle("handle-lid-switch"));
    }
}
