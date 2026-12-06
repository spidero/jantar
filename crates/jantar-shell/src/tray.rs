//! The system tray: StatusNotifierItem icons (KDE's protocol, used by most programs
//! today, through libappindicator and Qt as well) and their dbusmenu menus.
//!
//! A thread of its own holds a session bus connection. It is the
//! `org.kde.StatusNotifierWatcher` when no other program is, and a host in any case:
//! it follows the items, reads their icons and titles, and runs what the shell asks
//! (activate, scroll, the menu and its clicks). The shell gets [`Event`]s through the
//! event loop and sends [`Cmd`]s; dropping the [`Tray`] ends the thread and frees the
//! names.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_channel::mpsc;
use futures_util::{StreamExt, stream};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::message::{Header, Type as MsgType};
use zbus::object_server::SignalEmitter;
use zbus::{Connection, MatchRule, MessageStream, interface};
use zbus::{OwnedVariant, Variant};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
/// A program that does not answer in this time is skipped (the tray must not hang).
const TIMEOUT: Duration = Duration::from_secs(3);
/// Pictures larger than this (px, either side) are skipped.
const MAX_PICTURE: i32 = 256;
/// More items than this are not followed (a misbehaving program cannot fill the panel).
const MAX_ITEMS: usize = 64;

/// An item as the widget shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayItem {
    /// "bus name/object path"; what the shell sends back in a [`Cmd`].
    pub key: String,
    pub title: String,
    pub icon: Icon,
    /// The item has only a menu (a click opens it).
    pub item_is_menu: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Icon {
    #[default]
    None,
    /// A theme icon name, and the file of that name in the item's own icon directory
    /// (found in the tray thread, so drawing reads no directories).
    Name(String, Option<PathBuf>),
    /// Width, height, RGBA rows (not premultiplied); shared, so passing the items on
    /// copies no pixels and an unchanged picture compares by pointer.
    Picture(u32, u32, Arc<[u8]>),
}

/// A row of an item's menu (submenus flattened, `depth` levels in).
#[derive(Debug, Clone, PartialEq)]
pub struct MenuRow {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    /// A submenu's title (its rows follow, one level deeper).
    pub header: bool,
    pub depth: u32,
    /// Some for check and radio items.
    pub checked: Option<bool>,
}

#[derive(Debug)]
pub enum Event {
    /// The items to show, in the order they came.
    Items(Vec<TrayItem>),
    /// The menu asked for with [`Cmd::Menu`] (or a click on a menu-only item).
    Menu { key: String, rows: Vec<MenuRow> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// A left click: the item's main action, or its menu when it has only a menu.
    Activate(String),
    /// A middle click.
    Secondary(String),
    /// Wheel steps over the item (positive: down).
    Scroll(String, i32),
    /// The item's menu (answered with [`Event::Menu`]).
    Menu(String),
    /// A menu row clicked.
    Clicked(String, i32),
}

/// The running tray; dropping it ends the thread.
pub struct Tray {
    cmds: mpsc::UnboundedSender<Cmd>,
}

impl Tray {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmds.unbounded_send(cmd);
    }
}

/// Start the tray thread; None when it cannot start.
pub fn start(tx: Sender<Event>) -> Option<Tray> {
    let (cmds, rx) = mpsc::unbounded::<Cmd>();
    let spawned = std::thread::Builder::new()
        .name("jantar-tray".into())
        .spawn(move || zbus::block_on(run(tx, rx)));
    match spawned {
        Ok(_) => Some(Tray { cmds }),
        Err(e) => {
            log::error!("tray: cannot start a thread: {e}");
            None
        }
    }
}

/// `org.kde.StatusNotifierWatcher`, served when no other program is the watcher.
struct Watcher {
    /// Items registered with this watcher, to the tray loop.
    tx: mpsc::UnboundedSender<String>,
    items: Arc<Mutex<Vec<String>>>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: &str, #[zbus(header)] hdr: Header<'_>) {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        // A path alone (libappindicator) belongs to the caller; a bus name has its item at
        // the usual path.
        let key = if service.starts_with('/') {
            format!("{sender}{service}")
        } else {
            format!("{service}/StatusNotifierItem")
        };
        let _ = self.tx.unbounded_send(key);
    }

    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().map(|v| v.clone()).unwrap_or_default()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// An item followed.
