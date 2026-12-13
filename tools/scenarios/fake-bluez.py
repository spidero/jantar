#!/usr/bin/env python3
"""A stand-in for BlueZ, for the Bluetooth scenario (run it on a private bus given to
the shell as the system bus).

    fake-bluez.py LOG

One adapter (hci0, powered) with a paired, connected "Headphones" (battery 80%) and a
paired "Mouse". StartDiscovery finds a "Speaker" (pairs without a code) and a "Keyboard"
(its pairing fails, as one that needs a code would). Calls go to LOG."""
import sys

from gi.repository import Gio, GLib

LOG = sys.argv[1]
ROOT = "/"
HCI = "/org/bluez/hci0"
A = "org.bluez.Adapter1"
DEV = "org.bluez.Device1"
BAT = "org.bluez.Battery1"
PROPS = "org.freedesktop.DBus.Properties"
XML = """<node>
<interface name="org.freedesktop.DBus.ObjectManager">
  <method name="GetManagedObjects"><arg type="a{oa{sa{sv}}}" direction="out"/></method>
  <signal name="InterfacesAdded"><arg type="o"/><arg type="a{sa{sv}}"/></signal>
  <signal name="InterfacesRemoved"><arg type="o"/><arg type="as"/></signal>
</interface>
<interface name="org.freedesktop.DBus.Properties">
  <method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
  <method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method>
  <method name="Set"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/></method>
  <signal name="PropertiesChanged"><arg type="s"/><arg type="a{sv}"/><arg type="as"/></signal>
</interface>
<interface name="org.bluez.Adapter1">
  <method name="StartDiscovery"/>
  <method name="StopDiscovery"/>
  <method name="RemoveDevice"><arg type="o" direction="in"/></method>
</interface>
<interface name="org.bluez.Device1">
  <method name="Pair"/>
  <method name="Connect"/>
  <method name="Disconnect"/>
</interface>
</node>"""
NODE = Gio.DBusNodeInfo.new_for_xml(XML)
IFACES = {i.name: i for i in NODE.interfaces}
adapter = {"Powered": True, "Discovering": False, "Name": "test"}
# name -> properties
devices = {
    "Headphones": {"Paired": True, "Connected": True, "Icon": "audio-headphones", "RSSI": -50, "Battery": 80},
    "Mouse": {"Paired": True, "Connected": False, "Icon": "input-mouse", "RSSI": -70},
}
FOUND = {
    "Speaker": {"Paired": False, "Connected": False, "Icon": "audio-speakers", "RSSI": -40},
    "Keyboard": {"Paired": False, "Connected": False, "Icon": "input-keyboard", "RSSI": -60},
}
regs = {}
TYPES = {"Powered": "b", "Discovering": "b", "Paired": "b", "Connected": "b", "Trusted": "b",
         "Name": "s", "Alias": "s", "Icon": "s", "RSSI": "n"}


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def path(name):
    return HCI + "/dev_" + name


def dev_props(name):
    d = devices[name]
    out = {"Adapter": GLib.Variant("o", HCI), "Name": GLib.Variant("s", name),
           "Alias": GLib.Variant("s", name)}
    for k in ("Paired", "Connected", "Icon", "RSSI"):
        out[k] = GLib.Variant(TYPES[k], d[k])
    return out


def ifaces_of(name):
    out = {DEV: dev_props(name)}
    if "Battery" in devices[name]:
        out[BAT] = {"Percentage": GLib.Variant("y", devices[name]["Battery"])}
    return out


def adapter_props():
    return {k: GLib.Variant(TYPES[k], v) for k, v in adapter.items()}


def objects():
    out = {HCI: {A: adapter_props()}}
    for name in devices:
        out[path(name)] = ifaces_of(name)
    return out


def changed(at, iface, props):
    bus.emit_signal(None, at, PROPS, "PropertiesChanged",
                    GLib.Variant("(sa{sv}as)", (iface, {k: GLib.Variant(TYPES[k], v) for k, v in props.items()}, [])))


def set_dev(name, **props):
    devices[name].update(props)
    changed(path(name), DEV, props)


def add(name, props):
    devices[name] = dict(props)
    regs[name] = [bus.register_object(path(name), IFACES[i], call, None, None) for i in (DEV, PROPS)]
    bus.emit_signal(None, ROOT, "org.freedesktop.DBus.ObjectManager", "InterfacesAdded",
                    GLib.Variant("(oa{sa{sv}})", (path(name), ifaces_of(name))))


def remove(name):
    devices.pop(name, None)
    for r in regs.pop(name, []):
        bus.unregister_object(r)
    bus.emit_signal(None, ROOT, "org.freedesktop.DBus.ObjectManager", "InterfacesRemoved",
                    GLib.Variant("(oas)", (path(name), [DEV, PROPS])))


def call(_c, _sender, at, iface, method, params, inv):
    name = at.rsplit("dev_", 1)[-1] if "/dev_" in at else None
    if method == "GetManagedObjects":
        return inv.return_value(GLib.Variant("(a{oa{sa{sv}}})", (objects(),)))
    if method == "Set":
        _iface, prop, value = params.unpack()
        log(f"set {name or 'adapter'} {prop} {value}")
        inv.return_value(None)
        if name is None:
            adapter[prop] = value
            changed(HCI, A, {prop: value})
            if prop == "Powered" and not value and adapter["Discovering"]:
                adapter["Discovering"] = False
                changed(HCI, A, {"Discovering": False})
        elif prop != "Trusted":
            set_dev(name, **{prop: value})
        return None
    if method in ("Get", "GetAll"):
        props = adapter_props() if name is None else dev_props(name)
        if method == "GetAll":
            return inv.return_value(GLib.Variant("(a{sv})", (props,)))
        return inv.return_value(GLib.Variant("(v)", (props[params.unpack()[1]],)))
    log(method if name is None else f"{method} {name}")
    if method == "StartDiscovery":
        if not adapter["Powered"]:
            return inv.return_dbus_error("org.bluez.Error.NotReady", "Resource Not Ready")
        adapter["Discovering"] = True
        changed(HCI, A, {"Discovering": True})
        for n, p in FOUND.items():
            if n not in devices:
                GLib.timeout_add(300, lambda n=n, p=p: add(n, p) and False)
    elif method == "StopDiscovery":
        adapter["Discovering"] = False
        changed(HCI, A, {"Discovering": False})
    elif method == "RemoveDevice":
        gone = params.unpack()[0].rsplit("dev_", 1)[-1]
        log(f"removed {gone}")
        inv.return_value(None)
        return remove(gone)
    elif method == "Pair":
        if name == "Keyboard":
            return inv.return_dbus_error("org.bluez.Error.AuthenticationFailed", "Authentication Failed")
        set_dev(name, Paired=True)
    elif method == "Connect":
        set_dev(name, Connected=True)
    elif method == "Disconnect":
        set_dev(name, Connected=False)
    inv.return_value(None)


def on_bus(conn, _name):
    global bus
    bus = conn
    conn.register_object(ROOT, IFACES["org.freedesktop.DBus.ObjectManager"], call, None, None)
    for i in (A, PROPS):
        conn.register_object(HCI, IFACES[i], call, None, None)
    for name in list(devices):
        regs[name] = [conn.register_object(path(name), IFACES[i], call, None, None) for i in (DEV, PROPS)]
    log("ready")


Gio.bus_own_name(Gio.BusType.SESSION, "org.bluez", 0, on_bus, None, None)
GLib.MainLoop().run()
