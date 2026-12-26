#!/usr/bin/env python3
"""A stand-in for NetworkManager with one Wi-Fi device, for the Wi-Fi scenario (run it
on a private bus given to the shell as the system bus).

    fake-nm.py LOG

    fake-nm.py LOG --no-wifi   (no Wi-Fi device: only a wired link and the VPNs)
    fake-nm.py LOG --demo      (for screenshots: also a WireGuard connection, connected)

In range: "Home" (saved, connected at the start), "Cafe" (open), "Neighbour" (WPA2,
password "correcthorse"), "Office" (802.1X) and a few weak ones. One VPN is saved at
the start: "Office VPN" (an OpenVPN plugin connection, connects by itself). What the
shell asks for (scan, connect, disconnect, Wi-Fi on/off, deleted connections, VPNs
added, updated, turned on and off) goes to LOG; passwords and keys are written as right
or wrong, never themselves."""
import sys

from gi.repository import Gio, GLib

LOG = sys.argv[1]
WIFI = "--no-wifi" not in sys.argv[2:]
DEMO = "--demo" in sys.argv[2:]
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
  <method name="DeactivateConnection"><arg type="o" direction="in"/></method>
  <property name="State" type="u" access="read"/>
  <property name="PrimaryConnection" type="o" access="read"/>
  <property name="ActiveConnections" type="ao" access="read"/>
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
  <method name="AddConnection">
    <arg type="a{sa{sv}}" direction="in"/><arg type="o" direction="out"/>
  </method>
</interface>
<interface name="org.freedesktop.NetworkManager.Settings.Connection">
  <method name="GetSettings"><arg type="a{sa{sv}}" direction="out"/></method>
  <method name="Update"><arg type="a{sa{sv}}" direction="in"/></method>
  <method name="Delete"/>
  <signal name="Updated"/>
</interface>
<interface name="org.freedesktop.NetworkManager.Connection.Active">
  <property name="State" type="u" access="read"/>
  <property name="Type" type="s" access="read"/>
  <property name="Id" type="s" access="read"/>
  <property name="Devices" type="ao" access="read"/>
  <property name="Connection" type="o" access="read"/>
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
    "vpns": {},  # path -> {"id", "type", "auto", "key", "settings"}
    "vpn_active": {},  # active path -> [settings path, state]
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


def actives():
    a = st["active"]
    return ([a[0]] if a else []) + list(st["vpn_active"])


def changed():
    emit(BASE, NM, {
        "State": GLib.Variant("u", nm_state()),
        "PrimaryConnection": GLib.Variant("o", primary()),
        "ActiveConnections": GLib.Variant("ao", actives()),
        "WirelessEnabled": GLib.Variant("b", st["enabled"]),
    })
    if not WIFI:
        return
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


def add_vpn(name, kind, auto, key=None, settings=None):
    path = new_path("Settings")
    st["vpns"][path] = {"id": name, "type": kind, "auto": auto, "key": key, "settings": settings or {}}
    register(path, "Settings.Connection")
    emit(BASE + "/Settings", NM + ".Settings", {"Connections": GLib.Variant("ao", all_conns())})
    return path


def wrapped(params):
    """The settings argument as {section: {key: GLib.Variant}}, as GetSettings gives
    them back."""
    raw = params.get_child_value(0)
    out = {}
    for i in range(raw.n_children()):
        section = raw.get_child_value(i)
        values = section.get_child_value(1)
        out[section.get_child_value(0).get_string()] = {
            values.get_child_value(j).get_child_value(0).get_string():
                values.get_child_value(j).get_child_value(1).get_variant()
            for j in range(values.n_children())}
    return out


def all_conns():
    return list(st["conns"]) + list(st["vpns"])


def vpn_settings(v):
    """What GetSettings gives: no secrets (the private key)."""
    out = {"connection": {
        "id": GLib.Variant("s", v["id"]),
        "type": GLib.Variant("s", v["type"]),
        "autoconnect": GLib.Variant("b", v["auto"]),
    }}
    for name, section in v["settings"].items():
        if name == "connection":
            iface = section.get("interface-name")
            if iface:
                out[name]["interface-name"] = iface if isinstance(iface, GLib.Variant) else GLib.Variant("s", iface)
            continue
        out[name] = {k: val for k, val in section.items() if k != "private-key"}
    return out


def vpn_up(conn):
    v = st["vpns"][conn]
    path = new_path("ActiveConnection")
    st["vpn_active"][path] = [conn, 1]
    register(path, "Connection.Active")
    log("vpn up %s" % v["id"])
    changed()

    def finish():
        if path in st["vpn_active"]:
            # A WireGuard connection needs its key; one without fails.
            if v["type"] == "wireguard" and not v["key"]:
                del st["vpn_active"][path]
                log("vpn failed %s" % v["id"])
            else:
                st["vpn_active"][path][1] = 2
                log("vpn connected %s" % v["id"])
            changed()
        return False

    GLib.timeout_add(300, finish)
    return path


