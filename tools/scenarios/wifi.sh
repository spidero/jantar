#!/usr/bin/env bash
# The Wi-Fi popup in headless labwc, with a stand-in NetworkManager on a private bus
# given to the shell as the system bus: the networks in range, a wrong password (the
# field asks again, the new connection is deleted), the right one, an open network, a
# saved one, Disconnect, an 802.1X network (not connected from here), Wi-Fi off and on.
#
#   tools/scenarios/wifi.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-wifi.XXXXXX")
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
widgets = ["launcher", "spacer", "network", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        FAKE="$ROOT/tools/scenarios/fake-nm.py" FAKE_LOG=$SCRATCH/nm.log FAKE_PID=$SCRATCH/fake.pid
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q ready "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 60 --script "$0/tools/scenarios/wifi.sh"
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
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^network:' | awk -F'[:,]' '{print $2, $4}'
}
wait_for() { for _ in $(seq 40); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
wait_for 'network shown: .*Wifi' "$LOG"
read -r x w < <(place)
check "the network widget shows Wi-Fi (x $x, w $w)" "[[ ${w:-0} -gt 0 ]] && grep -q 'network shown: .*Wifi' '$LOG'"
cx=$((x + w / 2))

$TI move "$cx" 705 sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
wait_for 'wifi: 9 networks' "$LOG"
check "a left click opens the Wi-Fi popup" "grep -q 'wifi popup opened' '$LOG'"
check "it asks for a scan and lists the networks" "grep -q '^scan' '$FAKE_LOG' && grep -q 'wifi: 9 networks' '$LOG'"
# "wifi popup placed at X Y W H on a panel Some((PW, PH))", relative to the bottom panel.
read -r X Y W H _ PH < <(grep -o 'wifi popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
if [[ -z ${PH:-} ]]; then
    fail "the popup's place was not logged"
    exit
fi
Y=$((720 - PH + Y))
MX=$((X + 150))
row() { echo $((Y + 56 + 44 * $1 + 22)); }
BTN=$((X + W - 30))
shot "$D/wifi-popup.png"

# Rows: Home (connected), Cafe, Neighbour, Office, ...
keys move "$MX" "$(row 2)" sleep 200 click left sleep 400 type wrongpass1 sleep 200 key Return sleep 1500
check "a wrong password fails, its connection is deleted" \
    "grep -q 'add Neighbour wpa-psk wrong' '$FAKE_LOG' && grep -q '^delete Neighbour' '$FAKE_LOG'"
check "the password is never logged" "! grep -q wrongpass1 '$LOG'"
check "the popup asks again" "grep -q 'Failed { ssid: \"Neighbour\", password: true }' '$LOG'"
shot "$D/wifi-wrong.png"
keys type correcthorse sleep 200 key Return sleep 1500
check "the right password connects" \
    "grep -q 'add Neighbour wpa-psk right' '$FAKE_LOG' && grep -q '^connected Neighbour' '$FAKE_LOG'"
shot "$D/wifi-connected.png"

# Now: Neighbour (connected), Home (saved), Cafe, Office, ...
$TI move "$MX" "$(row 2)" sleep 200 click left sleep 1200 >>"$D/ti.log" 2>&1
check "an open network connects without a password" "grep -q 'add Cafe open right' '$FAKE_LOG'"
# Now: Cafe, Home, Neighbour (saved), Office, ...
$TI move "$MX" "$(row 1)" sleep 200 click left sleep 1200 >>"$D/ti.log" 2>&1
check "a saved network connects with its connection" "grep -q '^activate Home' '$FAKE_LOG'"
$TI move "$BTN" "$(row 0)" sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
check "Disconnect disconnects" "grep -q '^disconnect' '$FAKE_LOG'"
# Now: Home, Cafe, Neighbour (saved), Office, ...
$TI move "$MX" "$(row 3)" sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
check "an 802.1X network is left to the connection editor" "! grep -q 'Office' '$FAKE_LOG'"
shot "$D/wifi-enterprise.png"
$TI move "$((X + W - 30))" "$((Y + 30))" sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
check "the switch turns Wi-Fi off" "grep -q '^wifi off' '$FAKE_LOG' && grep -q 'wifi: 0 networks, on false' '$LOG'"
shot "$D/wifi-off.png"
$TI move "$((X + W - 30))" "$((Y + 30))" sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
check "and on again" "grep -q '^wifi on' '$FAKE_LOG'"
keys key Escape sleep 500
n=$(grep -c 'wifi popup opened' "$LOG")
$TI move "$cx" 705 sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
check "Escape closes it; it opens again" "[[ \$(grep -c 'wifi popup opened' '$LOG') -gt $n ]]"
$TI move 600 300 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
check "no panics" "! grep -q panicked '$LOG'"
