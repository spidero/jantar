#!/usr/bin/env bash
# amber's sidebar: the home folder, its usual folders and the Trash on the left, a click
# takes the active panel there; a folder is added by the right button and taken off the
# same way; at the bottom what the file under the cursor is (type, size, permissions,
# owner), and what a plugin with details adds; Ctrl+B hides it and keeps that in
# [amber] sidebar; a menu's item over it runs; the line right of it is dragged and its
# width remembered; the line between the panels shows a percentage while it is dragged.
# Works only in a scratch folder.
#
#   tools/scenarios/amber-sidebar.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots
# amber-sidebar-*.png next to it; exit status 1 on a failure.
set -uo pipefail
if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-sidebar.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    H=$SCRATCH/home
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" \
        "$H/Pulpit" "$H/Dokumenty/projekt" "$H/Pobrane" "$H/Muzyka"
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
TOML
    cat >"$SCRATCH/config/user-dirs.dirs" <<'DIRS'
XDG_DESKTOP_DIR="$HOME/Pulpit"
XDG_DOCUMENTS_DIR="$HOME/Dokumenty"
XDG_DOWNLOAD_DIR="$HOME/Pobrane"
XDG_MUSIC_DIR="$HOME/Muzyka"
XDG_PICTURES_DIR="$HOME/Obrazy"
DIRS
    printf 'hello\n' >"$H/a.txt"
    # Packed for the plugin's jantar.unpack (in Dokumenty: the home folder's count stays).
    mkdir -p "$H/Dokumenty"
    printf 'xz-ok' | xz >"$H/Dokumenty/.packed.xz"
    chmod 640 "$H/a.txt"
    printf 'report\n' >"$H/Dokumenty/raport.txt"
    # A plugin with details of text files: its lines under amber's own.
    P=$SCRATCH/data/jantar/plugins/about
    mkdir -p "$P"
    cat >"$P/plugin.toml" <<'TOML'
version = "1.0.0"
places = ["amber"]
match = ["*.txt"]
details = true
TOML
    cat >"$P/plugin.lua" <<'LUA'
return { details = function(path, info, more)
  local text = jantar.read_bytes(path, 0, 100) or ""
  -- Later lines (more) once a command has ended, with something unpacked from xz.
  jantar.run("echo later", function(out)
    local packed = jantar.read_bytes(path:gsub("[^/]*$", "Dokumenty/.packed.xz"), 0, 1000) or ""
    more({ { "Later", out:match("%S+") }, { "Unpacked", jantar.unpack(packed, "xz") or "none" } })
  end)
  return { { "Words", select(2, text:gsub("%S+", "")) }, { "First", text:match("^%S*") } }
end }
LUA
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/none JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        HOME=$SCRATCH/home JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-sidebar.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
CONF=$SCRATCH/config/jantar/jantar.toml
AL=$D/amber-sidebar.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
ti() { $TI "$@" >>"$D/ti.log" 2>&1; }

: >"$AL"
ti move 5 5 sleep 300 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'
shot "$D/amber-sidebar-1.png"
check "the home folder's details" 'grep -q "details: $H \[.*Katalogi: 4 · Pliki: 1" "$AL"'

# The cursor on a.txt: its type, size and permissions.
keys key Down key Down key Down key Down key Down
sleep 0.5
check "a file's details" 'grep -q "details: $H/a.txt \[(Type, \"[^\"]*\"), (Size, \"6 B\"), (Permissions, \"-rw-r----- (640)\")" "$AL"'
# (Its later lines may come with the first ones: one log line then.)
check "a plugin adds its details" 'grep -q "details from plugins: $H/a.txt \[(\"Words\", \"1\"), (\"First\", \"hello\")" "$AL"'
sleep 0.5
check "a plugin adds details later, unpacked from xz" 'grep -q "details from plugins: $H/a.txt \[(\"Words\", \"1\"), (\"First\", \"hello\"), (\"Later\", \"later\"), (\"Unpacked\", \"xz-ok\")\]" "$AL"'
shot "$D/amber-sidebar-2-file.png"

