#!/usr/bin/env bash
# A different wallpaper on each monitor, in headless labwc with two outputs: the common
# picture on one, [wallpaper.monitors.HEADLESS-2] on the other; the desktop menu on the
# second monitor opens the settings on that monitor; a thumbnail clicked there writes its
# own picture; without the section both monitors show the common one again. Then monitor 2
# gets a slideshow of its own (stepped by `msg wallpaper-next`) while monitor 1 keeps the
# common picture and then the common gradient; the settings show monitor 2's mode.
#
#   tools/scenarios/wallpaper-monitors.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    # Monitor positions, scale and switching outputs off come from wlr-randr.
    if ! command -v wlr-randr >/dev/null; then
        echo "wallpaper-monitors.sh: needs wlr-randr (apt install wlr-randr)" >&2
        exit 1
    fi
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-wallmon.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/pics"
    python3 -I - "$SCRATCH/pics" <<'PY'
import sys
from PIL import Image
for name, rgb in (("a-red", (200, 30, 30)), ("b-blue", (30, 60, 200)), ("c-green", (30, 180, 40))):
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
image = "$SCRATCH/pics/a-red.png"
[wallpaper.slideshow]
dir = "$SCRATCH/pics"
[wallpaper.monitors.HEADLESS-2]
image = "$SCRATCH/pics/b-blue.png"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    # Icons off: the desktop menu is "Add a tile…", "Desktop settings…".
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache \
        LANG=${LANG_TEST:-en_US.UTF-8} SCRATCH JANTAR_LOG=debug
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --outputs 2 --timeout 50 \
        --script "$ROOT/tools/scenarios/wallpaper-monitors.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 2560 720"
D=$(dirname "$LOG")
CONF=$SCRATCH/config/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# color PNG X Y: "r g b" of one pixel.
color() { python3 -I -c 'import sys; from PIL import Image; print(*Image.open(sys.argv[1]).convert("RGB").getpixel((int(sys.argv[2]), int(sys.argv[3]))))' "$@"; }
# is R G B WANT: the pixel is close to the named color.
is() {
    local r=$1 g=$2 b=$3
    case $4 in
        red) ((r > 150 && g < 80 && b < 80)) ;;
        blue) ((b > 150 && r < 80 && g < 110)) ;;
        green) ((g > 130 && r < 80 && b < 90)) ;;
    esac
}

# Where each monitor is (labwc may put HEADLESS-2 on the left): middle x of each.
pos() { wlr-randr | awk -v o="$1" '/^[^ ]/ { cur = $1 } cur == o && $1 == "Position:" { split($2, a, ","); print a[1]; exit }'; }
X1=$(( $(pos HEADLESS-1) + 640 ))
X2=$(( $(pos HEADLESS-2) + 640 ))
echo "HEADLESS-1 at x $X1, HEADLESS-2 at x $X2" >>"$RESULT"
sleep 2.5
shot "$D/monitors-1.png"
check "monitor 1 shows the common picture" "is \$(color '$D/monitors-1.png' \$X1 300) red"
check "monitor 2 shows its own picture" "is \$(color '$D/monitors-1.png' \$X2 300) blue"

# The desktop menu on monitor 2: the settings open on that monitor.
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
$TI move $((X2 - 20)) 300 sleep 200 click right sleep 500 >>"$D/ti.log" 2>&1
shot "$D/monitors-menu.png"
$TI move $((X2 + 20)) 343 sleep 200 click left sleep 2500 >>"$D/ti.log" 2>&1
SP=$(pgrep -nx jantar-settings)
check "the menu started the settings" "[[ -n '$SP' ]]"
check "on monitor 2" "tr '\\0' ' ' </proc/${SP:-0}/cmdline | grep -q -- '--monitor HEADLESS-2'"
shot "$D/monitors-settings.png"

# A green thumbnail in the gallery: click it, monitor 2 gets it as its own picture.
read -r gx gy < <(python3 -I - "$D/monitors-settings.png" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
w, h = im.size
pts = [(x, y) for y in range(0, h, 3) for x in range(0, w, 3)
       if (lambda p: p[1] > 150 and p[0] < 60 and p[2] < 70)(im.getpixel((x, y)))]
if pts:
    print(sum(p[0] for p in pts) // len(pts), sum(p[1] for p in pts) // len(pts))
else:
    print(0, 0)
PY
)
check "the gallery shows the pictures (green at $gx,$gy)" "[[ ${gx:-0} -gt 0 ]]"
$TI move "${gx:-0}" "${gy:-0}" sleep 200 click left sleep 1500 >>"$D/ti.log" 2>&1
check "the click writes monitor 2's own picture" "grep -q 'c-green.png' '$CONF'"
check "the common picture stays" "grep -q '^image = .*a-red.png' '$CONF'"
kill "${SP:-0}" 2>/dev/null
sleep 1
shot "$D/monitors-2.png"
check "monitor 2 shows the new picture" "is \$(color '$D/monitors-2.png' \$X2 300) green"
check "monitor 1 keeps the common one" "is \$(color '$D/monitors-2.png' \$X1 300) red"
cp "$CONF" "$D/jantar.toml"

# Without the section monitor 2 follows the common picture again (hot reload).
python3 -I - "$CONF" <<'PY'
import sys, re
p = sys.argv[1]
s = open(p).read()
s = re.sub(r"\[wallpaper\.monitors\.HEADLESS-2\]\n(?:[^\[\n].*\n?)*", "", s)
open(p, "w").write(s)
PY
sleep 2
shot "$D/monitors-3.png"
check "without its own picture monitor 2 shows the common one" "is \$(color '$D/monitors-3.png' \$X2 300) red"

# A slideshow of its own on monitor 2 (in name order: red, blue, green).
cat >>"$CONF" <<TOML
[wallpaper.monitors.HEADLESS-2]
mode = "slideshow"
[wallpaper.monitors.HEADLESS-2.slideshow]
dir = "$SCRATCH/pics"
shuffle = false
interval = "1h"
transition = "none"
TOML
sleep 2
ANSWER=$("$BIN" msg wallpaper-next 2>&1)
echo "wallpaper-next: $ANSWER" >>"$RESULT"
sleep 1.5
shot "$D/monitors-4.png"
check "monitor 2's own slideshow steps on" "is \$(color '$D/monitors-4.png' \$X2 300) blue"
check "monitor 1 keeps the common picture" "is \$(color '$D/monitors-4.png' \$X1 300) red"
check "the log names monitor 2's slideshow" "grep -q 'slideshow on HEADLESS-2' '$LOG'"

# The common wallpaper becomes a gradient: monitor 2 keeps its slideshow.
sed -i 's/^mode = "single"$/mode = "gradient"/' "$CONF"
sleep 2.5
shot "$D/monitors-5.png"
check "monitor 1 shows the common gradient" "! is \$(color '$D/monitors-5.png' \$X1 300) red"
check "monitor 2 keeps its slideshow" "is \$(color '$D/monitors-5.png' \$X2 300) blue"

# The settings on monitor 2 show its own mode.
JANTAR_SETTINGS_SIZE=720x620 "$REL/jantar-settings" --page wallpaper --monitor HEADLESS-2 >>"$D/settings.log" 2>&1 &
SP=$!
sleep 3
shot "$D/monitors-settings-mode.png"
kill "$SP" 2>/dev/null
cp "$CONF" "$D/jantar-2.toml"
check "shell alive" 'kill -0 $P 2>/dev/null'
check "no panic" '! grep -q "panicked" "$LOG"'
