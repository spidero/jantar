#!/usr/bin/env python3
"""A stand-in for NetworkManager with one Wi-Fi device, for the Wi-Fi scenario (run it
on a private bus given to the shell as the system bus).

    fake-nm.py LOG

In range: "Home" (saved, connected at the start), "Cafe" (open), "Neighbour" (WPA2,
password "correcthorse"), "Office" (802.1X) and a few weak ones. What the shell asks
for (scan, connect, disconnect, Wi-Fi on/off, deleted connections) goes to LOG;
passwords are written as right or wrong, never themselves."""
import sys

from gi.repository import Gio, GLib

LOG = sys.argv[1]
BASE = "/org/freedesktop/NetworkManager"
DEV = BASE + "/Devices/1"
NM = "org.freedesktop.NetworkManager"
PASSWORD = "correcthorse"
XML = """<node>
<interface name="org.freedesktop.NetworkManager">
  <method name="GetDevices"><arg type="ao" direction="out"/></method>
  <method name="ActivateConnection">
    <arg type="o" direction="in"/><arg type="o" direction="in"/><arg type="o" direction="in"/>
    <arg type="o" direction="out"/>
  </method>
  <method name="AddAndActivateConnection">
    <arg type="a{sa{sv}}" direction="in"/><arg type="o" direction="in"/><arg type="o" direction="in"/>
    <arg type="o" direction="out"/><arg type="o" direction="out"/>
  </method>
  <property name="State" type="u" access="read"/>
  <property name="PrimaryConnection" type="o" access="read"/>
  <property name="WirelessEnabled" type="b" access="readwrite"/>
</interface>
<interface name="org.freedesktop.NetworkManager.Device">
  <method name="Disconnect"/>
  <property name="DeviceType" type="u" access="read"/>
  <property name="State" type="u" access="read"/>
  <property name="StateReason" type="(uu)" access="read"/>
</interface>
<interface name="org.freedesktop.NetworkManager.Device.Wireless">
  <method name="RequestScan"><arg type="a{sv}" direction="in"/></method>
  <property name="AccessPoints" type="ao" access="read"/>
  <property name="ActiveAccessPoint" type="o" access="read"/>
</interface>
<interface name="org.freedesktop.NetworkManager.AccessPoint">
  <property name="Ssid" type="ay" access="read"/>
  <property name="Strength" type="y" access="read"/>
  <property name="Flags" type="u" access="read"/>
  <property name="WpaFlags" type="u" access="read"/>
  <property name="RsnFlags" type="u" access="read"/>
</interface>
<interface name="org.freedesktop.NetworkManager.Settings">
  <method name="ListConnections"><arg type="ao" direction="out"/></method>
</interface>
<interface name="org.freedesktop.NetworkManager.Settings.Connection">
  <method name="GetSettings"><arg type="a{sa{sv}}" direction="out"/></method>
  <method name="Delete"/>
</interface>
<interface name="org.freedesktop.NetworkManager.Connection.Active">
  <property name="State" type="u" access="read"/>
  <property name="Type" type="s" access="read"/>
  <property name="Id" type="s" access="read"/>
  <property name="Devices" type="ao" access="read"/>
</interface>
</node>"""
node = Gio.DBusNodeInfo.new_for_xml(XML)
IFACES = {i.name: i for i in node.interfaces}

PSK, EAP = 0x188, 0x200
# ssid, strength, privacy, rsn flags
APS = [
    ("Home", 82, 1, PSK),
    ("Cafe", 64, 0, 0),
    ("Neighbour", 55, 1, PSK),
    ("Office", 47, 1, EAP),
    ("Garden", 30, 1, PSK),
    ("Printer-5G", 22, 1, PSK),
    ("Library", 18, 0, 0),
    ("Bakery", 12, 1, PSK),
    ("Station", 8, 0, 0),
]
st = {
    "enabled": True,
    "device": 100,
    "reason": (100, 0),
    "active": None,  # (path, ssid, state)
    "conns": {},  # path -> ssid
    "next": 1,
}
conn_bus = None


