#!/usr/bin/env python3
"""A stand-in for systemd-logind's sleep announcements, for the sleep and power scenarios
(run it on a private bus given to the shell as the system bus).

    fake-logind.py LOG

Inhibit(...) hands out the write end of a pipe and logs "inhibit WHAT MODE". On SIGHUP
it announces sleep (PrepareForSleep true), logs "released after N ms" when every
inhibitor fd is closed (or "not released" after 5 s, like logind's delay limit), then
announces the wake-up (PrepareForSleep false). On SIGUSR1 a program blocks idleness
(BlockInhibited "idle:sleep"), on SIGUSR2 it no longer does."""
import os
import signal
import sys
import time

from gi.repository import Gio, GLib

LOG = sys.argv[1]
PATH = "/org/freedesktop/login1"
IFACE = "org.freedesktop.login1.Manager"
XML = """<node><interface name="org.freedesktop.login1.Manager">
  <method name="Inhibit">
    <arg name="what" type="s" direction="in"/><arg name="who" type="s" direction="in"/>
    <arg name="why" type="s" direction="in"/><arg name="mode" type="s" direction="in"/>
    <arg name="fd" type="h" direction="out"/>
  </method>
  <method name="Suspend"><arg name="interactive" type="b" direction="in"/></method>
  <method name="Reboot"><arg name="interactive" type="b" direction="in"/></method>
  <method name="PowerOff"><arg name="interactive" type="b" direction="in"/></method>
  <property name="BlockInhibited" type="s" access="read"/>
  <signal name="PrepareForSleep"><arg name="start" type="b"/></signal>
</interface></node>"""
node = Gio.DBusNodeInfo.new_for_xml(XML)
blocked = ""  # BlockInhibited
held = []  # read ends of the inhibitor pipes


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def call(conn, sender, path, iface, method, params, invocation):
    if method != "Inhibit":
        log("call %s %s" % (method, str(params.unpack()[0]).lower()))
        invocation.return_value(None)
        return
    what, _who, _why, mode = params.unpack()
    r, w = os.pipe()
    held.append(r)
    log("inhibit %s %s" % (what, mode))
    fds = Gio.UnixFDList.new_from_array([w])
    invocation.return_value_with_unix_fd_list(GLib.Variant("(h)", (0,)), fds)


def on_bus(conn, _name):
    conn.register_object(PATH, node.interfaces[0], call, lambda *_: GLib.Variant("s", blocked), None)

    def block(what):
        global blocked
        blocked = what
        changed = GLib.Variant("(sa{sv}as)", (IFACE, {"BlockInhibited": GLib.Variant("s", what)}, []))
        conn.emit_signal(None, PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged", changed)
        log("blocked '%s'" % what)
        return True

    GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR1, block, "idle:sleep")
    GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR2, block, "")

    def announce(start):
        conn.emit_signal(None, PATH, IFACE, "PrepareForSleep", GLib.Variant("(b)", (start,)))

    def sleep():
        fds = list(held)
        held.clear()
        t0 = time.monotonic()
        announce(True)
        log("sleep announced")
        state = {"open": len(fds)}

        def closed(fd, _cond):
            os.close(fd)
            state["open"] -= 1
            if state["open"] == 0:
                log("released after %d ms" % ((time.monotonic() - t0) * 1000))
                GLib.timeout_add(300, wake)
            return False

        def limit():
            if state["open"] > 0:
                log("not released")
                wake()
            return False

        for fd in fds:
            GLib.io_add_watch(fd, GLib.IO_HUP | GLib.IO_IN, closed)
        GLib.timeout_add(5000, limit)
        return True

    def wake():
        announce(False)
        log("woke up")
        return False

    GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGHUP, sleep)


Gio.bus_own_name(Gio.BusType.SESSION, "org.freedesktop.login1", 0, on_bus,
                 lambda _c, name: log("owned " + name), None)
GLib.MainLoop().run()
