#!/usr/bin/env bash
# Icon magnification in headless labwc: the panel surface gets a transparent room above
# the bar, icons under the pointer grow into it, a click in the room reaches the
# wallpaper (the input region is the bar only).
#
#   tools/scenarios/magnify.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v python3 >/dev/null || { echo "needs python3" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-magnify.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/desk"
    # Four pinned programs from x = 4 (40 px each), icons from the system theme.
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["pinned", "spacer", "clock"]
[panel.magnify]
enabled = true
scale = 1.6
range = 2
[panel.widget.pinned]
apps = ["a.desktop", "b.desktop", "c.desktop", "d.desktop"]
TOML
    n=0
    for icon in utilities-terminal system-file-manager accessories-text-editor preferences-system; do
        id=$(printf "\\x$(printf %x $((97 + n)))")
        printf '[Desktop Entry]\nType=Application\nName=%s\nExec=true\nIcon=%s\n' "$id" "$icon" \
            >"$SCRATCH/data/applications/$id.desktop"
        n=$((n + 1))
    done
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 30 \
        --script "$ROOT/tools/scenarios/magnify.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
# Pixels in the room above the bar (y 673..679, x 0..200) that differ from the wallpaper.
lit() {
    python3 -I - "$1" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
bg = (0x14, 0x24, 0x3a)
n = sum(1 for x in range(0, 200) for y in range(673, 680)
        if max(abs(a - b) for a, b in zip(im.getpixel((x, y)), bg)) > 24)
print(n)
PY
}

sleep 1
# Thickness 40 + room ceil(40 * 0.6 * 1.6 - 32) = 7.
grep -q 'panel drawn 1280x47' "$LOG" && pass "the surface has room for magnified icons" \
    || fail "surface size: $(grep -o 'panel drawn [0-9x]*' "$LOG" | tail -1)"
$TI move 600 400 sleep 300 >"$D/ti.log" 2>&1
shot "$D/magnify-0.png"
before=$(lit "$D/magnify-0.png")
[[ $before -lt 10 ]] && pass "the room is transparent without the pointer" || fail "room not empty: $before px"
# Over the second icon (x 44..84).
$TI move 64 700 sleep 200 move 66 701 sleep 400 >>"$D/ti.log" 2>&1
shot "$D/magnify-1.png"
after=$(lit "$D/magnify-1.png")
[[ $after -gt 20 ]] && pass "icons under the pointer grow into the room ($after px)" || fail "no magnified icon: $after px"
# The pointer leaves: back to normal.
$TI move 600 400 sleep 400 >>"$D/ti.log" 2>&1
shot "$D/magnify-2.png"
back=$(lit "$D/magnify-2.png")
[[ $back -lt 10 ]] && pass "icons shrink back when the pointer leaves" || fail "room not empty after leaving: $back px"
# CPU while the pointer sweeps over the icons (about 60 moves a second for 2 s).
ticks() { awk '{print $14 + $15}' "/proc/$P/stat"; }
moves=""
for k in $(seq 0 119); do moves+=" move $((4 + (k * 3) % 160)) 700 sleep 16"; done
t0=$(ticks); s0=$(date +%s%N)
$TI $moves >>"$D/ti.log" 2>&1
t1=$(ticks); s1=$(date +%s%N)
cpu=$(( (t1 - t0) * 1000000000 / $(getconf CLK_TCK) * 100 / (s1 - s0) ))
echo "PASS cpu while magnifying: ${cpu}% of one core" >>"$RESULT"
$TI move 600 400 sleep 300 >>"$D/ti.log" 2>&1
# A right click in the room (above the clock) reaches the wallpaper: its menu opens.
$TI move 1240 675 sleep 200 click right sleep 600 >>"$D/ti.log" 2>&1
grep -q 'desktop menu opened' "$LOG" && pass "clicks in the room go through to the wallpaper" || fail "the room took the click"
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
