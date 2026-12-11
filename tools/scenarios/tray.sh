#!/usr/bin/env bash
# The system tray in headless labwc on a private session bus: the shell is the
# StatusNotifierWatcher (after another one left), shows a test item's picture, passes clicks and the wheel on,
# follows a new icon, shows the item's dbusmenu (submenus flattened, a hidden row left
# out) and sends a row's click, drops items whose program ended, and opens the menu
# of an item without Activate (libappindicator) on a left click.
#
#   tools/scenarios/tray.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-tray.XXXXXX")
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
widgets = ["launcher", "spacer", "tray", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        TRAY_ITEM="$ROOT/tools/scenarios/tray-item.py" ITEM_LOG=$SCRATCH/item.log
    # A private bus: the tray of the session running the test stays out of it. Another
    # program is the watcher when the shell starts.
    export WATCHER_PID=$SCRATCH/watcher.pid
    dbus-run-session -- bash -c '
        python3 "$TRAY_ITEM" "$ITEM_LOG" --watcher & echo $! >"$WATCHER_PID"
        for _ in $(seq 30); do grep -q watcher "$ITEM_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 40 --script "$0/tools/scenarios/tray.sh"
        kill $(cat "$WATCHER_PID") 2>/dev/null' "$ROOT"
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
# The tray's place in the last panel layout: "x w".
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^tray:' | awk -F'[:,]' '{print $2, $4}'
}
# Pixels of a colour ("r g b", each within 40) in the tray's place: count FILE X W COLOUR.
count() {
    python3 -I - "$@" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
x, w = int(sys.argv[2]), int(sys.argv[3])
want = [int(c) for c in sys.argv[4].split()]
print(sum(1 for px in range(x, x + w) for py in range(680, 720)
          if all(abs(a - c) < 40 for a, c in zip(im.getpixel((px, py)), want))))
PY
}
wait_for() { for _ in $(seq 30); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }

$TI move 600 300 sleep 500 >>"$D/ti.log" 2>&1
check "another program is the watcher: the shell is a host" "grep -q 'another program is the watcher' '$LOG'"
kill "$(cat "$WATCHER_PID")"
wait_for 'serving org.kde.StatusNotifierWatcher' "$LOG"
check "it leaves: the shell takes over" "grep -q 'the other watcher left, serving org.kde.StatusNotifierWatcher' '$LOG'"
read -r x w < <(place)
check "no items: no room taken (w $w)" "[[ $w -eq 0 ]]"

python3 "$TRAY_ITEM" "$ITEM_LOG" &
item=$!
wait_for 'tray: 1 items shown' "$LOG"
sleep 0.3
read -r x w < <(place)
shot "$D/tray-red.png"
n=$(count "$D/tray-red.png" "$x" "$w" "255 0 0")
check "an item shows its picture (x $x, w $w, $n red px)" "[[ $n -gt 150 ]]"
cx=$((x + w / 2))

$TI move "$cx" 700 sleep 200 click left sleep 400 >>"$D/ti.log" 2>&1
check "a left click activates it" "grep -q '^Activate' '$ITEM_LOG'"
$TI click middle sleep 600 >>"$D/ti.log" 2>&1
shot "$D/tray-green.png"
n=$(count "$D/tray-green.png" "$x" "$w" "0 255 0")
check "middle: SecondaryActivate, and the new icon shows ($n green px)" \
    "grep -q '^SecondaryActivate' '$ITEM_LOG' && [[ $n -gt 150 ]]"
$TI scroll -1 sleep 400 >>"$D/ti.log" 2>&1
check "the wheel goes to it" "grep -q \"^Scroll (120, 'vertical')\" '$ITEM_LOG'"

$TI click right sleep 600 >>"$D/ti.log" 2>&1
shot "$D/tray-menu.png"
check "right: its menu, submenu flattened, hidden row left out" "grep -q 'tray menu of .* opened (6 rows)' '$LOG'"
# The menu grows up from the panel: its last row (Quit) is just above it.
$TI move "$((cx - 80))" 683 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
check "a menu row's click reaches it" "grep -q '^Event 6 clicked' '$ITEM_LOG'"
wait_for 'tray: 0 items shown' "$LOG"
read -r x w < <(place)
check "its program ended: the item goes (w $w)" "grep -q 'tray: item .* gone' '$LOG' && [[ $w -eq 0 ]]"
wait $item 2>/dev/null

# libappindicator style: a path alone, no Activate; a left click opens the menu.
python3 "$TRAY_ITEM" "$ITEM_LOG" --path &
item=$!
wait_for 'tray: 1 items shown' "$LOG"
sleep 0.3
$TI move "$cx" 700 sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
check "an item without Activate opens its menu on a left click" \
    "grep -q 'tray menu of :[0-9.]*/org/ayatana/NotificationItem/test opened' '$LOG'"
$TI move 600 300 sleep 100 click left sleep 300 >>"$D/ti.log" 2>&1
kill $item 2>/dev/null
wait $item 2>/dev/null
sleep 0.5
check "a killed program's item goes" "[[ \$(grep -c 'tray: item .* gone' '$LOG') -eq 2 ]]"
check "no panics" "! grep -q panicked '$LOG'"
