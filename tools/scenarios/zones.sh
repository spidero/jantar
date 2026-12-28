#!/usr/bin/env bash
# Window zones ([windows] zones) in headless labwc: the shortcuts for one and two thirds, a
# window dragged with Super held and dropped on a third, two thirds and a quarter, then a set
# turned off on the settings' Appearance page.
#
#   tools/scenarios/zones.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
# Needs foot and python3.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-zones.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH"/{config/jantar,data,state,desk}
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#3a5a7a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
[panel.widget.launcher]
size = 32
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH JANTAR_SETTINGS_SIZE=940x640 \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 50 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/zones.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
keys() { ti key Shift_L sleep 400 "$@" sleep 500; }

# place: "x y right bottom" of the window's inside (its colour fills it), in pixels.
place() {
    grim -t ppm - | python3 -c '
import sys
data = sys.stdin.buffer.read()
_, size, _, px = data.split(b"\n", 3)
w, h = map(int, size.split())
want = bytes((255, 0, 255))
row = [y for y in range(h) if want * 20 in px[y * w * 3:(y + 1) * w * 3]]
if row:
    line = px[row[len(row) // 2] * w * 3:][:w * 3]
    x = [i for i in range(w) if line[i * 3:i * 3 + 3] == want]
    print(x[0], row[0], x[-1] + 1, row[-1] + 1)
'
}
# in_zone X0 Y0 X1 Y1: the window fills that part (percent) of the screen above the panel.
# A terminal takes whole cells only, and there is a title bar: some pixels less are fine.
in_zone() {
    local x y r b
    PLACE=$(place)
    read -r x y r b <<<"$PLACE"
    python3 - "$1" "$2" "$3" "$4" "${x:-0}" "${y:-0}" "${r:-0}" "${b:-0}" <<'PY'
import sys
x0, y0, x1, y1, x, y, r, b = map(int, sys.argv[1:])
w, h = 1280 / 100, 680 / 100
ok = 0 <= x - x0 * w < 12 and 0 <= x1 * w - r < 20 and 0 <= y - y0 * h < 45 and 0 <= y1 * h - b < 30
sys.exit(not ok)
PY
}

ti move 5 5 sleep 300 # warm up the virtual pointer
LC_ALL=C.UTF-8 foot --app-id jantar-demo --title Strefy -o colors.background=ff00ff -W 60x15 sh -c 'printf "\033[?25l"; sleep 60' >/dev/null 2>&1 &
W=$!
sleep 1.2

keys key super+ctrl+Left
check "left third ($(place))" 'in_zone 0 0 33 100'
keys key super+ctrl+Down
check "middle third ($(place))" 'in_zone 33 0 67 100'
keys key super+ctrl+Right
check "right third ($(place))" 'in_zone 67 0 100 100'
keys key super+shift+Left
check "two thirds left ($(place))" 'in_zone 0 0 67 100'
keys key super+shift+Right
check "two thirds right ($(place))" 'in_zone 33 0 100 100'
keys key super+Left key super+Up
check "a quarter with two arrows ($(place))" 'in_zone 0 0 50 50'

# drag X Y NAME: from the title bar with Super held, dropped there.
drag() {
    local x y r b
    read -r x y r b <<<"$(place)"
    ti key Shift_L sleep 300 move $(((x + r) / 2)) $((y - 12)) press left sleep 150 \
        move $(((x + r) / 2 + 30)) $((y + 20)) sleep 100 down Super_L sleep 100 move "$1" "$2" sleep 100 move $(($1 + 2)) "$2" \
        sleep 900 release left sleep 100 up Super_L sleep 500 &
    local t=$!
    sleep 1.5
    shot "$D/zones-$3.png"
    wait $t
}
drag 640 340 middle
check "dropped in the middle: the middle third ($(place))" 'in_zone 33 0 67 100'
drag 420 340 two-thirds
check "a bit to the left: two thirds ($(place))" 'in_zone 0 0 67 100'
drag 1100 600 quarter
check "near a corner: a quarter ($(place))" 'in_zone 50 50 100 100'

# Without a modifier the window just moves.
read -r x y r b <<<"$(place)"
ti move $(((x + r) / 2)) $((y - 12)) press left sleep 150 move 800 380 sleep 100 move 700 350 sleep 100 move 640 340 sleep 300 release left sleep 500
check "without a key it only moves ($(place))" '! in_zone 50 50 100 100 && ! in_zone 33 0 67 100 && ! in_zone 0 0 67 100'
kill "$W" 2>/dev/null

"$REL/jantar-settings" --page appearance >"$D/settings.log" 2>&1 &
SP=$!
sleep 1.5
ti move 700 400 sleep 200 scroll 60 sleep 800
shot "$D/zones-settings.png"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null

sed -i 's/^\[term\]/[windows]\nzones = ["quarters"]\n[term]/' "$TOML"
sleep 1.2
check "only quarters: written for labwc at once" \
    '[[ $(grep -c "<region " "$JANTAR_LABWC_DIR/rc.xml") == 4 ]] && ! grep -q SnapToRegion "$JANTAR_LABWC_DIR/rc.xml"'
check "the shell runs" '"$BIN" msg version >/dev/null 2>&1'
