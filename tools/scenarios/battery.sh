#!/usr/bin/env bash
# The battery widget in headless labwc, with a stand-in UPower on a private bus given to
# the shell as the system bus: hidden without... shown at 60 % on battery, the menu with
# the time left and the power profiles (a click switches the profile through
# powerprofilesctl), a warning notification at 9 %, the bolt while charging.
#
#   tools/scenarios/battery.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-battery.XXXXXX")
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
widgets = ["launcher", "spacer", "battery", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    echo "60 2 5400" >"$SCRATCH/battery"
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        FAKE="$ROOT/tools/scenarios/fake-upower.py" FAKE_LOG=$SCRATCH/upower.log BAT=$SCRATCH/battery \
        FAKE_PID=$SCRATCH/fake.pid
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" "$BAT" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q PowerProfiles "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 40 --script "$0/tools/scenarios/battery.sh"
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
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^battery:' | awk -F'[:,]' '{print $2, $4}'
}
wait_for() { for _ in $(seq 30); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
set_battery() { echo "$1" >"$BAT"; kill -HUP "$(cat "$FAKE_PID")"; sleep 0.6; }

$TI move 600 300 sleep 500 >>"$D/ti.log" 2>&1
wait_for 'battery: BatState' "$LOG"
read -r x w < <(place)
check "on battery at 60 %: the widget shows (x $x, w $w)" "[[ ${w:-0} -gt 30 ]]"
shot "$D/battery-60.png"
cx=$((x + w / 2))

$TI move "$cx" 700 sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
shot "$D/battery-menu.png"
# The menu: the charge, the time left, a separator, three profiles; the last row (performance)
# just above the panel.
$TI move "$((cx - 80))" 683 sleep 200 click left sleep 1200 >>"$D/ti.log" 2>&1
check "a profile row switches the power profile" "grep -q '^ActiveProfile performance' '$FAKE_LOG'"

set_battery "9 2 1500"
shot "$D/battery-low.png"
check "at 9 %: a warning notification" "grep -q 'notification' '$LOG' && grep -q 'battery: BatState { present: true, percent: 9' '$LOG'"

set_battery "35 1 2700"
shot "$D/battery-charging.png"
check "charging is followed, the warning goes" "grep -q 'charge: Charging' '$LOG' && grep -q 'battery warning closed' '$LOG'"
check "no panics" "! grep -q panicked '$LOG'"
