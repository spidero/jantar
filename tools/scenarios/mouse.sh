#!/usr/bin/env bash
# The "Mouse and touchpad" page of jantar-settings in headless labwc: a switch and a slider
# write [input], the shell gives labwc the new <libinput> settings and labwc reads them.
#
#   tools/scenarios/mouse.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-mouse.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    # labwc starts with the generated configuration, the shell rewrites only this copy.
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/mouse.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
RC=$JANTAR_LABWC_DIR/rc.xml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
click() { $TI move "$1" "$2" sleep 200 click left sleep 1200 >>"$D/ti.log" 2>&1; }

"$REL/jantar-settings" --page mouse >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 2
shot "$D/mouse-1.png"
check "page runs" 'kill -0 $SP 2>/dev/null'
check "the defaults reach labwc" 'grep -q "<tap>yes</tap>" "$RC" && grep -q "category=\"non-touch\"" "$RC"'

# "Tap to click" and the mouse's speed slider in the 720 px wide window.
click "${TAP_X:-483}" "${TAP_Y:-475}"
check "a switch is written" 'grep -q "^tap = false" "$TOML"'
check "labwc gets it" 'grep -q "<tap>no</tap>" "$RC"'
click "${SPEED_X:-840}" "${SPEED_Y:-178}"
check "the slider is written ($(grep '^speed' "$TOML" | head -1))" 'grep -qE "^speed = 0\.[0-9]" "$TOML"'
check "labwc gets the speed ($(grep -o '<pointerSpeed>[^<]*' "$RC" | head -1))" 'grep -q "<pointerSpeed>0\.[0-9]*[1-9]" "$RC"'
check "labwc reads it without complaint" '! grep -qi "libinput.*\(error\|invalid\)" "$D/labwc.log" 2>/dev/null'
shot "$D/mouse-2.png"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
