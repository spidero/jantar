#!/usr/bin/env bash
# The remote plugin (dist/plugins/remote) in headless labwc: with autostart it starts
# wayvnc, a VNC viewer shows on the panel ("VNC 1"), a changed port starts wayvnc again on
# it, an address beyond this computer without a password shows a warning, a click stops
# it and another starts it.
#
#   tools/scenarios/remote.sh [--no-build]
#
# Needs wayvnc and python3. Results (PASS/FAIL lines) in target/run-nested/result.txt; exit
# status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v wayvnc >/dev/null && command -v wayvncctl >/dev/null && command -v python3 >/dev/null ||
        { echo "needs wayvnc and python3" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-remote.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/config/wayvnc" "$SCRATCH/data" "$SCRATCH/state" \
        "$SCRATCH/desk" "$SCRATCH/sys/jantar/plugins"
    cp -r "$ROOT/dist/plugins/remote" "$SCRATCH/sys/jantar/plugins/"
    ln -s /usr/share/icons "$SCRATCH/sys/icons"
    # Ports away from a VNC server the machine may already run.
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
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
autostart = true
interval = 2
TOML
    # wayvnc's own configuration stays the test's (none: no password).
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/sys \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/remote.sh"
    # wayvnc outlives the shell; it goes with labwc, but not with a scenario that failed early.
    pkill -f "wayvnc -S .*jantar-wayvnc-" 2>/dev/null
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
SOCK=${XDG_RUNTIME_DIR:-/tmp}/jantar-wayvnc-${WAYLAND_DISPLAY##*/}.sock
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# The widget's x and width from the last panel layout (the only plugin widget there).
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^plugin:' | awk -F'[:,]' '{print $2, $4}'
}
running() { wayvncctl -S "$SOCK" version >/dev/null 2>&1; }
listening() { python3 -c 'import socket,sys; socket.create_connection(("127.0.0.1", int(sys.argv[1])), 2).close()' "$1" 2>/dev/null; }
wait_until() { for _ in $(seq 40); do eval "$1" && return 0; sleep 0.25; done; return 1; }
# A VNC viewer for a few seconds: the RFB handshake (no security type) up to ServerInit.
viewer() {
    python3 - "$1" "$2" <<'PY' &
import socket, sys, time
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), 5)
s.recv(12)
s.sendall(b"RFB 003.008\n")
s.recv(64)
s.sendall(b"\x01")
s.recv(4)
s.sendall(b"\x01")
s.recv(256)
time.sleep(float(sys.argv[2]))
s.close()
PY
}

$TI move 600 300 sleep 300 >>"$D/ti.log" 2>&1
check "autostart: wayvnc runs, on the configured port" "wait_until running && wait_until 'listening 5977'"
sleep 2.5 # the next check shows it on the panel
read -r x w0 < <(place)
check "the widget is on the panel (x $x, w $w0)" "[[ ${w0:-0} -gt 10 ]]"
shot "$D/remote-on.png"

viewer 5977 6
v=$!
sleep 3
read -r _ w1 < <(place)
check "a connected viewer widens the widget: VNC 1 (w $w0 -> $w1)" "[[ ${w1:-0} -gt ${w0:-0} ]]"
check "wayvnc lists the viewer" "wayvncctl -S '$SOCK' --json client-list | grep -q '127.0.0.1'"
shot "$D/remote-viewer.png"
wait "$v"
sleep 3
read -r _ w2 < <(place)
check "the viewer gone, the widget is back (w $w2)" "[[ ${w2:-0} -eq ${w0:-0} ]]"

# Changed settings: wayvnc again, on the new port.
sed -i 's/^port = 5977/port = 5978/' "$TOML"
check "a changed port starts wayvnc again on it" "wait_until 'listening 5978' && ! listening 5977"

# Beyond this computer without a password (no wayvnc config): "VNC !".
sed -i 's/^port = 5978/port = 5978\naddress = "0.0.0.0"/' "$TOML"
sleep 4
read -r _ w3 < <(place)
check "open to the network without a password: a warning (w $w0 -> $w3)" "[[ ${w3:-0} -gt ${w0:-0} ]] && listening 5978"
shot "$D/remote-warning.png"

read -r x w < <(place)
cx=$((x + w / 2))
$TI move "$cx" 700 sleep 200 click left sleep 1500 >>"$D/ti.log" 2>&1
check "a click stops wayvnc" "wait_until '! running' && ! listening 5978"
shot "$D/remote-off.png"
$TI move "$cx" 700 sleep 200 click left sleep 1500 >>"$D/ti.log" 2>&1
check "another click starts it again" "wait_until running && wait_until 'listening 5978'"
wayvncctl -S "$SOCK" wayvnc-exit >/dev/null 2>&1
check "no plugin errors" "! grep -qE 'plugin remote(: | turned off)' '$LOG'"
check "no panics" "! grep -q panicked '$LOG'"
