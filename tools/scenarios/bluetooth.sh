#!/usr/bin/env bash
# The Bluetooth popup in headless labwc, with a stand-in BlueZ on a private bus given to
# the shell as the system bus: the popup searches while it is open, a found device pairs
# and connects, one that needs a code fails, Disconnect, Forget, the adapter off and on.
#
#   tools/scenarios/bluetooth.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-bluetooth.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["launcher", "spacer", "bluetooth", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        FAKE="$ROOT/tools/scenarios/fake-bluez.py" FAKE_LOG=$SCRATCH/bluez.log FAKE_PID=$SCRATCH/fake.pid
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q ready "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 60 --script "$0/tools/scenarios/bluetooth.sh"
        kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^bluetooth:' | awk -F'[:,]' '{print $2, $4}'
}
wait_for() { for _ in $(seq 40); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
click() { $TI move "$1" "$2" sleep 200 click left sleep "${3:-900}" >>"$D/ti.log" 2>&1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
read -r x w < <(place)
check "the Bluetooth widget is shown (x $x, w $w)" "[[ ${w:-0} -gt 0 ]]"
cx=$((x + w / 2))

click "$cx" 705
wait_for 'devices 4' "$LOG"
check "a click opens the popup" "grep -q 'bluetooth popup opened' '$LOG'"
check "it searches while open and lists what it finds" "grep -q '^StartDiscovery' '$FAKE_LOG' && grep -q 'devices 4' '$LOG'"
read -r X Y W H _ PH < <(grep -o 'bluetooth popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
if [[ -z ${PH:-} ]]; then
    fail "the popup's place was not logged"
    exit
fi
Y=$((720 - PH + Y))
MX=$((X + 150))
row() { echo $((Y + 56 + 44 * $1 + 22)); }
BTN=$((X + W - 30))
shot "$D/bt-popup.png"

# Rows: Headphones (connected), Mouse (paired), Speaker, Keyboard.
click "$MX" "$(row 2)" 1200
check "a found device pairs, is trusted and connects" \
    "grep -q '^Pair Speaker' '$FAKE_LOG' && grep -q '^set Speaker Trusted True' '$FAKE_LOG' && grep -q '^Connect Speaker' '$FAKE_LOG'"
# Rows: Headphones, Speaker (connected), Mouse, Keyboard.
click "$MX" "$(row 3)" 1200
check "one that needs a code fails, and says so" \
    "grep -q '^Pair Keyboard' '$FAKE_LOG' && ! grep -q '^Connect Keyboard' '$FAKE_LOG' && grep -q 'pairing: true' '$LOG'"
shot "$D/bt-failed.png"
click "$BTN" "$(row 0)"
check "Disconnect disconnects" "grep -q '^Disconnect Headphones' '$FAKE_LOG'"
# Rows: Speaker (connected), Headphones, Mouse (paired), Keyboard.
click "$BTN" "$(row 2)"
check "Forget removes a paired device" "grep -q '^removed Mouse' '$FAKE_LOG'"
shot "$D/bt-after.png"
click "$BTN" "$((Y + 30))"
check "the switch turns the adapter off (and the search stops)" \
    "grep -q '^set adapter Powered False' '$FAKE_LOG' && grep -q 'powered false' '$LOG'"
shot "$D/bt-off.png"
click "$BTN" "$((Y + 30))" 1200
check "and on again, searching again" \
    "grep -q '^set adapter Powered True' '$FAKE_LOG' && [[ \$(grep -c '^StartDiscovery' '$FAKE_LOG') -ge 2 ]]"
n=$(grep -c '^StopDiscovery' "$FAKE_LOG")
click "$cx" 705
check "a click on the widget closes it; the search stops" "[[ \$(grep -c '^StopDiscovery' '$FAKE_LOG') -gt $n ]]"
check "no panics" "! grep -q panicked '$LOG'"
