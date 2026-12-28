#!/usr/bin/env bash
# The screensaver in headless labwc, with the minute shortened to a second
# (JANTAR_IDLE_UNIT_MS=1000): after 2 "minutes" without use the wallpaper comes back
# blurred and dimmed, with the clock, and the drift lights move; a pointer move ends it;
# the settings' preview (IPC "screensaver") shows it at once and ignores the first moment;
# the screens go off later and the lights stop; then a plugin's board of cells in their
# place, which knows where the clock stands and ends with the screensaver.
#
#   tools/scenarios/screensaver.sh [--no-build]
#   IMAGE=picture.jpg tools/scenarios/screensaver.sh   (screenshots with a real wallpaper;
#                                                        the colour checks then fail)
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-saver.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/pics" "$SCRATCH/data/jantar/plugins"
    # Green cells wherever no panel stands, every second column moving on; a line in the log
    # for each step.
    cat >"$SCRATCH/data/jantar/plugins/stripes.lua" <<'LUA'
local p = { rows = 54 }
local n = 0
local function run() jantar.timer(0.2, function() n = n + 1; print("step " .. n); run() end) end
function p.init() run() end
function p.view(place, _, board)
  if place ~= "screensaver" then return "no board" end
  local out = {}
  for i = 1, board.width * board.height do
    local panel = board.mask and board.mask:sub(i, i) == "1"
    out[i] = not panel and (i + n) % 2 == 0 and "a" or "."
  end
  return { cells = { width = board.width, height = board.height, data = table.concat(out), colors = { a = "#00c000" } } }
end
return p
LUA
    # Yellow on the left, blue on the right: the blur shows at the edge between them.
    python3 -I - "$SCRATCH/pics/split.png" <<'PY'
