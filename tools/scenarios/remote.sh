#!/usr/bin/env bash
# The remote desktop plugin (dist/remote, package jantar-remote) in headless labwc, above all
# that the screen is reachable only while the user wants it: nothing starts without two
# clicks; one click, a changed setting, the widget's removal and even a killed shell end
# wayvnc; without an address no port is open; a network address needs a private
# configuration with a password and a key, and wayvnc then takes no viewer without one; autostart
# counts once a session. A viewer that comes while the screens are off for idleness sees the
# desktop, not a grey picture. With a list of allowed computers any other gets nowhere near wayvnc.
#
#   tools/scenarios/remote.sh [--no-build]
#
# Needs wayvnc, wlr-randr, dbus-run-session, ss, ssh-keygen and python3. Results (PASS/FAIL lines) in
# target/run-nested/result.txt; exit status 1 on a failure. It stops only what it started.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    for c in wayvnc wayvncctl wlr-randr dbus-run-session ss ssh-keygen python3; do
        command -v "$c" >/dev/null || { echo "needs $c" >&2; exit 1; }
    done
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-remote || exit 1
    fi
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-remote.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    all=$SCRATCH/results
    # The plugin's gate, as if installed.
    mkdir "$SCRATCH/bin"
    ln -s "$ROOT/target/release/jantar-remote" "$SCRATCH/bin/"
    export PATH=$SCRATCH/bin:$PATH
    for PART in clicks list autostart idle; do
        S=$SCRATCH/$PART
        mkdir -p "$S/config/jantar" "$S/config/wayvnc" "$S/data" "$S/state" "$S/desk" "$S/sys/jantar/plugins"
        cp -r "$ROOT/dist/remote" "$S/sys/jantar/plugins/"
        ln -s /usr/share/icons "$S/sys/icons"
        cat >"$S/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["launcher", "spacer", "remote", "clock"]
[term]
autostart = false
[plugins.remote]
port = 5977
autostart = $([[ $PART == autostart ]] && echo true || echo false)
TOML
        # Idle time counted in seconds.
        unit=60000
        [[ $PART == idle ]] && unit=1000 && cat >>"$S/config/jantar/jantar.toml" <<'TOML'
[power]
screen_off_after = 6
lock_after = 0
[screensaver]
after = 0
TOML
        printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$S" >"$S/config/user-dirs.dirs"
        # A bus of its own: the viewer's notification is this shell's, not the desktop's.
        PART=$PART XDG_CONFIG_HOME=$S/config XDG_DATA_HOME=$S/data XDG_DATA_DIRS=$S/sys \
            XDG_STATE_HOME=$S/state JANTAR_LOG=debug LANG=en_US.UTF-8 JANTAR_IDLE_UNIT_MS=$unit \
            dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 110 \
            --script "$ROOT/tools/scenarios/remote.sh"
        { echo "== $PART"; cat "$ROOT/target/run-nested/result.txt" || echo "FAIL $PART: no result"; } >>"$all"
        grep -q '^PASS finished' "$ROOT/target/run-nested/result.txt" || echo "FAIL $PART: did not finish" >>"$all"
        cp "$ROOT/target/run-nested/jantar-shell.log" "$ROOT/target/run-nested/remote-$PART.log"
    done
    cp "$all" "$ROOT/target/run-nested/result.txt"
    ! grep -q '^FAIL' "$all"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