struct Item {
    /// The bus name it was registered with, its unique name (signals come from it) and
    /// its object path.
    bus: String,
    unique: String,
    path: String,
    view: TrayItem,
    menu: Option<String>,
    /// "Passive" items are not shown.
    passive: bool,
}

enum Input {
    Msg(zbus::Result<zbus::Message>),
    Cmd(Option<Cmd>),
    Register(String),
}

struct Host {
    conn: Connection,
    tx: Sender<Event>,
    items: Vec<Item>,
    /// The list the watcher object serves, and whether this is the watcher (owns the name).
    list: Arc<Mutex<Vec<String>>>,
    is_watcher: bool,
    last: Vec<TrayItem>,
    /// Icon files found in items' own icon directories, by (directory, name): an item
    /// that changes its icon often does not walk its directory each time.
    own_icons: Mutex<HashMap<(String, String), PathBuf>>,
}

async fn run(tx: Sender<Event>, mut cmds: mpsc::UnboundedReceiver<Cmd>) {
    let conn = zbus::connection::Builder::session()
        .method_timeout(TIMEOUT)
        .build()
        .await;
    let conn = match conn {
        Ok(c) => c,
        Err(e) => {
            log::warn!("tray: no session bus ({e})");
            return;
        }
    };
    let (internal_tx, internal_rx) = mpsc::unbounded::<String>();
    let served = Arc::new(Mutex::new(Vec::new()));
    let watcher = Watcher {
        tx: internal_tx,
        items: served.clone(),
    };
    let mut is_watcher = false;
    if conn.object_server().at(WATCHER_PATH, watcher).await.is_ok() {
        // Never take the name from another watcher.
        match crate::bus::own_name(&conn, WATCHER).await {
            Ok(true) => is_watcher = true,
            Ok(false) => log::info!("tray: another program is the watcher, Jantar is a host"),
            Err(e) => log::warn!("tray: cannot take {WATCHER}: {e}"),
        }
    }
    let host = host_name();
    if !matches!(crate::bus::own_name(&conn, &host).await, Ok(true)) {
        log::warn!("tray: cannot take {host}");
    }

    let signals = || MatchRule::builder().msg_type(MsgType::Signal);
    let rules = [
        signals().interface(ITEM).build().ok(),
        signals()
            .sender("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .build()
            .ok(),
        // Another watcher's signals (when Jantar is only a host).
        (!is_watcher)
            .then(|| signals().interface(WATCHER).build().ok())
            .flatten(),
    ];
    let mut streams = Vec::new();
    for r in rules.into_iter().flatten() {
        match MessageStream::for_match_rule(r, &conn, None).await {
            Ok(s) => streams.push(s),
            Err(e) => log::warn!("tray: cannot follow the items' changes: {e}"),
        }
    }
    let mut host = Host {
        conn,
        tx,
        items: Vec::new(),
        list: served,
        is_watcher,
        last: Vec::new(),
        own_icons: Mutex::new(HashMap::new()),
    };
    if is_watcher {
        log::info!("tray: serving {WATCHER}");
        host.emit_host_registered().await;
    } else {
        host.adopt_registered().await;
    }

    let msgs = stream::select_all(streams).map(Input::Msg);
    let internal = internal_rx.map(Input::Register);
    let mut inputs = stream::select(msgs, internal);
    loop {
        // Commands first: the end of the channel ends the thread.
        let input = futures_util::future::select(cmds.next(), inputs.next()).await;
        let input = match input {
            futures_util::future::Either::Left((cmd, _)) => Input::Cmd(cmd),
            futures_util::future::Either::Right((Some(i), _)) => i,
            futures_util::future::Either::Right((None, _)) => Input::Cmd(cmds.next().await),
        };
        match input {
            Input::Cmd(None) => break,
            Input::Cmd(Some(cmd)) => host.command(cmd).await,
            Input::Register(key) => host.register(key).await,
            Input::Msg(Ok(msg)) => host.signal(&msg).await,
            Input::Msg(Err(_)) => {}
        }
        host.publish();
    }
    log::info!("tray: stopped");
}

impl Host {
    /// An item announced itself (to this watcher or another one).
    async fn register(&mut self, key: String) {
        if self.items.iter().any(|i| i.view.key == key) {
            return;
        }
        if self.items.len() >= MAX_ITEMS {
            log::warn!("tray: more than {MAX_ITEMS} items, {key} not shown");
            return;
        }
        let Some((bus, path)) = split_key(&key) else {
            log::debug!("tray: bad item {key:?}");
            return;
        };
        let unique = if bus.starts_with(':') {
            Some(bus.to_owned())
        } else {
            self.owner(bus).await
        };
        let Some(unique) = unique else {
            log::debug!("tray: {bus} is not on the bus");
            return;
        };
        let mut item = Item {
            bus: bus.to_owned(),
            unique,
            path: path.to_owned(),
            view: TrayItem {
                key: key.clone(),
                title: String::new(),
                icon: Icon::None,
                item_is_menu: false,
            },
            menu: None,
            passive: false,
        };
        if !self.read(&mut item).await {
            log::debug!("tray: {key} does not answer");
            return;
        }
        log::debug!("tray: item {key} ({:?})", item.view.title);
        self.items.push(item);
        if let Ok(mut l) = self.list.lock() {
            l.push(key.clone());
        }
        if self.is_watcher
            && let Ok(e) = SignalEmitter::new(&self.conn, WATCHER_PATH)
        {
            let _ = Watcher::status_notifier_item_registered(&e, &key).await;
        }
    }

    async fn unregister(&mut self, gone: impl Fn(&Item) -> bool) {
        let (gone, kept): (Vec<Item>, Vec<Item>) =
            std::mem::take(&mut self.items).into_iter().partition(gone);
        self.items = kept;
        for item in gone {
            log::debug!("tray: item {} gone", item.view.key);
            if let Ok(mut l) = self.list.lock() {
                l.retain(|k| *k != item.view.key);
            }
            if self.is_watcher
                && let Ok(e) = SignalEmitter::new(&self.conn, WATCHER_PATH)
            {
                let _ = Watcher::status_notifier_item_unregistered(&e, &item.view.key).await;
            }
        }
    }

    /// The items another watcher already knows.
    async fn adopt_registered(&mut self) {
        let reply = self
            .conn
            .call_method(
                Some(WATCHER),
                WATCHER_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(WATCHER, "RegisteredStatusNotifierItems"),
            )
            .await;
        let items = reply
            .ok()
            .and_then(|m| m.body().deserialize::<OwnedVariant>().ok())
            .and_then(|v| Vec::<String>::try_from(v).ok())
            .unwrap_or_default();
        let host = host_name();
        let _ = self
            .conn
            .call_method(
                Some(WATCHER),
                WATCHER_PATH,
                Some(WATCHER),
                "RegisterStatusNotifierHost",
                &host,
            )
            .await;
        for key in items {
            self.register(key).await;
        }
    }

    async fn take_watcher(&mut self) {
        match crate::bus::own_name(&self.conn, WATCHER).await {
            Ok(true) => {
                log::info!("tray: the other watcher left, serving {WATCHER}");
                self.is_watcher = true;
                self.emit_host_registered().await;
            }
            // Another program was quicker.
            Ok(false) => {}
            Err(e) => log::warn!("tray: cannot take {WATCHER}: {e}"),
        }
    }

    async fn emit_host_registered(&self) {
        if let Ok(e) = SignalEmitter::new(&self.conn, WATCHER_PATH) {
            let _ = Watcher::status_notifier_host_registered(&e).await;
        }
    }

    async fn owner(&self, bus: &str) -> Option<String> {
        let reply = self
            .conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetNameOwner",
                &bus,
            )
            .await
            .ok()?;
        reply.body().deserialize::<String>().ok()
    }

    /// `name`'s file in `dir` (an item's own icon directory), looked up once it exists:
    /// a miss is not kept, the app may write the file just after registering.
    fn own_icon(&self, dir: String, name: &str) -> Option<PathBuf> {
        let mut cache = self.own_icons.lock().ok()?;
        let key = (dir, name.to_owned());
        if let Some(found) = cache.get(&key) {
            return Some(found.clone());
        }
        let found = in_dir(Path::new(&key.0), name, 0)?;
        // Bounded: items and their icons are few, but a misbehaving one could vary names.
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, found.clone());
        Some(found)
    }

    /// Read an item's properties; false when it does not answer.
    async fn read(&self, item: &mut Item) -> bool {
        let reply = self
            .conn
            .call_method(
                Some(item.bus.as_str()),
                item.path.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &ITEM,
            )
            .await;
        let Ok(props) = reply
            .ok()
            .and_then(|m| m.body().deserialize::<HashMap<String, OwnedVariant>>().ok())
            .ok_or(())
        else {
            return false;
        };
        let text = |k: &str| {
            props
                .get(k)
                .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                .filter(|s| !s.is_empty())
        };
        let status = text("Status").unwrap_or_default();
        let attention = status == "NeedsAttention";
        let picture = |k: &str| props.get(k).and_then(|v| best_picture(v.try_clone().ok()?));
        let named = |k: &str| {
            text(k).map(|n| {
                let file = text("IconThemePath").and_then(|d| self.own_icon(d, &n));
                Icon::Name(n, file)
            })
        };
        let icon = if attention {
            named("AttentionIconName").or_else(|| picture("AttentionIconPixmap"))
        } else {
            None
        }
        .or_else(|| named("IconName"))
        .or_else(|| picture("IconPixmap"))
        .unwrap_or_default();
        let title = text("Title")
            .or_else(|| text("Id"))
            .unwrap_or_else(|| item.view.key.clone());
        item.view.title = title;
        item.view.icon = icon;
        item.view.item_is_menu = props
            .get("ItemIsMenu")
            .and_then(|v| bool::try_from(&**v).ok())
            .unwrap_or(false);
        item.menu = props.get("Menu").and_then(|v| match &**v {
            Variant::ObjectPath(p) if p.as_str() != "/" => Some(p.to_string()),
            // Some programs send the path as a string.
            Variant::Str(s) if s.starts_with('/') && s.as_str() != "/" => Some(s.to_string()),
            _ => None,
        });
        item.passive = status == "Passive";
        true
    }

    async fn signal(&mut self, msg: &zbus::Message) {
        let hdr = msg.header();
        let (Some(iface), Some(member)) = (hdr.interface(), hdr.member()) else {
            return;
        };
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        match (iface.as_str(), member.as_str()) {
            ("org.freedesktop.DBus", "NameOwnerChanged") => {
                let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else {
                    return;
                };
                if name == WATCHER && !self.is_watcher {
                    if new.is_empty() {
                        // The other watcher left: this one takes over (items register
                        // again with the new owner of the name).
                        self.take_watcher().await;
                    } else {
                        // A new watcher: tell it about this host and take its items.
                        self.adopt_registered().await;
                    }
                } else if new.is_empty() {
                    self.unregister(|i| i.unique == name || i.bus == name).await;
                }
            }
            // The tooltip is not shown.
            (ITEM, "NewToolTip") => {}
            (ITEM, _) => {
                let path = hdr.path().map(|p| p.to_string()).unwrap_or_default();
                let mut items = std::mem::take(&mut self.items);
                for item in items.iter_mut().filter(|i| i.unique == sender && i.path == path) {
                    self.read(item).await;
                }
                self.items = items;
            }
            (WATCHER, "StatusNotifierItemRegistered") => {
                if let Ok(key) = msg.body().deserialize::<String>() {
                    self.register(key).await;
                }
            }
            (WATCHER, "StatusNotifierItemUnregistered") => {
                if let Ok(key) = msg.body().deserialize::<String>() {
                    self.unregister(|i| i.view.key == key).await;
                }
            }
            _ => {}
        }
    }

    async fn command(&mut self, cmd: Cmd) {
        let key = match &cmd {
            Cmd::Activate(k) | Cmd::Secondary(k) | Cmd::Scroll(k, _) | Cmd::Menu(k) | Cmd::Clicked(k, _) => k,
        };
        let Some(item) = self.items.iter().find(|i| &i.view.key == key) else {
            return;
        };
        let (bus, path, menu) = (item.bus.clone(), item.path.clone(), item.menu.clone());
        let call = |method: &'static str, body: (i32, i32)| {
            let (conn, bus, path) = (self.conn.clone(), bus.clone(), path.clone());
            async move {
                conn.call_method(Some(bus.as_str()), path.as_str(), Some(ITEM), method, &body)
                    .await
            }
        };
        match cmd {
            Cmd::Activate(key) => {
                let only_menu = item.view.item_is_menu && menu.is_some();
                // libappindicator items have no Activate: their menu instead.
                if only_menu || call("Activate", (0, 0)).await.is_err() {
                    self.menu(key, menu.as_deref(), &bus, &path).await;
                }
            }
            Cmd::Secondary(_) => {
                let _ = call("SecondaryActivate", (0, 0)).await;
            }
            Cmd::Scroll(_, steps) => {
                // Wheel up is a positive delta in the protocol (as in KDE's tray).
                let _ = self
                    .conn
                    .call_method(
                        Some(bus.as_str()),
                        path.as_str(),
                        Some(ITEM),
                        "Scroll",
                        &(-steps * 120, "vertical"),
                    )
                    .await;
            }
            Cmd::Menu(key) => self.menu(key, menu.as_deref(), &bus, &path).await,
            Cmd::Clicked(_, id) => {
                let Some(menu) = menu else { return };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as u32)
                    .unwrap_or(0);
                let sent = self
                    .conn
                    .call_method(
                        Some(bus.as_str()),
                        menu.as_str(),
                        Some(MENU),
                        "Event",
                        &(id, "clicked", Variant::from(0i32), now),
                    )
                    .await;
                if let Err(e) = sent {
                    log::debug!("tray: menu click on {bus}: {e}");
                }
            }
        }
    }

    /// Fetch the item's menu and send it to the shell; without a dbusmenu, ask the item to
    /// show its own (ContextMenu).
    async fn menu(&self, key: String, menu: Option<&str>, bus: &str, path: &str) {
        let Some(menu) = menu else {
            let _ = self
                .conn
                .call_method(Some(bus), path, Some(ITEM), "ContextMenu", &(0i32, 0i32))
                .await;
            return;
        };
        let _ = self
            .conn
            .call_method(Some(bus), menu, Some(MENU), "AboutToShow", &0i32)
            .await;
        let reply = self
            .conn
            .call_method(
                Some(bus),
                menu,
                Some(MENU),
                "GetLayout",
                &(0i32, -1i32, Vec::<&str>::new()),
            )
            .await;
        let layout = match reply {
            Ok(m) => m
                .body()
                .deserialize::<(u32, (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>))>(),
            Err(e) => {
                log::debug!("tray: no menu from {bus}: {e}");
                return;
            }
        };
        let rows = match layout {
            Ok((_, (_, _, children))) => {
                let mut rows = Vec::new();
                for child in &children {
                    flatten(child, 0, &mut rows);
                }
                rows
            }
            Err(e) => {
                log::debug!("tray: bad menu from {bus}: {e}");
                return;
            }
        };
        let _ = self.tx.send(Event::Menu { key, rows });
    }

    /// Send the items when they changed.
    fn publish(&mut self) {
        let now: Vec<TrayItem> = self
            .items
            .iter()
            .filter(|i| !i.passive)
            .map(|i| i.view.clone())
            .collect();
        if now != self.last {
            self.last = now.clone();
            let _ = self.tx.send(Event::Items(now));
        }
    }
}