def log(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")


def ap_path(i):
    return "%s/AccessPoint/%d" % (BASE, i + 1)


def ap_of(ssid):
    return next(i for i, a in enumerate(APS) if a[0] == ssid)


def new_path(kind):
    st["next"] += 1
    return "%s/%s/%d" % (BASE, kind, st["next"])


def emit(path, iface, changed):
    conn_bus.emit_signal(None, path, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                         GLib.Variant("(sa{sv}as)", (iface, changed, [])))


def nm_state():
    a = st["active"]
    return 70 if a and a[2] == 2 else (40 if a else 20)


def primary():
    a = st["active"]
    return a[0] if a and a[2] == 2 else "/"


def active_ap():
    a = st["active"]
    return ap_path(ap_of(a[1])) if a else "/"


def changed():
    emit(BASE, NM, {
        "State": GLib.Variant("u", nm_state()),
        "PrimaryConnection": GLib.Variant("o", primary()),
        "WirelessEnabled": GLib.Variant("b", st["enabled"]),
    })
    emit(DEV, NM + ".Device", {"State": GLib.Variant("u", st["device"])})
    emit(DEV, NM + ".Device.Wireless", {
        "ActiveAccessPoint": GLib.Variant("o", active_ap()),
        "AccessPoints": GLib.Variant("ao", aps()),
    })


def aps():
    return [ap_path(i) for i in range(len(APS))] if st["enabled"] else []


def activate(ssid, good):
    path = new_path("ActiveConnection")
    st["active"] = (path, ssid, 1)
    st["device"] = 70
    register(path, "Connection.Active")
    changed()

    def finish():
        if st["active"] is None or st["active"][0] != path:
            return False
        if good:
            st["active"] = (path, ssid, 2)
            st["device"] = 100
            st["reason"] = (100, 0)
            log("connected %s" % ssid)
        else:
            # NM_DEVICE_STATE_REASON_NO_SECRETS; the active connection goes away.
            st["active"] = None
            st["device"] = 30
            st["reason"] = (30, 7)
            log("failed %s" % ssid)
        changed()
        return False

    GLib.timeout_add(400, finish)
    return path


def add_conn(ssid):
    path = new_path("Settings")
    st["conns"][path] = ssid
    register(path, "Settings.Connection")
    return path


def call(_c, _sender, path, iface, method, params, inv):
    if method == "GetDevices":
        inv.return_value(GLib.Variant("(ao)", ([DEV],)))
    elif method == "RequestScan":
        log("scan")
        inv.return_value(None)
    elif method == "ListConnections":
        inv.return_value(GLib.Variant("(ao)", (list(st["conns"]),)))
    elif method == "GetSettings":
        ssid = st["conns"][path]
        settings = {
            "connection": {"id": GLib.Variant("s", ssid), "type": GLib.Variant("s", "802-11-wireless")},
            "802-11-wireless": {"ssid": GLib.Variant("ay", ssid.encode())},
        }
        inv.return_value(GLib.Variant("(a{sa{sv}})", (settings,)))
    elif method == "Delete":
        log("delete %s" % st["conns"].pop(path))
        inv.return_value(None)
    elif method == "Disconnect":
        log("disconnect")
        st["active"] = None
        st["device"] = 30
        changed()
        inv.return_value(None)
    elif method == "ActivateConnection":
        ssid = st["conns"][params[0]]
        log("activate %s" % ssid)
        inv.return_value(GLib.Variant("(o)", (activate(ssid, True),)))
    elif method == "AddAndActivateConnection":
        settings = params[0]
        ssid = bytes(settings["802-11-wireless"]["ssid"]).decode()
        psk = settings.get("802-11-wireless-security", {}).get("psk")
        mgmt = settings.get("802-11-wireless-security", {}).get("key-mgmt")
        secured = APS[ap_of(ssid)][2] == 1
        good = (not secured) or psk == PASSWORD
        log("add %s %s %s" % (ssid, mgmt or "open", "right" if good else "wrong"))
        c = add_conn(ssid)
        inv.return_value(GLib.Variant("(oo)", (c, activate(ssid, good))))
    else:
        inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)


def get(_c, _sender, path, iface, prop):
    if path == BASE:
        return {
            "State": GLib.Variant("u", nm_state()),
            "PrimaryConnection": GLib.Variant("o", primary()),
            "WirelessEnabled": GLib.Variant("b", st["enabled"]),
        }[prop]
    if path == DEV:
        return {
            "DeviceType": GLib.Variant("u", 2),
            "State": GLib.Variant("u", st["device"]),
            "StateReason": GLib.Variant("(uu)", st["reason"]),
            "AccessPoints": GLib.Variant("ao", aps()),
            "ActiveAccessPoint": GLib.Variant("o", active_ap()),
        }[prop]
    if "/AccessPoint/" in path:
        ssid, strength, privacy, rsn = APS[int(path.rsplit("/", 1)[1]) - 1]
        return {
            "Ssid": GLib.Variant("ay", ssid.encode()),
            "Strength": GLib.Variant("y", strength),
            "Flags": GLib.Variant("u", privacy),
            "WpaFlags": GLib.Variant("u", 0),
            "RsnFlags": GLib.Variant("u", rsn),
        }[prop]
    a = st["active"]
    if a is None or a[0] != path:
        # Gone: like NetworkManager, no such object any more.
        return None
    return {
        "State": GLib.Variant("u", a[2]),
        "Type": GLib.Variant("s", "802-11-wireless"),
        "Id": GLib.Variant("s", a[1]),
        "Devices": GLib.Variant("ao", [DEV]),
    }[prop]


def set_(_c, _sender, path, iface, prop, value):
    st["enabled"] = value.unpack()
    log("wifi %s" % ("on" if st["enabled"] else "off"))
    if not st["enabled"]:
        st["active"] = None
        st["device"] = 20
    else:
        st["device"] = 30
    changed()
    return True


def register(path, short):
    conn_bus.register_object(path, IFACES["%s.%s" % (NM, short)], call, get, set_)


def on_bus(conn, _name):
    global conn_bus
    conn_bus = conn
    conn.register_object(BASE, IFACES[NM], call, get, set_)
    register(DEV, "Device")
    register(DEV, "Device.Wireless")
    for i in range(len(APS)):
        register(ap_path(i), "AccessPoint")
    conn.register_object(BASE + "/Settings", IFACES[NM + ".Settings"], call, get, None)
    home = add_conn("Home")
    path = new_path("ActiveConnection")
    st["active"] = (path, "Home", 2)
    register(path, "Connection.Active")
    log("ready %s" % home)


Gio.bus_own_name(Gio.BusType.SESSION, NM, 0, on_bus, None, None)
GLib.MainLoop().run()
