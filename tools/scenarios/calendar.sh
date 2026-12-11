#!/usr/bin/env bash
# The clock's calendar and the network widget in headless labwc: a click on the clock
# opens the calendar, the arrows change the month, a click on the month's name comes
# back, a second click on the clock closes it; a click on the network icon opens its menu.
#
#   tools/scenarios/calendar.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-calendar.XXXXXX")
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
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=${SCENARIO_LANG:-pl_PL.UTF-8}
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 30 \
        --script "$ROOT/tools/scenarios/calendar.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
count() { grep -c "$1" "$LOG"; }
expect() { # name, pattern, count
    local n; n=$(count "$2")
    if [[ $n -eq $3 ]]; then pass "$1"; else fail "$1: '$2' logged $n times, expected $3"; fi
}
month() { date -d "$(date +%Y-%m-15) $1 month" +%Y-%m; }

sleep 1
# The clock is the last widget: its rect from the log of the first click.
$TI move 600 400 sleep 200 move 1262 700 click left sleep 600 >"$D/ti.log" 2>&1
expect "a click on the clock opens the calendar" 'calendar opened beside' 1
shot "$D/calendar.png"
# The popup sits above the clock, slid to the screen's right edge: its header arrows
# are found from the log of where it was placed.
# "calendar placed at X Y W H on a panel Some((PW, PH)), header at HY": X, Y relative to
# the panel, which is at the bottom of the 1280x720 output.
read -r X Y W H _ PH HEADER < <(grep -o 'calendar placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
if [[ -n ${HEADER:-} ]]; then
    Y=$((720 - PH + Y))
    HY=$((Y + HEADER))
    # The grid (7 cells of 34 px) is centred: arrows in its first and last cell.
    $TI move $((X + W / 2 + 102)) "$HY" click left sleep 300 >>"$D/ti.log" 2>&1
    expect "the right arrow shows the next month" "calendar: $(month +1)" 1
    $TI move $((X + W / 2 - 102)) "$HY" click left sleep 200 move $((X + W / 2 - 102)) "$HY" click left sleep 300 >>"$D/ti.log" 2>&1
    expect "the left arrow goes back" "calendar: $(month -1)" 1
    $TI move $((X + W / 2)) "$HY" click left sleep 300 >>"$D/ti.log" 2>&1
    expect "the month's name comes back to today" "calendar: $(month +0)" 2
else
    fail "calendar position not logged"
fi
$TI move 1262 700 click left sleep 600 >>"$D/ti.log" 2>&1
expect "a second click on the clock closes it" 'calendar opened beside' 1
grep -q 'menu closed (click outside)' "$LOG" && pass "calendar closed" || fail "calendar not closed"
# The network icon left of the clock (hidden only before the first reading).
if ! grep -q 'network shown' "$LOG"; then
    fail "the network state was never shown"
else
    $TI move 1210 700 click left sleep 600 >>"$D/ti.log" 2>&1
    expect "a click on the network icon opens its menu" 'network menu opened' 1
    shot "$D/network.png"
    $TI move 1210 700 click left sleep 600 >>"$D/ti.log" 2>&1
    expect "a second click on the network icon only closes its menu" 'network menu opened' 1
fi
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
