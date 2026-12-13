#!/usr/bin/env bash
# The screenshot editor on two monitors in headless labwc: red on HEADLESS-1 (1x), blue on
# HEADLESS-2 (1.5x). A drag from one monitor into the other keeps going across the seam
# and the saved picture has the seam at the right pixel, at the higher scale; a click
# selects the monitor under it; the part of an area over the empty space between monitors
# of different sizes is transparent; the editor ends when a monitor changes.
#
#   tools/scenarios/screenshot-dual.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-shotdual.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin" \
        "$SCRATCH/pics" "$SCRATCH/wall"
    python3 -I - "$SCRATCH/wall" <<'PY'
import sys
from PIL import Image
for name, rgb in (("red", (200, 30, 30)), ("blue", (30, 60, 200))):
    Image.new("RGB", (640, 360), rgb).save(f"{sys.argv[1]}/{name}.png")
PY
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[term]
autostart = false
[desktop]
icons = false
[wallpaper]
mode = "single"
image = "$SCRATCH/wall/red.png"
[wallpaper.monitors.HEADLESS-2]
image = "$SCRATCH/wall/blue.png"
[panel]
length = "100%"
widgets = ["clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\nXDG_PICTURES_DIR="%s/pics"\n' "$SCRATCH" "$SCRATCH" \
        >"$SCRATCH/config/user-dirs.dirs"
    printf '#!/bin/sh\ncat >"%s/clip.png"\n' "$SCRATCH" >"$SCRATCH/bin/wl-copy"
    chmod +x "$SCRATCH/bin/wl-copy"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
        cargo build -q --manifest-path "$ROOT/Cargo.toml" -p jantar-displays --example displays || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=en_US.UTF-8 XDG_PICTURES_DIR=$SCRATCH/pics \
        PATH="$SCRATCH/bin:$PATH" SHOTS=$SCRATCH/pics/Screenshots CLIP=$SCRATCH/clip.png
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --outputs 2 --timeout 90 \
        --script "$ROOT/tools/scenarios/screenshot-dual.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
DISPLAYS=$REL/../debug/examples/displays
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
msg() { "$BIN" msg "$1" 2>&1; }
count() { find "$SHOTS" -name '*.png' 2>/dev/null | wc -l; }
newest() { ls -t "$SHOTS"/*.png 2>/dev/null | head -1; }
size() { python3 -I -c 'from PIL import Image; import sys; print(*Image.open(sys.argv[1]).size)' "$1"; }
# pixel PNG X Y: "r g b a".
pixel() { python3 -I -c 'from PIL import Image; import sys; print(*Image.open(sys.argv[1]).convert("RGBA").getpixel((int(sys.argv[2]), int(sys.argv[3]))))' "$1" "$2" "$3"; }
# near "r g b a" R G B A TOLERANCE
near() { python3 -I -c 'import sys; a=[int(v) for v in sys.argv[1].split()]; b=[int(v) for v in sys.argv[2:6]]; sys.exit(0 if len(a)==4 and all(abs(x-y)<=int(sys.argv[6]) for x,y in zip(a,b)) else 1)' "$@"; }
RED="200 30 30 255"
BLUE="30 60 200 255"

# HEADLESS-1 at 0,0 (1280x720); HEADLESS-2 at 1.5x right of it: logical 1280..2133 x 0..480.
$DISPLAYS apply HEADLESS-1 x=0 y=0 >>"$RESULT" 2>&1
$DISPLAYS apply HEADLESS-2 x=1280 y=0 scale=1.5 >>"$RESULT" 2>&1
sleep 2
$DISPLAYS >>"$RESULT" 2>&1
TI="$REL/jantar-testinput extent 2133 720"
$TI move 1000 300 sleep 500 >>"$D/ti.log" 2>&1

# A drag from the first monitor into the second, over the seam at x=1280.
r=$(msg screenshot-area)
sleep 1
check "the editor is up on two monitors ($r)" "[[ '$r' == ok ]] && grep -q 'choosing an area on 2 monitor' '$LOG'"
$TI move 1180 200 sleep 300 press left sleep 200 move 1300 250 sleep 200 move 1380 300 sleep 1500 \
    release left sleep 800 key Return sleep 300 >>"$D/ti.log" 2>&1 &
TP=$!
sleep 1.8
grim "$D/screenshot-dual.png" && echo "screenshot: $D/screenshot-dual.png" >>"$RESULT"
check "nothing taken while dragging ($(count))" "[[ $(count) == 0 ]]"
wait $TP
sleep 1.5
f=$(newest)
# 200x100 logical across a 1x and a 1.5x monitor: the picture has the higher scale.
check "the picture has the higher scale ($(size "$f"))" "[[ '$(size "$f")' == '300 150' ]]"
# The seam: logical 1280 is 100 logical px in = 150 px.
check "left of the seam is the first monitor ($(pixel "$f" 100 75))" "near '$(pixel "$f" 100 75)' $RED 12"
check "right of the seam is the second ($(pixel "$f" 200 75))" "near '$(pixel "$f" 200 75)' $BLUE 12"
check "the seam is at the right column ($(pixel "$f" 148 75) | $(pixel "$f" 152 75))" \
    "near '$(pixel "$f" 148 75)' $RED 12 && near '$(pixel "$f" 152 75)' $BLUE 12"
check "and it is on the clipboard" "cmp -s '$f' '$CLIP'"

# A click on the second monitor selects it, whole; Enter takes it: its own pixels, 1.5x.
msg screenshot-area >/dev/null
sleep 1
$TI move 1700 240 sleep 300 click left sleep 400 key Return sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
f=$(newest)
check "a click selects the second monitor ($(size "$f"))" "[[ '$(size "$f")' == '1280 720' ]]"
check "all of it blue ($(pixel "$f" 5 5), $(pixel "$f" 1270 710))" \
    "near '$(pixel "$f" 5 5)' $BLUE 12 && near '$(pixel "$f" 1270 710)' $BLUE 12"

# The second monitor moved down 300: the area above it, beside the first, is empty space.
$DISPLAYS apply HEADLESS-2 x=1280 y=300 >>"$RESULT" 2>&1
sleep 2
TI="$REL/jantar-testinput extent 2133 780"
$TI move 1000 300 sleep 500 >>"$D/ti.log" 2>&1
msg screenshot-area >/dev/null
sleep 1
# 1200,200 to 1400,500: 80 px on the first monitor, then above the second (empty to y=300), then it.
$TI move 1200 200 sleep 300 press left sleep 200 move 1300 400 sleep 200 move 1400 500 sleep 400 \
    release left sleep 300 key Return sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
f=$(newest)
# At the second monitor's scale (1.5 again, as a mode change keeps it): 300x450.
check "an area over the empty space ($(size "$f"))" "[[ '$(size "$f")' == '200 300' || '$(size "$f")' == '300 450' ]]"
w=$(size "$f" | cut -d' ' -f1)
k=$(( w / 200 ))
x=$(( 130 * w / 200 ))
check "the empty space is transparent ($(pixel "$f" "$x" 20))" "[[ $(pixel "$f" "$x" 20 | cut -d' ' -f4) == 0 ]]"
check "the first monitor's part is red ($(pixel "$f" 10 20))" "near '$(pixel "$f" 10 20)' $RED 12"
check "the second's part is blue ($(pixel "$f" "$x" $(( 250 * w / 200 ))))" \
    "near '$(pixel "$f" "$x" $(( 250 * w / 200 )))' $BLUE 12"

# A monitor changing while choosing ends the editor.
msg screenshot-area >/dev/null
sleep 1
$DISPLAYS apply HEADLESS-2 x=1280 y=0 >>"$RESULT" 2>&1
sleep 1.5
check "the editor ends when a monitor moves" "grep -q 'screenshot: cancelled' '$LOG'"
n=$(count)
check "and takes nothing ($n)" "[[ $n == 3 ]]"
check "the shell survived" "kill -0 $P"
check "no panics" "! grep -q panicked '$LOG'"
