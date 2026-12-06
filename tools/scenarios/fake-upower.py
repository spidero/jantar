#!/usr/bin/env python3
"""A stand-in for UPower's display device and power-profiles-daemon, for the battery
scenario (run it on a private bus given to the shell as the system bus).

    fake-upower.py LOG STATE

STATE holds "percent state seconds" (UPower's state numbers: 1 charging, 2 discharging,
4 full); on SIGHUP it is read again and the change signalled. Profile changes (Set of
ActiveProfile, e.g. by powerprofilesctl) are written to LOG."""
import signal
import sys

from gi.repository import Gio, GLib

LOG, STATE = sys.argv[1], sys.argv[2]
DISPLAY = "/org/freedesktop/UPower/devices/DisplayDevice"
PROFILES_PATH = "/org/freedesktop/UPower/PowerProfiles"
XML = """<node>
<interface name="org.freedesktop.UPower.Device">
  <property name="Type" type="u" access="read"/>
  <property name="IsPresent" type="b" access="read"/>
  <property name="Percentage" type="d" access="read"/>
  <property name="State" type="u" access="read"/>
  <property name="TimeToEmpty" type="x" access="read"/>
  <property name="TimeToFull" type="x" access="read"/>
</interface>
<interface name="org.freedesktop.UPower.PowerProfiles">
  <property name="ActiveProfile" type="s" access="readwrite"/>
  <property name="Profiles" type="aa{sv}" access="read"/>
</interface>
</node>"""
node = Gio.DBusNodeInfo.new_for_xml(XML)
state = {"profile": "balanced"}


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def load():
    percent, st, seconds = open(STATE).read().split()
    state.update(percent=float(percent), state=int(st), seconds=int(seconds))


def device_props():
    s = state["state"]
    return {
        "Type": GLib.Variant("u", 2),
        "IsPresent": GLib.Variant("b", True),
        "Percentage": GLib.Variant("d", state["percent"]),
        "State": GLib.Variant("u", s),
        "TimeToEmpty": GLib.Variant("x", state["seconds"] if s == 2 else 0),
        "TimeToFull": GLib.Variant("x", state["seconds"] if s == 1 else 0),
    }


def profile_props():
    names = ["power-saver", "balanced", "performance"]
    return {
        "ActiveProfile": GLib.Variant("s", state["profile"]),
        "Profiles": GLib.Variant("aa{sv}", [{"Profile": GLib.Variant("s", n)} for n in names]),
    }


def get(conn, sender, path, iface, prop):
    props = device_props() if path == DISPLAY else profile_props()
    return props[prop]


def set_(conn, sender, path, iface, prop, value):
    state["profile"] = value.unpack()
    log("ActiveProfile " + state["profile"])
    emit(conn, PROFILES_PATH, iface, {"ActiveProfile": value})
    return True


def emit(conn, path, iface, changed):
    conn.emit_signal(None, path, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                     GLib.Variant("(sa{sv}as)", (iface, changed, [])))


def on_bus(conn, _name):
    conn.register_object(DISPLAY, node.interfaces[0], None, get, None)
    conn.register_object(PROFILES_PATH, node.interfaces[1], None, get, set_)

    def reload():
        load()
        emit(conn, DISPLAY, "org.freedesktop.UPower.Device", device_props())
        log("state %s" % open(STATE).read().strip())
        return True

    GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGHUP, reload)


def on_name(_conn, name):
    log("owned " + name)


load()
Gio.bus_own_name(Gio.BusType.SESSION, "org.freedesktop.UPower", 0, on_bus, on_name, None)
Gio.bus_own_name(Gio.BusType.SESSION, "org.freedesktop.UPower.PowerProfiles", 0, None, on_name, None)
GLib.MainLoop().run()
