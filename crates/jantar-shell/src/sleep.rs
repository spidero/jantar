//! Locking before the computer sleeps: systemd-logind announces sleep with
//! `PrepareForSleep(true)`; a "delay" inhibitor held by the shell gives it time to start
//! the locker before the machine goes down. The inhibitor is taken again after waking.
//!
//! A thread of its own runs the system D-Bus connection (like the battery watcher); it
//! tells the event loop through `tx` and gets back whether the screen is being locked
//! (if not, sleep goes on at once).

use std::time::Duration;

use futures_util::StreamExt;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{Connection, MatchRule, MessageStream, OwnedFd, message::Type};

const LOGIND: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
/// How long sleep waits for the lock (logind gives up on the delay after its
/// InhibitDelayMaxSec anyway, 5 s by default). The locker covers the screens in ~0.1 s.
const LOCK_TIME: Duration = Duration::from_millis(1500);

/// Sent just before every sleep; answer with `true` when the screen is being locked.
pub type Asking = std::sync::mpsc::SyncSender<bool>;

/// Start the watcher thread.
pub fn watch(tx: Sender<Asking>) {
    let spawned = std::thread::Builder::new()
        .name("jantar-sleep".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx)) {
                log::info!("sleep: no logind ({e}); the screen is not locked before sleep");
            }
        });
    if let Err(e) = spawned {
        log::warn!("sleep: cannot start the watcher thread: {e}");
    }
}

async fn inhibit(conn: &Connection) -> zbus::Result<OwnedFd> {
    let reply = conn
        .call_method(
            Some(LOGIND),
            PATH,
            Some(MANAGER),
            "Inhibit",
            &("sleep", "Jantar", "Lock the screen before sleep", "delay"),
        )
        .await?;
    reply.body().deserialize()
}

async fn run(tx: &Sender<Asking>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(LOGIND)
        .path(PATH)
        .interface(MANAGER)
        .member("PrepareForSleep")
        .build()?;
    let mut signals = MessageStream::for_match_rule(rule, &conn, None).await?;
    let mut lock = Some(inhibit(&conn).await?);
    log::debug!("sleep: delay inhibitor taken");
    while let Some(msg) = signals.next().await {
        let Ok(msg) = msg else { continue };
        let Ok(going) = msg.body().deserialize::<bool>() else {
            continue;
        };
        if going {
            log::info!("sleep: the computer is going to sleep");
            let (answer, answered) = std::sync::mpsc::sync_channel(1);
            if tx.send(answer).is_err() {
                return Ok(());
            }
            // Give the locker its moment, then let the computer sleep. (This thread runs
            // nothing else; zbus reads the socket on its own thread.)
            if answered.recv_timeout(LOCK_TIME).unwrap_or(true) {
                std::thread::sleep(LOCK_TIME);
            }
            lock = None;
        } else {
            log::info!("sleep: woke up");
            if lock.is_none() {
                lock = inhibit(&conn)
                    .await
                    .map_err(|e| log::warn!("sleep: inhibitor: {e}"))
                    .ok();
            }
        }
    }
    drop(lock);
    Ok(())
}
