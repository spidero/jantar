#!/usr/bin/env python3
"""A stand-in for UDisks2, for the removable disks scenario (run it on a private bus
given to the shell as the system bus).

    fake-udisks.py LOG [DEVICE]

At the start: the system disk (sda1, hidden from the user) and a card already in
(mmcblk0p1, "CARD"). SIGUSR1 plugs in a USB stick (sdb1, "STICK"), SIGHUP plugs it in
mounted already (as an automounter would), SIGUSR2 pulls it out.
Mount, Unmount, PowerOff and Eject go to LOG; PowerOff takes the stick away. Mount and
Unmount say so with PropertiesChanged, as UDisks2 does.
The stick's whole device (sdb) answers OpenDevice with the file DEVICE (never a real
disk), opened for reading and writing; "open sdb MODE FLAGS" goes to LOG."""
import os
import signal
import sys

from gi.repository import Gio, GLib

LOG = sys.argv[1]
DEVICE = sys.argv[2] if len(sys.argv) > 2 else None
U = "org.freedesktop.UDisks2"
ROOT = "/org/freedesktop/UDisks2"
XML = """<node>
<interface name="org.freedesktop.DBus.ObjectManager">
  <method name="GetManagedObjects"><arg type="a{oa{sa{sv}}}" direction="out"/></method>
  <signal name="InterfacesAdded"><arg type="o"/><arg type="a{sa{sv}}"/></signal>
  <signal name="InterfacesRemoved"><arg type="o"/><arg type="as"/></signal>
</interface>
<interface name="org.freedesktop.UDisks2.Filesystem">
  <method name="Mount"><arg type="a{sv}" direction="in"/><arg type="s" direction="out"/></method>
  <method name="Unmount"><arg type="a{sv}" direction="in"/></method>
  <property name="MountPoints" type="aay" access="read"/>
</interface>
<interface name="org.freedesktop.UDisks2.Block">
  <method name="OpenDevice">
    <arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="h" direction="out"/>
  </method>
</interface>
<interface name="org.freedesktop.UDisks2.Drive">
  <method name="PowerOff"><arg type="a{sv}" direction="in"/></method>
  <method name="Eject"><arg type="a{sv}" direction="in"/></method>
  <property name="CanPowerOff" type="b" access="read"/>
  <property name="Ejectable" type="b" access="read"/>
</interface>
</node>"""
NODE = Gio.DBusNodeInfo.new_for_xml(XML)
IFACES = {i.name: i for i in NODE.interfaces}
B = ROOT + "/block_devices/"
D = ROOT + "/drives/"
# block -> (drive, label, size, system, mounted at)
st = {
    "sda1": ["Internal", "root", 256_000_000_000, True, "/"],
    "mmcblk0p1": ["Card", "CARD", 32_000_000_000, False, None],
}
# drive -> (vendor, model, size)
DRIVES = {
    "Internal": ("ACME", "SSD", 256_060_514_304),
    "Card": ("", "SD Card", 31_914_983_424),
    "Stick": ("Kingston", "DataTraveler", 15_938_355_200),
}
WHOLE = "sdb"
regs = {}


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def mounts(dev):
    at = st[dev][4]
    return [list(at.encode() + b"\0")] if at else []


def drive_props(name):
    vendor, model, size = DRIVES[name]
    return {
        "Size": GLib.Variant("t", size),
        "Vendor": GLib.Variant("s", vendor),
        "Model": GLib.Variant("s", model),
        "CanPowerOff": GLib.Variant("b", name == "Stick"),
        "Ejectable": GLib.Variant("b", name == "Card"),
    }


def ifaces_of(dev):
    drive, label, size, system, _ = st[dev]
    return {
        U + ".Block": {
            "Drive": GLib.Variant("o", D + drive),
            "IdLabel": GLib.Variant("s", label),
            "Size": GLib.Variant("t", size),
            "HintSystem": GLib.Variant("b", system),
            "HintIgnore": GLib.Variant("b", False),
            "Device": GLib.Variant("ay", list(b"/dev/" + dev.encode() + b"\0")),
        },
        U + ".Filesystem": {"MountPoints": GLib.Variant("aay", mounts(dev))},
        U + ".Partition": {"Number": GLib.Variant("u", 1)},
    }


