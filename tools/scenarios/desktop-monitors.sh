#!/usr/bin/env bash
# Desktop icons and tiles on two monitors, in headless labwc with two outputs: an icon
# with a file and a system icon are dragged from the main monitor to the other one (their
# places saved with its name), the wallpaper menu there is the same as on the main one
# (a new folder lands where it opened), a tile is dragged across; the other monitor
# switched off sends its icons to the main one for the time being, switched on brings them
# back to their places.
#
#   tools/scenarios/desktop-monitors.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    # Monitor positions, scale and switching outputs off come from wlr-randr.
    if ! command -v wlr-randr >/dev/null; then
        echo "desktop-monitors.sh: needs wlr-randr (apt install wlr-randr)" >&2
        exit 1
    fi
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktop-monitors.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    P=$SCRATCH/data/jantar/plugins
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/home/Desktop" "$SCRATCH/data/Trash/files" \
        "$SCRATCH/data/Trash/info" "$SCRATCH/state" "$SCRATCH/cache" "$P/counter"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
[term]
autostart = false
[[desktop.tiles]]
plugin = "counter"
x = 600
y = 100
TOML
    printf 'return { view = function() return { text = "count 0", title = "Counter" } end }\n' \
        >"$P/counter/plugin.lua"
    printf 'title = "Counter"\nplaces = ["desktop"]\n' >"$P/counter/plugin.toml"
    printf 'XDG_DESKTOP_DIR="%s/home/Desktop"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    touch "$SCRATCH/home/Desktop/b.txt" "$SCRATCH/home/Desktop/notatki.txt"
    # Nothing the system has may start: xdg-open only notes what it was given.
    mkdir -p "$SCRATCH/bin"
    printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s/xdg-open.log"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/xdg-open"
    export PATH=$SCRATCH/bin:$PATH
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    # Only our plugin: no system data dirs with installed ones.
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug \
        LANG=en_US.UTF-8 SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --outputs 2 --timeout 60 \
        --script "$ROOT/tools/scenarios/desktop-monitors.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 2560 720"
D=$(dirname "$LOG")
DESK=$SCRATCH/home/Desktop
STATE=$SCRATCH/state/jantar/desktop-icons
CONF=$SCRATCH/config/jantar/jantar.toml

pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# "HEADLESS-1 3 (0 away), HEADLESS-2 2 (0 away)", monitors in name order.
layout() { grep 'desktop: icons on' "$LOG" | tail -1 | sed 's/.*desktop: icons on //; s/, /\n/g' | sort | paste -sd, | sed 's/,/, /g'; }
# The expected layout from "NAME COUNT (AWAY away)" pieces, in name order.
want() { printf '%s\n' "$@" | sort | paste -sd, | sed 's/,/, /g'; }
# x of output $1 in the layout (headless labwc puts HEADLESS-2 at 0).
xpos() { wlr-randr | awk -v o="$1" '$1 == o { on = 1 } on && /Position:/ { split($2, p, ","); print p[1]; exit }'; }

$TI move 600 400 sleep 300
PRIMARY=$(grep -o 'panel on [A-Z0-9-]*' "$LOG" | head -1 | awk '{print $3}')
OTHER=$([[ $PRIMARY == HEADLESS-1 ]] && echo HEADLESS-2 || echo HEADLESS-1)
PX=$(xpos "$PRIMARY")
OX=$(xpos "$OTHER")
echo "primary: $PRIMARY at $PX, other: $OTHER at $OX" >>"$RESULT"
shot "$D/monitors-1.png"
check "icons start on the main monitor" '[[ $(layout) == "$(want "$PRIMARY 4 (0 away)" "$OTHER 0 (0 away)")" ]]'

# Cells are 96 px wide, 100 high, from (8, 8): computer (0,0), trash (0,1), b.txt (0,2),
# notatki.txt (0,3).
ix() { echo $((PX + 8 + 48)); }
iy() { echo $((8 + $1 * 100 + 30)); }

# A file (drag and drop) to the other monitor, near (400, 300) there.
X=$(ix); Y=$(iy 3)
$TI move "$X" "$Y" press left sleep 100 move $((X + 40)) "$Y" sleep 50 \
    move $((OX + 300)) 250 sleep 100 move $((OX + 400)) 300 sleep 150 release left sleep 500
check "a file icon moves to the other monitor" 'grep -qP "^@$OTHER\t\d+\t\d+\tnotatki.txt$" "$STATE"'
# A system icon (no file: the pointer stays with it) to near (700, 300).
X=$(ix); Y=$(iy 0)
$TI move "$X" "$Y" press left sleep 100 move $((X + 40)) "$Y" sleep 50 \
    move $((OX + 600)) 250 sleep 100 move $((OX + 700)) 300 sleep 150 release left sleep 500
shot "$D/monitors-2-moved.png"
check "the computer icon moves too" '[[ $(grep -c "^@$OTHER" "$STATE") == 2 ]]'
check "both shown there" '[[ $(layout) == "$(want "$PRIMARY 2 (0 away)" "$OTHER 2 (0 away)")" ]]'

# The wallpaper menu on the other monitor: the same as on the main one, "New folder" first.
$TI move $((OX + 500)) 500 click right sleep 400
shot "$D/monitors-3-menu.png"
$TI move $((OX + 540)) 514 sleep 100 click left sleep 600
$REL/jantar-testinput key Shift_L sleep 400 key Escape sleep 300
check "a new folder from the other monitor's menu" '[[ -d $DESK/New\ folder ]]'
check "it stands on the other monitor" 'grep -qP "^@$OTHER\t\d+\t\d+\tNew folder$" "$STATE"'
$TI move $((PX + 500)) 500 click right sleep 400
shot "$D/monitors-3-menu-main.png"
$TI key Escape sleep 200 move $((PX + 700)) 600 click left sleep 200

# The tile (600, 100 on the main monitor) to the other monitor.
TX=$((PX + 650)); TY=150
$TI move "$TX" "$TY" press left sleep 100 move $((TX + 40)) "$TY" sleep 50 \
    move $((OX + 300)) 450 sleep 100 move $((OX + 350)) 450 sleep 150 release left sleep 600
check "the tile moves to the other monitor" 'grep -q "output = \"$OTHER\"" "$CONF"'
check "and is shown there" 'grep "desktop: tile counter on" "$LOG" | tail -1 | grep -q "on $OTHER"'

# The other monitor goes away: its icons wait on the main one, their places kept.
wlr-randr --output "$OTHER" --off
sleep 1
shot "$D/monitors-4-off.png"
check "icons of a monitor switched off wait on the main one" '[[ $(layout) == "$PRIMARY 5 (3 away)" ]]'
check "their places are kept" '[[ $(grep -c "^@$OTHER" "$STATE") == 3 ]]'
check "the tile waits on the main one" 'grep "desktop: tile counter on" "$LOG" | tail -1 | grep -q "on $PRIMARY"'
wlr-randr --output "$OTHER" --on
sleep 1
shot "$D/monitors-5-on.png"
check "back on their monitor when it is on again" '[[ $(layout) == "$(want "$PRIMARY 2 (0 away)" "$OTHER 3 (0 away)")" ]]'
check "the tile too" 'grep "desktop: tile counter on" "$LOG" | tail -1 | grep -q "on $OTHER"'

grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
grep -E 'desktop' "$LOG" | tail -14 >>"$RESULT"