/// `name.png` or `name.svg` in `dir` or (a few levels) below it.
fn in_dir(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    for ext in ["png", "svg"] {
        let p = dir.join(format!("{name}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    if depth >= 4 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    // The same choice every time (larger sizes sort after smaller ones by name only
    // roughly; any match is better than none).
    subdirs.sort();
    subdirs.iter().rev().find_map(|d| in_dir(d, name, depth + 1))
}

/// This host's bus name.
fn host_name() -> String {
    format!("org.kde.StatusNotifierHost-{}-1", std::process::id())
}

/// "bus/path" → (bus, "/path").
fn split_key(key: &str) -> Option<(&str, &str)> {
    let i = key.find('/')?;
    let (bus, path) = key.split_at(i);
    (!bus.is_empty() && path.len() > 1).then_some((bus, path))
}

/// The largest of an item's pictures (a(iiay): width, height, ARGB32 in network byte
/// order) up to [`MAX_PICTURE`], as RGBA.
fn best_picture(v: OwnedVariant) -> Option<Icon> {
    let pictures = Vec::<(i32, i32, Vec<u8>)>::try_from(v).ok()?;
    let (w, h, data) = pictures
        .into_iter()
        .filter(|(w, h, d)| {
            *w > 0 && *h > 0 && *w <= MAX_PICTURE && *h <= MAX_PICTURE && d.len() == (*w * *h * 4) as usize
        })
        .max_by_key(|(w, h, _)| w * h)?;
    let rgba: Vec<u8> = data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[a, r, g, b]| [*r, *g, *b, *a])
        .collect();
    Some(Icon::Picture(w as u32, h as u32, rgba.into()))
}

/// A dbusmenu layout node ((ia{sv}av) in a variant) into rows.
fn flatten(node: &OwnedVariant, depth: u32, rows: &mut Vec<MenuRow>) {
    // Children of children come wrapped in a variant (av of av).
    let mut node: &Variant<'_> = node;
    while let Variant::Variant(inner) = node {
        node = inner;
    }
    let Variant::Structure(s) = node else { return };
    let [Variant::I32(id), Variant::Dict(props), Variant::Array(children)] = s.fields() else {
        return;
    };
    // a{sv}: the values come wrapped in variants.
    let get = |k: &str| {
        props.iter().find_map(|(key, v)| match (key, v) {
            (Variant::Str(key), Variant::Variant(v)) if key.as_str() == k => Some((**v).clone()),
            (Variant::Str(key), v) if key.as_str() == k => Some(v.clone()),
            _ => None,
        })
    };
    let text = |k: &str| match get(k) {
        Some(Variant::Str(s)) => Some(s.to_string()),
        _ => None,
    };
    let flag = |k: &str, default: bool| match get(k) {
        Some(Variant::Bool(b)) => b,
        _ => default,
    };
    if !flag("visible", true) || depth > 4 || rows.len() >= 200 {
        return;
    }
    let separator = text("type").as_deref() == Some("separator");
    let checked = match (text("toggle-type").as_deref(), get("toggle-state")) {
        (Some("checkmark" | "radio"), Some(Variant::I32(state))) => Some(state == 1),
        (Some("checkmark" | "radio"), _) => Some(false),
        _ => None,
    };
    let submenu = !children.inner().is_empty() || text("children-display").as_deref() == Some("submenu");
    rows.push(MenuRow {
        id: *id,
        label: mnemonic(&text("label").unwrap_or_default()),
        enabled: flag("enabled", true),
        separator,
        header: submenu,
        depth,
        checked,
    });
    for child in children.inner() {
        if let Ok(child) = OwnedVariant::try_from(child.clone()) {
            flatten(&child, depth + 1, rows);
        }
    }
}

/// A label without its access-key marks ("_File" → "File", "a__b" → "a_b").
fn mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_split_into_bus_and_path() {
        assert_eq!(
            split_key(":1.42/org/ayatana/NotificationItem/x"),
            Some((":1.42", "/org/ayatana/NotificationItem/x"))
        );
        assert_eq!(
            split_key("org.kde.StatusNotifierItem-12-1/StatusNotifierItem"),
            Some(("org.kde.StatusNotifierItem-12-1", "/StatusNotifierItem"))
        );
        assert_eq!(split_key("nopath"), None);
        assert_eq!(split_key(":1.4/"), None);
    }

    #[test]
    fn access_keys_are_removed() {
        assert_eq!(mnemonic("_Quit"), "Quit");
        assert_eq!(mnemonic("snake__case"), "snake_case");
    }
}