# A click on Dokumenty (the third place) takes the active panel there.
ti move 226 139 sleep 200 click left sleep 800
check "a place is gone to" 'grep -q "sidebar: $H/Dokumenty$" "$AL"'
check "the panel shows it" 'grep -q "details: $H/Dokumenty \[" "$AL"'
shot "$D/amber-sidebar-3-documents.png"

# The right button on a folder adds it (the menu's last line, Up from the first).
ti move 420 163 sleep 200 click right sleep 500
keys key Up key Return
sleep 0.8
check "a folder is added to the sidebar" 'grep -q "^favourites = \[\"~/Dokumenty/projekt\"\]" "$CONF"'
shot "$D/amber-sidebar-4-added.png"
# It is under the Trash (y 252), the line adding folders under it: a click goes there, the right button takes it off.
ti move 226 252 sleep 200 click left sleep 800
check "the added folder is gone to" 'grep -q "sidebar: $H/Dokumenty/projekt$" "$AL"'
ti move 226 252 sleep 200 click right sleep 500
shot "$D/amber-sidebar-5-remove.png"
# (its first line opens the folder in a new window, the last one takes it off)
keys key Up key Return
sleep 0.8
check "and is taken off" 'grep -q "^favourites = \[\]" "$CONF"'
# Without own folders the adding line is right under the Trash: it adds the panel's folder.
ti move 226 252 sleep 200 click left sleep 800
check "the adding line adds the folder shown" 'grep -q "^favourites = \[\"~/Dokumenty/projekt\"\]" "$CONF"'
shot "$D/amber-sidebar-6-own.png"

# Ctrl+B hides the sidebar and keeps that; again shows it.
keys key ctrl+b
sleep 0.8
check "Ctrl+B hides the sidebar" 'grep -q "^sidebar = false" "$CONF"'
shot "$D/amber-sidebar-7-hidden.png"
# Without it the left panel starts at the window's edge: the place's spot is a row now.
ti move 226 139 sleep 200 click left sleep 500
check "no place without the sidebar" '[ "$(grep -c "sidebar: " "$AL")" = 2 ]'
keys key ctrl+b
sleep 0.8
check "Ctrl+B shows it again" 'grep -q "^sidebar = true" "$CONF"'
# An open menu lies over the sidebar: a click on its item runs the item, not the place
# under it (File > New folder, over the file system's row).
ti move 175 56 sleep 200 click left sleep 600
shot "$D/amber-sidebar-8-menu.png"
ti move 220 304 sleep 200 click left sleep 600
keys type z-menu key Return
sleep 0.8
check "a menu's item over the sidebar runs" '[ -d "$H/Dokumenty/projekt/z-menu" ]'

# The line right of the sidebar (x 360, the window starts at 150) dragged 100 px wider.
ti move 360 450 sleep 200 press left sleep 200 move 400 450 sleep 100 move 460 450 sleep 300 \
    release left sleep 500
shot "$D/amber-sidebar-9-wide.png"
# The line between the panels (x 795 now) held: the left panel's percentage is on it.
ti move 795 450 sleep 200 press left sleep 200 move 850 450 sleep 100 move 900 450 sleep 2000 \
    release left sleep 300 &
T=$!
sleep 1.8
shot "$D/amber-sidebar-10-percent.png"
wait $T
shot "$D/amber-sidebar-11-released.png"
check "amber still runs" 'kill -0 $A 2>/dev/null'
STATE=$XDG_STATE_HOME/jantar/amber-tabs
keys key ctrl+q sleep 400 key Return sleep 800
check "amber closed" '! kill -0 $A 2>/dev/null'
check "the sidebar's width is remembered" 'grep -qx "sidebar 310" "$STATE"'
check "and the panels' split" 'grep -qE "^split 0\.6[0-9]+$" "$STATE"'

# Started again it has that width; a double click on the line gives the usual one back.
"$REL/jantar-amber" "$H" "$H" >>"$AL" 2>&1 &
A=$!
sleep 1.5
shot "$D/amber-sidebar-12-again.png"
ti move 460 450 sleep 200 click left sleep 80 click left sleep 500
shot "$D/amber-sidebar-13-usual.png"
keys key ctrl+q sleep 400 key Return sleep 800
check "a double click forgets the width" '[ -e "$STATE" ] && ! grep -q "^sidebar " "$STATE"'
kill $A 2>/dev/null