def whole_ifaces():
    return {
        U + ".Block": {
            "Drive": GLib.Variant("o", D + "Stick"),
            "IdLabel": GLib.Variant("s", ""),
            "Size": GLib.Variant("t", DRIVES["Stick"][2]),
            "HintSystem": GLib.Variant("b", False),
            "HintIgnore": GLib.Variant("b", False),
            "Device": GLib.Variant("ay", list(b"/dev/sdb\0")),
        }
    }


def objects():
    out = {}
    for dev in st:
        out[B + dev] = ifaces_of(dev)
        out[D + st[dev][0]] = {U + ".Drive": drive_props(st[dev][0])}
    if "sdb1" in st:
        out[B + WHOLE] = whole_ifaces()
    return out


def emit(member, sig, args):
    bus.emit_signal(None, ROOT, "org.freedesktop.DBus.ObjectManager", member, GLib.Variant(sig, args))


def changed(dev):
    bus.emit_signal(
        None,
        B + dev,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        GLib.Variant("(sa{sv}as)", (U + ".Filesystem", {"MountPoints": GLib.Variant("aay", mounts(dev))}, [])),
    )


def call(_c, _sender, path, iface, method, params, inv):
    name = path.rsplit("/", 1)[-1]
    if method == "GetManagedObjects":
        inv.return_value(GLib.Variant("(a{oa{sa{sv}}})", (objects(),)))
    elif method == "Mount":
        at = "/media/test/" + st[name][1]
        st[name][4] = at
        log("mount " + name)
        inv.return_value(GLib.Variant("(s)", (at,)))
        changed(name)
    elif method == "Unmount":
        st[name][4] = None
        log("unmount " + name)
        inv.return_value(None)
        changed(name)
    elif method == "OpenDevice":
        mode, options = params.unpack()
        log("open %s %s %s" % (name, mode, options.get("flags", 0)))
        if name != WHOLE or not DEVICE:
            inv.return_error_literal(Gio.dbus_error_quark(), Gio.DBusError.ACCESS_DENIED, "no device")
            return
        fd = os.open(DEVICE, os.O_RDWR)
        inv.return_value_with_unix_fd_list(GLib.Variant("(h)", (0,)), Gio.UnixFDList.new_from_array([fd]))
    elif method in ("PowerOff", "Eject"):
        log(method.lower() + " " + name)
        inv.return_value(None)
        if name == "Stick":
            unplug()
    else:
        inv.return_error_literal(Gio.dbus_error_quark(), Gio.DBusError.UNKNOWN_METHOD, method)


def get(_c, _sender, path, iface, prop):
    name = path.rsplit("/", 1)[-1]
    if iface == U + ".Drive":
        return drive_props(name)[prop]
    return GLib.Variant("aay", mounts(name))


def register(dev):
    regs[dev] = [
        bus.register_object(B + dev, IFACES[U + ".Filesystem"], call, get, None),
        bus.register_object(D + st[dev][0], IFACES[U + ".Drive"], call, get, None),
    ]


def plug(mounted=False):
    st["sdb1"] = ["Stick", "STICK", 15_931_539_456, False, "/media/test/STICK" if mounted else None]
    register("sdb1")
    regs["sdb1"].append(bus.register_object(B + WHOLE, IFACES[U + ".Block"], call, None, None))
    emit("InterfacesAdded", "(oa{sa{sv}})", (D + "Stick", {U + ".Drive": drive_props("Stick")}))
    emit("InterfacesAdded", "(oa{sa{sv}})", (B + WHOLE, whole_ifaces()))
    emit("InterfacesAdded", "(oa{sa{sv}})", (B + "sdb1", ifaces_of("sdb1")))
    log("plugged sdb1")
    return True


def unplug():
    if "sdb1" not in st:
        return True
    del st["sdb1"]
    for r in regs.pop("sdb1", []):
        bus.unregister_object(r)
    emit("InterfacesRemoved", "(oas)", (B + "sdb1", [U + ".Block", U + ".Filesystem", U + ".Partition"]))
    emit("InterfacesRemoved", "(oas)", (B + WHOLE, [U + ".Block"]))
    emit("InterfacesRemoved", "(oas)", (D + "Stick", [U + ".Drive"]))
    log("unplugged sdb1")
    return True


def on_bus(conn, _name):
    global bus
    bus = conn
    conn.register_object(ROOT, IFACES["org.freedesktop.DBus.ObjectManager"], call, None, None)
    for dev in st:
        register(dev)
    log("ready")


GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR1, plug)
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR2, unplug)
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGHUP, lambda: plug(True))
Gio.bus_own_name(Gio.BusType.SESSION, U, 0, on_bus, None, None)
GLib.MainLoop().run()