TI="$(dirname "$BIN")/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
CONF=$XDG_CONFIG_HOME/wayvnc/config
DIR=$XDG_RUNTIME_DIR/jantar-remote-${WAYLAND_DISPLAY##*/}
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
wait_until() { for _ in $(seq "${2:-20}"); do eval "$1" && return 0; sleep 0.25; done; return 1; }
# The middle of the widget, from the last panel layout (the only plugin widget there).
# As a package update does: new files put in place of the old ones, a new setting among them.
update() {
    new=${XDG_DATA_DIRS%%:*}/jantar/plugins/remote
    loads=$(grep -c 'plugin remote loaded' "$LOG")
    printf '\n-- a newer version\n' | cat "$new/plugin.lua" - >"$new/new" && mv "$new/new" "$new/plugin.lua"
    printf '\n[[settings]]\nkey = "newer"\ntype = "bool"\ndefault = true\nlabel = "Newer"\n' | cat "$new/plugin.toml" - >"$new/new" && mv "$new/new" "$new/plugin.toml"
    # The shell looks again when something changes beside the plugin, as with any package.
    touch "$new/../another.lua"
}
middle() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^plugin:' | awk -F'[:,]' '{print int($2 + $4 / 2)}'
}
# click [MS]: one click, or two with MS between them.
click() {
    # shellcheck disable=SC2086
    $TI move "$(middle)" 700 sleep 200 click left ${1:+sleep $1 click left} sleep 200 >>"$D/ti.log" 2>&1
}
# This shell's wayvnc.
server() { pgrep -P "$P" -x wayvnc; }
up() { server >/dev/null && wayvncctl -S "$DIR/ctl.sock" version >/dev/null 2>&1; }
down() { ! server >/dev/null; }
# Stays down for two seconds.
quiet() { for _ in 1 2 3 4 5 6 7 8; do down || return 1; sleep 0.25; done; }
# The network's way in: the gate, wayvnc's child.
gate() { pgrep -P "$(server)" -x jantar-remote; }
open() { ss -ltnH | awk '{print $4}' | grep -q ':5977$'; }
ports() { ss -ltnpH | grep -c "pid=$(server),"; }
refused() { wait_until "tail -n +$1 '$LOG' | grep -q 'not started: $2'" && quiet; }
lines() { echo $(($(wc -l <"$LOG") + 1)); }
# rfb ADDRESS [SECONDS]: the security types offered, after a handshake; with SECONDS a
# viewer without a password that stays that long.
rfb() {
    python3 -I - "$@" <<'PY'
import socket, sys, time
where = sys.argv[1]
if where.startswith("/"):
    s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(where)
else:
    s = socket.create_connection((where, 5977), 5)
s.recv(12)
s.sendall(b"RFB 003.008\n")
print(*s.recv(64)[1:], flush=True)
if len(sys.argv) > 2:
    s.sendall(b"\x01"); s.recv(4); s.sendall(b"\x01"); s.recv(256)
    time.sleep(float(sys.argv[2]))
PY
}

# picture SOCKET SECONDS: how many colours a viewer that does nothing sees at the end.
picture() {
    python3 -I - "$@" <<'PY'
import socket, struct, sys, time
s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1])
def r(n):
    b = b""
    while len(b) < n:
        c = s.recv(n - len(b))
        if not c: sys.exit("closed")
        b += c
    return b
s.sendall(r(12)); r(r(1)[0]); s.sendall(b"\x01"); r(4); s.sendall(b"\x01")
w, h = struct.unpack(">HH", r(4)); r(16); r(struct.unpack(">I", r(4))[0])
s.sendall(struct.pack(">BBHi", 2, 0, 1, 0))  # raw pixels only
seen, end = 0, time.time() + float(sys.argv[2])
try:
    while (left := end - time.time()) > 0:
        s.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, w, h))
        s.settimeout(left)
        while (kind := r(1)[0]) == 3:  # the clipboard
            r(3); r(struct.unpack(">I", r(4))[0])
        if kind: sys.exit("message %d" % kind)
        r(1); px = set()
        for _ in range(struct.unpack(">H", r(2))[0]):
            _, _, rw, rh, _ = struct.unpack(">HHHHi", r(12))
            d = r(rw * rh * 4); px |= {d[i:i + 4] for i in range(0, len(d), 404)}
        seen = len(px)
        time.sleep(0.3)
except TimeoutError:
    pass
print(seen)
PY
}

$TI move 600 300 sleep 300 >>"$D/ti.log" 2>&1
if [[ $PART == idle ]]; then
    click 900
    check "on before the screens go off" "wait_until up"
    check "the screens go off" "wait_until \"grep -q 'idle: screens off' '$LOG'\" 50"
    colours=$(picture "$DIR/vnc.sock" 4)
    check "a viewer that comes then sees the desktop (colours: $colours)" "[[ ${colours:-0} -gt 5 ]]"
    # Use after that goes on as always.
    $TI move 500 300 sleep 300 >>"$D/ti.log" 2>&1
    check "a pointer move counts as use" "wait_until \"grep -q 'idle: screens on' '$LOG'\""
    check "the screens go off again" "wait_until \"[[ \\\$(grep -c 'idle: screens off' '$LOG') -eq 2 ]]\" 50"
    rm -rf "$DIR"
    pass finished
    return 0