def call(_c, _sender, path, iface, method, params, inv):
    if method == "GetDevices":
        inv.return_value(GLib.Variant("(ao)", ([DEV] if WIFI else [],)))
    elif method == "ListConnections":
        inv.return_value(GLib.Variant("(ao)", (all_conns(),)))
    elif method == "AddConnection":
        settings = params[0]
        c = settings["connection"]
        wg = settings.get("wireguard", {})
        peers = wg.get("peers", [])
        addrs = [a["address"] + "/" + str(a["prefix"]) for a in settings.get("ipv4", {}).get("address-data", [])]
        key = wg.get("private-key")
        log("added %s %s iface=%s auto=%s key=%s peers=%d endpoint=%s address=%s dns=%d" % (
            c["id"], c["type"], c.get("interface-name"), c.get("autoconnect"),
            "set" if key else "missing", len(peers),
            peers[0].get("endpoint") if peers else None, ",".join(addrs),
            len(settings.get("ipv4", {}).get("dns", []))))
        p = add_vpn(c["id"], c["type"], c.get("autoconnect", True), key, wrapped(params))
        inv.return_value(GLib.Variant("(o)", (p,)))
    elif path in st["vpns"] and method == "GetSettings":
        inv.return_value(GLib.Variant("(a{sa{sv}})", (vpn_settings(st["vpns"][path]),)))
    elif path in st["vpns"] and method == "Update":
        v = st["vpns"][path]
        settings = params[0]
        wg = settings.get("wireguard", {})
        sent = "private-key" in wg
        v["auto"] = settings["connection"].get("autoconnect", True)
        # Like NetworkManager: settings without secrets keep the ones it has.
        if sent:
            v["key"] = wg["private-key"]
        v["settings"] = wrapped(params)
        peers = wg.get("peers", [])
        log("update %s auto=%s key-sent=%s endpoint=%s" % (
            v["id"], v["auto"], sent, peers[0].get("endpoint") if peers else None))
        conn_bus.emit_signal(None, path, NM + ".Settings.Connection", "Updated", None)
        inv.return_value(None)
    elif path in st["vpns"] and method == "Delete":
        log("delete %s" % st["vpns"].pop(path)["id"])
        for a in [a for a, v in st["vpn_active"].items() if v[0] == path]:
            del st["vpn_active"][a]
        emit(BASE + "/Settings", NM + ".Settings", {"Connections": GLib.Variant("ao", all_conns())})
        changed()
        inv.return_value(None)
    elif method == "ActivateConnection" and params[0] in st["vpns"]:
        inv.return_value(GLib.Variant("(o)", (vpn_up(params[0]),)))
    elif method == "DeactivateConnection":
        a = st["vpn_active"].pop(params[0], None)
        if a:
            log("vpn down %s" % st["vpns"][a[0]]["id"])
        changed()
        inv.return_value(None)
    elif method == "RequestScan":
        log("scan")
        inv.return_value(None)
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
            "ActiveConnections": GLib.Variant("ao", actives()),
            "WirelessEnabled": GLib.Variant("b", st["enabled"]),
        }[prop]
    if path in st["vpn_active"]:
        conn, state = st["vpn_active"][path]
        v = st["vpns"][conn]
        return {
            "State": GLib.Variant("u", state),
            "Type": GLib.Variant("s", v["type"]),
            "Id": GLib.Variant("s", v["id"]),
            "Devices": GLib.Variant("ao", []),
            "Connection": GLib.Variant("o", conn),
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
        "Connection": GLib.Variant("o", next((c for c, s in st["conns"].items() if s == a[1]), "/")),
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
    conn.register_object(BASE + "/Settings", IFACES[NM + ".Settings"], call, get, None)
    if WIFI:
        register(DEV, "Device")
        register(DEV, "Device.Wireless")
        for i in range(len(APS)):
            register(ap_path(i), "AccessPoint")
        home = add_conn("Home")
        path = new_path("ActiveConnection")
        st["active"] = (path, "Home", 2)
        register(path, "Connection.Active")
    else:
        home = "no-wifi"
    add_vpn("Office VPN", "vpn", True, settings={"vpn": {
        "service-type": GLib.Variant("s", "org.freedesktop.NetworkManager.openvpn")}})
    if DEMO:
        wg = add_vpn("home-wg", "wireguard", False, key="demo")
        active = new_path("ActiveConnection")
        st["vpn_active"][active] = [wg, 2]
        register(active, "Connection.Active")
    log("ready %s" % home)


Gio.bus_own_name(Gio.BusType.SESSION, NM, 0, on_bus, None, None)
GLib.MainLoop().run()
