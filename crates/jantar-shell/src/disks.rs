//! Removable disks (UDisks2 over D-Bus): a notification when one is plugged in, with
//! "Open" (mount it, then open it in the file manager) and "Eject" (unmount all its
//! file systems, then power the drive off so it can be pulled out).
//!
//! A thread watches UDisks2's object manager and the file systems' mount points: it reads
//! the objects again whenever interfaces come or go or a file system is mounted or
//! unmounted (no polling), reports the file systems that appeared or disappeared since
//! the last reading, and the whole list for the panel's disks widget. The disks present
//! when the shell starts are not announced. Without UDisks2 the thread ends quietly.

use std::collections::HashMap;

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_util::future::{Either, select};
use futures_util::{FutureExt, StreamExt};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, message::Type};

const UDISKS: &str = "org.freedesktop.UDisks2";
const UDISKS_PATH: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

/// A file system on a removable drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// The block device's object (what "Open" mounts).
    pub block: String,
    /// Its drive's object (what "Eject" powers off).
    pub drive: String,
    /// What the user sees: the file system's label, else the drive's vendor and model.
    pub name: String,
    pub size: u64,
    /// Where it is mounted, if it is.
    pub mounted: Option<String>,
    /// Free bytes, when it is mounted (read when the list is read).
    pub free: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A disk was plugged in.
    Added(Disk),
    /// It went away (pulled out, or ejected).
    Removed(Disk),
    /// "Open": it is mounted there.
    Opened(String),
    /// "Eject" finished: the drive can be pulled out (name), or an error.
    Ejected(Result<String, String>),
    /// "Open" or "Unmount" failed.
    Failed(String),
    /// All removable file systems now (after every change, and on `Refresh`).
    List(Vec<Disk>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Mount the block device (unless it is) and open it.
    Open(String),
    /// Unmount the block device's file system.
    Unmount(String),
    /// Unmount all file systems of the drive, then power it off.
    Eject(String),
    /// Read the list again (free space changes without a signal).
    Refresh,
}

/// Sends commands to the thread.
#[derive(Clone)]
pub struct Control(UnboundedSender<Cmd>);

impl Control {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.0.unbounded_send(cmd);
    }
}

/// Start the thread; events go to `tx`.
pub fn start(tx: Sender<Event>) -> Option<Control> {
    let (cmds, rx) = unbounded();
    let spawned = std::thread::Builder::new()
        .name("jantar-disks".into())
        .spawn(move || {
            if let Err(e) = zbus::block_on(run(&tx, rx)) {
                log::info!("disks: UDisks2 not reachable ({e})");
            }
        });
    match spawned {
        Ok(_) => Some(Control(cmds)),
        Err(e) => {
            log::warn!("disks: cannot start the thread: {e}");
            None
        }
    }
}

type Props = HashMap<String, OwnedVariant>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

async fn run(tx: &Sender<Event>, mut rx: UnboundedReceiver<Cmd>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(UDISKS)
        .interface("org.freedesktop.DBus.ObjectManager")
        .build()?;
    let mut changes = MessageStream::for_match_rule(rule, &conn, None).await?;
    // Mounts and unmounts, also those made elsewhere (a file manager, an automounter).
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(UDISKS)
        .interface("org.freedesktop.DBus.Properties")
        .member("PropertiesChanged")
        .arg(0, FILESYSTEM)
        .build()?;
    let mut mounts = MessageStream::for_match_rule(rule, &conn, None).await?;
    let mut disks = read(&conn).await?;
    log::info!("disks: UDisks2 has {} removable file system(s)", disks.len());
    if tx.send(Event::List(disks.clone())).is_err() {
        return Ok(());
    }
    loop {
        let signals = select(changes.next(), mounts.next());
        let mut refresh = false;
        match select(rx.next(), signals).await {
            Either::Left((None, _))
            | Either::Right((Either::Left((None, _)) | Either::Right((None, _)), _)) => {
                return Ok(());
            }
            Either::Left((Some(cmd), _)) => {
                // Read the state afresh before acting on it (a signal may still be on its way).
                if let Ok(now) = read(&conn).await {
                    disks = now;
                }
                let event = match cmd {
                    Cmd::Open(block) => match mount(&conn, &block, &disks).await {
                        Ok(path) => Some(Event::Opened(path)),
                        Err(e) => Some(Event::Failed(e.to_string())),
                    },
                    Cmd::Unmount(block) => unmount(&conn, &block, &disks).await.err().map(Event::Failed),
                    Cmd::Eject(drive) => Some(Event::Ejected(eject(&conn, &drive, &disks).await)),
                    Cmd::Refresh => {
                        refresh = true;
                        None
                    }
                };
                if let Some(event) = event
                    && tx.send(event).is_err()
                {
                    return Ok(());
                }
            }
            Either::Right(_) => {
                // A burst of signals: read once.
                while let Some(Some(_)) = changes.next().now_or_never() {}
                while let Some(Some(_)) = mounts.next().now_or_never() {}
            }
        }
        let now = match read(&conn).await {
            Ok(now) => now,
            Err(e) => {
                log::info!("disks: cannot read UDisks2 ({e})");
                continue;
            }
        };
        for event in diff(&disks, &now) {
            log::info!("disks: {event:?}");
            if tx.send(event).is_err() {
                return Ok(());
            }
        }
        if (refresh || now != disks) && tx.send(Event::List(now.clone())).is_err() {
            return Ok(());
        }
        disks = now;
    }
}