fi
if [[ $PART == list ]]; then
    # greeting FROM: what the port says to a computer with that address.
    greeting() {
        python3 -I - "$1" <<'PY'
import socket, sys
try:
    s = socket.create_connection(("127.0.0.1", 5977), 5, (sys.argv[1], 0))
    s.settimeout(3)
    print(s.recv(12).decode().strip())
except OSError as e:
    print(type(e).__name__)
PY
    }
    # security FROM [SECONDS]: the security types offered to it; it stays that long.
    security() {
        python3 -I - "$@" <<'PY'
import socket, sys, time
s = socket.create_connection(("127.0.0.1", 5977), 5, (sys.argv[1], 0))
s.recv(12)
s.sendall(b"RFB 003.008\n")
print(*s.recv(64)[1:], flush=True)
time.sleep(float(sys.argv[2]) if len(sys.argv) > 2 else 0)
PY
    }
    allow() { sed -i "s|^allowed = .*|allowed = \"$1\"|" "$TOML"; sleep 1; }
    # As a user would on a new computer.
    printf 'test\ncorrect horse battery\ncorrect horse battery\n' | jantar-remote setup >"$D/setup.txt" 2>&1
    check "setup makes the login, password and key" "grep -q '^username=test' '$CONF' && grep -q 'fingerprint: ..-..-' '$D/setup.txt'"
    sed -i 's/^port = 5977/port = 5977\naddress = "127.0.0.1"\nonly_listed = true\nallowed = ""/' "$TOML"
    sleep 1
    n=$(lines); click 900
    check "an empty list: refused" "refused $n 'the list of allowed'"
    allow "127.0.0.2, laptop"
    n=$(lines); click 900
    check "a list with a wrong entry: refused" "refused $n 'the list of allowed'"
    allow "10.0.0.0/8, 127.0.0.2"
    click 900
    check "with a list it starts" "wait_until up && wait_until open"
    check "the port is the gate's, not wayvnc's" "[[ \$(ports) -eq 0 ]] && ss -ltnpH | grep ':5977 ' | grep -q \"pid=\$(gate),\""
    got=$(greeting 127.0.0.1)
    check "a computer that is not listed hears nothing (${got:-closed})" "[[ '$got' != *RFB* ]]"
    got=$(greeting 127.0.0.2)
    check "a listed one reaches wayvnc ($got)" "[[ '$got' == RFB* ]]"
    types=" $(security 127.0.0.2) "
    check "and still needs the password (offers:$types)" \
        "[[ \$types =~ [0-9] && \$types != *' 1 '* && \$types != *' 2 '* ]]"
    security 127.0.0.2 3 >/dev/null &
    v=$!
    sleep 1
    check "the gate says who is there" "[[ \$(tail -n +2 '$DIR/peers') == 127.0.0.2 ]]"
    wait "$v"
    check "and who left" "wait_until \"[[ -z \\\$(tail -n +2 '$DIR/peers') ]]\""
    w=$(server)
    python3 -I - <<'PY'
import socket, time
s = socket.create_connection(("127.0.0.1", 5977), 5, ("127.0.0.2", 0))
s.recv(12)
s.sendall(b"RFB 003.008\n")
s.recv(64)
s.sendall(b"\x81")  # RSA-AES: the viewer now asks about the key
time.sleep(8)
PY
    check "a viewer that takes its time to log in does not bring wayvnc down" "[[ -n '$w' && \$(server) == '$w' ]]"
    kill -9 "$(gate)"
    check "without the gate wayvnc ends" "wait_until down 60"
    check "and both come back" "wait_until 'up && open' 60"
    click
    check "one click closes the port too" "wait_until 'down && ! open' 8"
    click 900
    wait_until 'up && open'
    allow "127.0.0.2"
    check "a changed list turns it off" "wait_until 'down && ! open' && quiet"
    click 900
    wait_until 'up && open'
    kill -9 "$P"
    check "a killed shell closes the port too" "wait_until '! open' 8"
    check "no plugin errors" "! grep -qE 'plugin remote(: .*(error|limit)| turned off)' '$LOG'"
    rm -rf "$DIR"
    pass finished
    return 0
fi
if [[ $PART == autostart ]]; then
    check "autostart: on when the session starts" "wait_until up 40"
    update
    check "an update is noticed" "wait_until \"grep -q 'plugin remote: its files changed' '$LOG'\""
    kill -9 "$(server)"
    wait_until down
    check "after it, a wayvnc that ends by itself still comes back" "wait_until up 60 && [[ \$(grep -c 'plugin remote loaded' '$LOG') -eq $loads ]]"
    click
    check "one click turns it off" "wait_until down"
    check "and then the new version is loaded" "wait_until \"[[ \\\$(grep -c 'plugin remote loaded' '$LOG') -eq $((loads + 1)) ]]\""
    sed -i 's/^port = 5977/port = 5978/' "$TOML"
    check "off stays off after a changed setting" "quiet"
    kill "$P"; wait "$P" 2>/dev/null
    "$BIN" >>"$LOG" 2>&1 &
    P=$!
    sleep 2
    check "and after the shell starts again" "quiet"
    rm -rf "$DIR"
    pass finished
    return 0
fi

check "off at the start" "quiet"
shot "$D/remote-off.png"
click
check "one click starts nothing" "quiet"
shot "$D/remote-confirm.png"
sleep 4.5
click
check "nor does a second one after the question ended" "quiet"
sleep 4.5
click 100
check "nor a double click" "quiet"
sleep 4.5

