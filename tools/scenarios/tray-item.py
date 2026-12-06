#!/usr/bin/env python3
"""A StatusNotifierItem for the tray scenario: a 16x16 picture (red; green after
SecondaryActivate), a dbusmenu, and every call written to the log file given.

    tray-item.py LOG [--path] [--icon NAME] [--title TEXT]
    tray-item.py LOG --watcher

--path registers with an object path alone and has no Activate (as libappindicator
programs do); --icon gives a theme icon name instead of the picture. --watcher only
holds the org.kde.StatusNotifierWatcher name (another program being the watcher)."""
import os
import sys

from gi.repository import Gio, GLib

LOG = sys.argv[1]
PATH_ONLY = "--path" in sys.argv


def option(name, default):
    return sys.argv[sys.argv.index(name) + 1] if name in sys.argv[:-1] else default


ICON = option("--icon", "")
TITLE = option("--title", "Test item")
ITEM_PATH = "/org/ayatana/NotificationItem/test" if PATH_ONLY else "/StatusNotifierItem"
MENU_PATH = "/MenuBar"
XML = """<node>
<interface name="org.kde.StatusNotifierItem">
  <method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="SecondaryActivate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="ContextMenu"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="Scroll"><arg type="i" direction="in"/><arg type="s" direction="in"/></method>
  <property name="Id" type="s" access="read"/>
  <property name="Title" type="s" access="read"/>
  <property name="Status" type="s" access="read"/>
  <property name="IconName" type="s" access="read"/>
  <property name="IconPixmap" type="a(iiay)" access="read"/>
  <property name="Menu" type="o" access="read"/>
  <property name="ItemIsMenu" type="b" access="read"/>
  <signal name="NewIcon"/>
</interface>
<interface name="com.canonical.dbusmenu">
  <method name="GetLayout"><arg type="i" direction="in"/><arg type="i" direction="in"/>
    <arg type="as" direction="in"/><arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/></method>
  <method name="Event"><arg type="i" direction="in"/><arg type="s" direction="in"/>
    <arg type="v" direction="in"/><arg type="u" direction="in"/></method>
  <method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
</interface>
</node>"""
node = Gio.DBusNodeInfo.new_for_xml(XML)
colour = [255, 255, 0, 0]  # ARGB


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def pixmap():
    return GLib.Variant("a(iiay)", [(16, 16, bytes(colour * 256))])


def entry(i, props, children=()):
    return GLib.Variant("(ia{sv}av)", (i, props, list(children)))


def layout():
    s = GLib.Variant
    return entry(0, {"children-display": s("s", "submenu")}, [
        entry(1, {"label": s("s", "_Open")}),
        entry(2, {"type": s("s", "separator")}),
        entry(3, {"label": s("s", "Check"), "toggle-type": s("s", "checkmark"), "toggle-state": s("i", 1)}),
        entry(4, {"label": s("s", "More"), "children-display": s("s", "submenu")}, [entry(5, {"label": s("s", "Deep")})]),
        entry(7, {"label": s("s", "Hidden"), "visible": s("b", False)}),
        entry(6, {"label": s("s", "Quit")}),
    ])


def item_call(conn, sender, path, iface, method, params, inv):
    log(f"{method} {params.unpack()}")
    if method == "Activate" and PATH_ONLY:
        inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "no Activate")
        return
    if method == "SecondaryActivate":
        colour[:] = [255, 0, 255, 0]
        conn.emit_signal(None, ITEM_PATH, "org.kde.StatusNotifierItem", "NewIcon", None)
    inv.return_value(None)


def item_prop(conn, sender, path, iface, name):
    return {
        "Id": GLib.Variant("s", "test-item"),
        "Title": GLib.Variant("s", TITLE),
        "Status": GLib.Variant("s", "Active"),
        "IconName": GLib.Variant("s", ICON),
        "IconPixmap": pixmap(),
        "Menu": GLib.Variant("o", MENU_PATH),
        "ItemIsMenu": GLib.Variant("b", False),
    }[name]


def menu_call(conn, sender, path, iface, method, params, inv):
    if method == "GetLayout":
        inv.return_value(GLib.Variant.new_tuple(GLib.Variant("u", 1), layout()))
    elif method == "AboutToShow":
        inv.return_value(GLib.Variant("(b)", (False,)))
    else:
        args = params.unpack()
        log(f"Event {args[0]} {args[1]}")
        inv.return_value(None)
        if args[0] == 6:
            loop.quit()


def on_bus(conn, name):
    conn.register_object(ITEM_PATH, node.interfaces[0], item_call, item_prop, None)
    conn.register_object(MENU_PATH, node.interfaces[1], menu_call, None, None)
    service = ITEM_PATH if PATH_ONLY else name
    conn.call_sync("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher",
                   "RegisterStatusNotifierItem", GLib.Variant("(s)", (service,)), None, 0, 3000, None)
    log("registered")


loop = GLib.MainLoop()
if "--watcher" in sys.argv:
    Gio.bus_own_name(Gio.BusType.SESSION, "org.kde.StatusNotifierWatcher", 0, None,
                     lambda *_: log("watcher"), None)
    loop.run()
    sys.exit()
Gio.bus_own_name(Gio.BusType.SESSION, f"org.kde.StatusNotifierItem-{os.getpid()}-1", 0, None, on_bus, None)
GLib.timeout_add_seconds(60, loop.quit)
loop.run()