/// What came and went between two readings (by block device).
fn diff(old: &[Disk], new: &[Disk]) -> Vec<Event> {
    let added = new
        .iter()
        .filter(|d| !old.iter().any(|o| o.block == d.block))
        .map(|d| Event::Added(d.clone()));
    let removed = old
        .iter()
        .filter(|o| !new.iter().any(|d| d.block == o.block))
        .map(|o| Event::Removed(o.clone()));
    added.chain(removed).collect()
}

fn prop<T: TryFrom<OwnedVariant>>(props: Option<&Props>, name: &str) -> Option<T> {
    props?
        .get(name)?
        .try_clone()
        .ok()
        .and_then(|v| T::try_from(v).ok())
}

/// A null-terminated byte string (UDisks2's `ay` paths).
fn bytes_to_string(mut b: Vec<u8>) -> String {
    while b.last() == Some(&0) {
        b.pop();
    }
    String::from_utf8_lossy(&b).into_owned()
}

async fn read(conn: &Connection) -> zbus::Result<Vec<Disk>> {
    let reply = conn
        .call_method(
            Some(UDISKS),
            UDISKS_PATH,
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await?;
    let objects: Objects = reply.body().deserialize()?;
    Ok(disks(&objects))
}

/// The file systems worth announcing: on a drive, not hidden, not the system's own.
fn disks(objects: &Objects) -> Vec<Disk> {
    let mut found: Vec<Disk> = objects
        .iter()
        .filter_map(|(path, ifaces)| {
            let block = ifaces.get(BLOCK);
            let fs = ifaces.get(FILESYSTEM)?;
            if prop::<bool>(block, "HintIgnore").unwrap_or(false)
                || prop::<bool>(block, "HintSystem").unwrap_or(true)
            {
                return None;
            }
            let drive: OwnedObjectPath = prop(block, "Drive")?;
            if drive.as_str() == "/" {
                return None;
            }
            let label = prop::<String>(block, "IdLabel").unwrap_or_default();
            let name = if label.trim().is_empty() {
                let d = objects.get(&drive).and_then(|i| i.get(DRIVE));
                let vendor = prop::<String>(d, "Vendor").unwrap_or_default();
                let model = prop::<String>(d, "Model").unwrap_or_default();
                format!("{} {}", vendor.trim(), model.trim()).trim().to_string()
            } else {
                label.trim().to_string()
            };
            let mounted = prop::<Vec<Vec<u8>>>(Some(fs), "MountPoints")
                .and_then(|m| m.into_iter().next())
                .map(bytes_to_string);
            let free = mounted.as_deref().and_then(free_space);
            Some(Disk {
                block: path.to_string(),
                drive: drive.to_string(),
                name,
                size: prop(block, "Size").unwrap_or(0),
                mounted,
                free,
            })
        })
        .collect();
    found.sort_by(|a, b| a.block.cmp(&b.block));
    found
}

/// Mount it (unless it is mounted); where it is.
async fn mount(conn: &Connection, block: &str, disks: &[Disk]) -> zbus::Result<String> {
    if let Some(at) = disks
        .iter()
        .find(|d| d.block == block)
        .and_then(|d| d.mounted.clone())
    {
        return Ok(at);
    }
    let options: HashMap<&str, OwnedVariant> = HashMap::new();
    let reply = conn
        .call_method(Some(UDISKS), block, Some(FILESYSTEM), "Mount", &(options,))
        .await?;
    let at: String = reply.body().deserialize()?;
    log::info!("disks: {block} mounted at {at}");
    Ok(at)
}

/// Free bytes of the file system mounted at `at`.
fn free_space(at: &str) -> Option<u64> {
    let st = rustix::fs::statvfs(at).ok()?;
    Some(st.f_bavail.saturating_mul(st.f_frsize))
}

/// Unmount the file system on `block` (if it is mounted).
async fn unmount(conn: &Connection, block: &str, disks: &[Disk]) -> Result<(), String> {
    let Some(d) = disks.iter().find(|d| d.block == block && d.mounted.is_some()) else {
        return Ok(());
    };
    let options: HashMap<&str, OwnedVariant> = HashMap::new();
    conn.call_method(Some(UDISKS), block, Some(FILESYSTEM), "Unmount", &(options,))
        .await
        .map_err(|e| busy_or(e, &d.name))?;
    log::info!("disks: {block} unmounted");
    Ok(())
}

/// Unmount every file system of the drive, then power it off (or eject the medium).
async fn eject(conn: &Connection, drive: &str, disks: &[Disk]) -> Result<String, String> {
    let mine: Vec<&Disk> = disks.iter().filter(|d| d.drive == drive).collect();
    let name = mine.first().map(|d| d.name.clone()).unwrap_or_default();
    for d in mine.iter().filter(|d| d.mounted.is_some()) {
        let options: HashMap<&str, OwnedVariant> = HashMap::new();
        conn.call_method(
            Some(UDISKS),
            d.block.as_str(),
            Some(FILESYSTEM),
            "Unmount",
            &(options,),
        )
        .await
        .map_err(|e| busy_or(e, &d.name))?;
        log::info!("disks: {} unmounted", d.block);
    }
    let props = conn
        .call_method(
            Some(UDISKS),
            drive,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(DRIVE,),
        )
        .await
        .and_then(|r| r.body().deserialize::<Props>())
        .unwrap_or_default();
    let options: HashMap<&str, OwnedVariant> = HashMap::new();
    let method = if prop::<bool>(Some(&props), "CanPowerOff").unwrap_or(false) {
        "PowerOff"
    } else if prop::<bool>(Some(&props), "Ejectable").unwrap_or(false) {
        "Eject"
    } else {
        // Unmounted is enough to pull it out.
        return Ok(name);
    };
    if let Err(e) = conn
        .call_method(Some(UDISKS), drive, Some(DRIVE), method, &(options,))
        .await
    {
        // Unmounted already: safe to pull out even so.
        log::info!("disks: {method} {drive}: {e}");
    }
    log::info!("disks: {drive} ejected");
    Ok(name)
}

fn busy_or(e: zbus::Error, name: &str) -> String {
    match &e {
        zbus::Error::MethodError(n, msg, _) if n.as_str().ends_with("DeviceBusy") => {
            format!("{name}: {}", msg.as_deref().unwrap_or("busy"))
        }
        _ => format!("{name}: {e}"),
    }
}

/// "16 GB", "512 MB": sizes as disk makers write them (powers of 1000).
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit + 1 < UNITS.len() {
        v /= 1000.0;
        unit += 1;
    }
    if v >= 10.0 || unit == 0 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(block: &str) -> Disk {
        Disk {
            block: block.into(),
            drive: "/d".into(),
            name: block.into(),
            size: 0,
            mounted: None,
            free: None,
        }
    }

    #[test]
    fn what_came_and_went() {
        let old = [disk("a"), disk("b")];
        let new = [disk("b"), disk("c")];
        assert_eq!(
            diff(&old, &new),
            vec![Event::Added(disk("c")), Event::Removed(disk("a"))]
        );
        assert!(diff(&new, &new).is_empty());
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(15_931_539_456), "16 GB");
        assert_eq!(human_size(1_500_000_000), "1.5 GB");
        assert_eq!(human_size(512), "512 B");
    }

    #[test]
    fn paths_without_the_null() {
        assert_eq!(bytes_to_string(b"/media/u/STICK\0".to_vec()), "/media/u/STICK");
    }
}
