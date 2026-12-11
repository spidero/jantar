#!/usr/bin/env bash
# The panel's edit mode in headless labwc: the panel menu turns it on, dragging a widget
# changes the order, the handle changes the thickness, the remove button takes a widget
# off, dragging off the panel moves it to the top edge, Esc ends the mode.
#
#   tools/scenarios/panel-edit.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-panel-edit.XXXXXX")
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
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/panel-edit.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
setting() { grep -E "^$1 = " "$TOML" | tail -1 | cut -d' ' -f3-; }
check() { # name, key, expected value
    local v; v=$(setting "$2")
    if [[ $v == "$3" ]]; then pass "$1"; else fail "$1: $2 = $v"; fi
}
# Widget i's rect "x,y,w,h" (panel pixels) from the last edit layout.
rect() { grep -o 'panel edit layout: .*' "$LOG" | tail -1 | cut -d' ' -f4- | tr ' ' '\n' | sed -n "$(($1 + 1))p"; }

sleep 1
# Right click on the spacer: the panel menu, its first item turns the edit mode on.
$TI move 600 400 sleep 200 move 600 700 click right sleep 500 move 630 655 sleep 200 click left sleep 600 >"$D/ti.log" 2>&1
grep -q 'panel edit mode on' "$LOG" && pass "the panel menu turns the edit mode on" || fail "edit mode not on"
shot "$D/edit-1.png"

# Drag the launcher (first) to the end of the widgets.
$TI move 40 700 press left sleep 100 move 300 700 sleep 100 move 1145 700 sleep 200 release left sleep 1000 >>"$D/ti.log" 2>&1
check "dragging moves a widget" 'widgets' '["spacer", "network", "clock", "launcher"]'
grep -q 'panel edit mode on' "$LOG" && ! grep -q 'panel edit mode off' "$LOG" && pass "edit mode stays on after the change" || fail "edit mode lost"

# The handle on the panel's top side: 20 px up makes it 60 px thick.
$TI move 600 682 sleep 200 press left sleep 100 move 600 670 sleep 100 move 600 662 sleep 200 release left sleep 1000 >>"$D/ti.log" 2>&1
check "the handle changes the thickness" 'size' '60'
shot "$D/edit-2.png"

# The remove button of the network widget (index 1 now), top right inside it.
IFS=, read -r X Y W H < <(rect 1)
PY=$((720 - 60))
$TI move $((X + W / 2)) $((PY + H / 2)) sleep 300 move $((X + W - 9)) $((PY + Y + 9)) sleep 300 click left sleep 1000 >>"$D/ti.log" 2>&1
check "the remove button takes a widget off" 'widgets' '["spacer", "clock", "launcher"]'

# Drag the spacer far up: the panel goes to the top edge.
$TI move 400 700 press left sleep 100 move 400 500 sleep 100 move 400 30 sleep 200 release left sleep 1200 >>"$D/ti.log" 2>&1
check "dragging off the panel moves it to another edge" 'edge' '"top"'
shot "$D/edit-3.png"

# The panel menu ("Done editing") opens in edit mode too; a click elsewhere closes it.
$TI move 600 20 sleep 200 click right sleep 500 >>"$D/ti.log" 2>&1
[[ $(grep -c 'panel menu opened' "$LOG") -ge 2 ]] && pass "the panel menu opens in edit mode" || fail "no panel menu in edit mode"
$TI move 900 400 sleep 100 click left sleep 400 >>"$D/ti.log" 2>&1
# Esc ends the mode (the panel has the keyboard after a click on it).
$TI move 600 20 sleep 200 click left sleep 300 key Escape sleep 500 >>"$D/ti.log" 2>&1
grep -q 'panel edit mode off' "$LOG" && pass "Esc ends the edit mode" || fail "Esc did not end the edit mode"
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
