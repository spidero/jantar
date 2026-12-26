#!/usr/bin/env python3
"""A stand-in for the desktop portal's file chooser, for scenarios (run it on the
scenario's session bus).

    fake-portal.py LOG FILE...

Each OpenFile answers with the next FILE (then "cancelled" once they run out). The
dialog's title and filters go to LOG."""
import sys

from gi.repository import Gio, GLib

LOG = sys.argv[1]
FILES = list(sys.argv[2:])
NAME = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
XML = """<node>
<interface name="org.freedesktop.portal.FileChooser">
  <method name="OpenFile">
    <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/>
    <arg type="o" direction="out"/>
  </method>
</interface>
</node>"""
IFACE = Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0]


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def call(conn, sender, _path, _iface, method, params, inv):
    _parent, title, options = params.unpack()
    token = options.get("handle_token", "t")
    request = "%s/request/%s/%s" % (PATH, sender.lstrip(":").replace(".", "_"), token)
    globs = [g for _name, patterns in options.get("filters", []) for _kind, g in patterns]
    log("pick %s [%s]" % (title, " ".join(globs)))
    inv.return_value(GLib.Variant("(o)", (request,)))
    if FILES:
        answer = (0, {"uris": GLib.Variant("as", [Gio.File.new_for_path(FILES.pop(0)).get_uri()])})
    else:
        answer = (1, {})

    def respond():
        conn.emit_signal(sender, request, "org.freedesktop.portal.Request", "Response",
                         GLib.Variant("(ua{sv})", answer))
        return False

    GLib.timeout_add(200, respond)


def on_bus(conn, _name):
    conn.register_object(PATH, IFACE, call, None, None)
    log("ready")


Gio.bus_own_name(Gio.BusType.SESSION, NAME, 0, on_bus, None, None)
GLib.MainLoop().run()