click 900
check "two clicks turn it on" "wait_until up"
check "no port is open" "[[ \$(ports) -eq 0 ]]"
check "the socket's directory is the user's only" "[[ \$(stat -c %a '$DIR') == 700 && -S $DIR/vnc.sock ]]"
rfb "$DIR/vnc.sock" 5 >/dev/null &
v=$!
sleep 4
check "a viewer through the socket is listed" "[[ \$(wayvncctl -S '$DIR/ctl.sock' --json client-list) == *'\"id\"'* ]]"
check "and a notification says so" "grep -q 'notification.*VNC' '$LOG'"
shot "$D/remote-viewer.png"
wait "$v"
click
check "one click turns it off" "wait_until down 4"

click 900; wait_until up
w=$(server)
update
check "an update is noticed" "wait_until \"grep -q 'plugin remote: its files changed' '$LOG'\""
sleep 1.5
check "and does not turn it off" "[[ -n '$w' && \$(server) == '$w' ]] && up"
click
check "one click still does" "wait_until down 8"
check "then the new version is loaded" "wait_until \"[[ \\\$(grep -c 'plugin remote loaded' '$LOG') -eq $((loads + 1)) ]]\""
check "and stays off" "quiet"

click 900; wait_until up
sed -i 's/^port = 5977/port = 5977\nview_only = true/' "$TOML"
check "a changed setting turns it off" "wait_until down && quiet"
click 900
check "view only: wayvnc takes no input" "wait_until up && tr '\0' ' ' </proc/\$(server)/cmdline | grep -q -- ' -d '"
sed -i 's/"remote", //' "$TOML"
check "taking the widget off the panel turns it off" "wait_until down"
sed -i 's/"spacer", /"spacer", "remote", /; /^view_only/d' "$TOML"
sleep 1
check "and putting it back does not turn it on" "quiet"

sed -i 's/^port = 5977/port = 5977\naddress = "127.0.0.1"/' "$TOML"
sleep 1
n=$(lines); click 900
check "a network address without a password: refused" "refused $n 'no username and password'"
shot "$D/remote-refused.png"
printf 'enable_auth=false\nusername=test\npassword=correct horse battery' >"$CONF"
chmod 644 "$CONF"
n=$(lines); click 900
check "a password others can read: refused" "refused $n 'others can read'"
chmod 600 "$CONF"
printf 'username=test\npassword=correct horse battery\npassword = short # no' | sed 's/ # no//' >"$CONF"
n=$(lines); click 900
check "a short password (the last one counts): refused" "refused $n 'the password has fewer'"
printf 'address=0.0.0.0\nport=5999\nenable_auth=false\nrelax_encryption=true\nusername=test\npassword=correct horse battery' >"$CONF"
n=$(lines); click 900
check "no key a viewer could know this computer by: refused" "refused $n 'no key'"
ssh-keygen -q -m pem -t rsa -N '' -f "$XDG_CONFIG_HOME/wayvnc/rsa.pem"
printf '\nuse_relative_paths=true\nrsa_private_key_file=rsa.pem' >>"$CONF"
chmod 640 "$XDG_CONFIG_HOME/wayvnc/rsa.pem"
n=$(lines); click 900
check "a key others can read: refused" "refused $n 'others can read'"
chmod 600 "$XDG_CONFIG_HOME/wayvnc/rsa.pem"
click 900
check "with a password and a key it starts, on that address only" \
    "wait_until up && wait_until open && [[ \$(ports) -eq 0 && \$(ss -ltnpH | grep \"pid=\$(gate),\" | awk '{print \$4}') == 127.0.0.1:5977 ]]"
types=" $(rfb 127.0.0.1) "
# 1: no authentication, 2: the old unencrypted VNC password.
check "wayvnc takes no viewer without a password and encryption (offers:$types)" \
    "[[ \$types =~ [0-9] && \$types != *' 1 '* && \$types != *' 2 '* ]]"
sleep 1
check "the copy of the password is gone" "[[ ! -e $DIR/config ]]"

wlr-randr --output HEADLESS-1 --off
check "without a monitor wayvnc ends" "wait_until down"
wlr-randr --output HEADLESS-1 --on
check "with the monitor back it is on again" "wait_until up 60"

w=$(server)
kill -9 "$P"
check "a killed shell takes wayvnc with it" "wait_until '! kill -0 $w 2>/dev/null' 8"
check "no plugin errors" "! grep -qE 'plugin remote(: .*(error|limit)| turned off)' '$LOG'"
check "no panics" "! grep -q panicked '$LOG'"
rm -rf "$DIR"
pass finished