import sys
from PIL import Image
im = Image.new("RGB", (640, 360), (240, 200, 40))
im.paste((30, 60, 200), (320, 0, 640, 360))
im.save(sys.argv[1])
PY
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
image = "${IMAGE:-$SCRATCH/pics/split.png}"
[desktop]
icons = false
[term]
autostart = false
[screensaver]
after = 2
dim = 0.5
clock = true
animation = "drift"
[power]
screen_off_after = 7
lock_after = 0
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache \
        XDG_DATA_HOME=$SCRATCH/data \
        JANTAR_LOG=debug LANG=${LANG_TEST:-en_US.UTF-8} JANTAR_IDLE_UNIT_MS=1000
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/screensaver.sh"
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
count() { grep -c "$1" "$LOG"; }
wait_for() { for _ in $(seq 50); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
# color PNG X Y: "r g b" of one pixel.
color() { python3 -I -c 'import sys; from PIL import Image; print(*Image.open(sys.argv[1]).convert("RGB").getpixel((int(sys.argv[2]), int(sys.argv[3]))))' "$@"; }
red() { color "$@" | cut -d' ' -f1; }
# white PNG: near-white pixels in the middle of the screen (the clock).
white() {
    python3 -I -c 'import sys; from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB").crop((340, 180, 940, 540))
print(sum(1 for p in im.getdata() if min(p) > 225))' "$1"
}
# differ A B: pixels that changed between two screenshots, outside the clock.
differ() {
    python3 -I -c 'import sys; from PIL import Image, ImageChops
a, b = (Image.open(p).convert("RGB") for p in sys.argv[1:3])
d = ImageChops.difference(a, b).convert("L")
d.paste(0, (340, 180, 940, 540))
print(sum(1 for v in d.getdata() if v > 2))' "$1" "$2"
}

# Headless labwc has a seat only once the virtual pointer comes: the counting starts then.
$TI move 1200 100 sleep 200 >>"$D/ti.log" 2>&1
wait_for 'idle: screensaver after 2 min' "$LOG"
shot "$D/before.png"
sleep 2.8
check "shown after 2 s idle" "[[ \$(count 'screensaver shown on 1 output') -eq 1 ]]"
shot "$D/saver-1.png"
sleep 1.5
shot "$D/saver-2.png"
y0=$(red "$D/before.png" 100 300); y1=$(red "$D/saver-1.png" 100 300)
check "the wallpaper is dimmed (red $y0 -> $y1)" "(( y1 < y0 * 7 / 10 && y1 > y0 / 4 ))"
e0=$(red "$D/saver-1.png" 100 120); e1=$(red "$D/saver-1.png" 634 120)
check "and blurred at the edge (red $e0 at the side, $e1 at the edge)" "(( e1 < e0 - 10 ))"
w=$(white "$D/saver-1.png")
check "the clock is drawn ($w white pixels)" "(( w > 300 ))"
moved=$(differ "$D/saver-1.png" "$D/saver-2.png")
check "the lights drift ($moved pixels changed)" "(( moved > 200 ))"
check "the panel is covered" "[[ \$(color '$D/saver-1.png' 640 712) != \$(color '$D/before.png' 640 712) ]]"

$TI move 1100 150 sleep 400 >>"$D/ti.log" 2>&1
check "a pointer move ends it" "[[ \$(count 'screensaver hidden') -eq 1 ]]"
shot "$D/after.png"
a=$(red "$D/after.png" 100 300)
check "the wallpaper is back (red $a)" "(( a > y0 - 10 ))"

# The settings' preview: at once, and the hand still on the mouse does not end it.
r=$("$BIN" msg screensaver 2>&1)
check "IPC screensaver answers ok ($r)" "[[ '$r' == ok ]]"
sleep 0.3
check "the preview shows" "[[ \$(count 'screensaver shown on 1 output(s) (Preview)') -eq 1 ]]"
$TI move 1000 200 sleep 200 >>"$D/ti.log" 2>&1
check "a move in the first moment keeps it" "[[ \$(count 'screensaver hidden') -eq 1 ]]"
sleep 1.2
$TI move 900 250 sleep 400 >>"$D/ti.log" 2>&1
check "a move later ends it" "[[ \$(count 'screensaver hidden') -eq 2 ]]"

# Left alone: the screensaver, then the screens go off and the lights stop.
sleep 7.8
check "the screens go off later" "grep -q 'idle: screens off$' '$LOG'"
check "the lights stop then" "grep -q 'screensaver paused' '$LOG'"
$TI move 800 300 sleep 400 >>"$D/ti.log" 2>&1
check "a move brings everything back" "[[ \$(count 'screensaver hidden') -eq 3 ]] && grep -q 'idle: screens on' '$LOG'"

# A plugin's board instead of the lights: it runs only while the screensaver is shown.
check "the plugin does not run before" "! grep -q 'stripes' '$LOG'"
sed -i 's/^animation = .*/animation = "stripes"/' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 0.8
"$BIN" msg screensaver >/dev/null 2>&1
sleep 0.7
shot "$D/cells-1.png"
sleep 0.9
shot "$D/cells-2.png"
moved=$(differ "$D/cells-1.png" "$D/cells-2.png")
check "the cells move ($moved pixels changed)" "(( moved > 20000 ))"
w=$(white "$D/cells-2.png")
check "the clock stands over them ($w white pixels)" "(( w > 300 ))"
$TI move 700 350 sleep 400 >>"$D/ti.log" 2>&1
check "a move ends it too" "[[ \$(count 'screensaver hidden') -eq 4 ]]"
sleep 0.3
steps=$(count 'step ')
sleep 0.8
check "and the plugin with it ($steps steps)" "(( steps > 3 )) && [[ \$(count 'step ') -eq $steps ]]"
# One that is not installed: the picture alone.
sed -i 's/^animation = .*/animation = "nothing-here"/' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 0.8
"$BIN" msg screensaver >/dev/null 2>&1
sleep 0.7
check "an unknown animation is named in the log" "grep -q 'nothing-here.*not an installed plugin' '$LOG'"
check "no panics" "! grep -q panicked '$LOG'"
