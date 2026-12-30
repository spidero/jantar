#!/usr/bin/env bash
# Plugin tiles on the desktop in headless labwc: a tile shows the plugin's desktop view,
# takes clicks, is dragged to a new place (saved), gets a new size and is removed through
# its menu, and the wallpaper menu's "Add a tile…" opens the plugins page of the settings
# (no list of plugins in the menu).
#
#   tools/scenarios/tiles.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-tiles.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    P=$SCRATCH/data/jantar/plugins
    mkdir -p "$SCRATCH/config/jantar" "$P/counter" "$P/other" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
widgets = ["launcher", "spacer", "clock"]
[term]
autostart = false
[[desktop.tiles]]
plugin = "counter"
x = 600
y = 100
TOML
    cat >"$P/counter/plugin.lua" <<'LUA'
local p, n = {}, 0
function p.view(place)
  if place == "desktop" then
    return { text = "count " .. n, title = "Counter", lines = { "line one" }, value = 0.4,
             graph = { 0.1, 0.5, 0.3, 0.8 } }
  end
  return "count " .. n
end
function p.click(b) n = n + 1; jantar.log("clicked", b, n) end
return p
LUA
    printf 'title = "Counter"\nplaces = ["desktop"]\n' >"$P/counter/plugin.toml"
    printf 'return { view = function() return "other" end }\n' >"$P/other/plugin.lua"
    printf 'title = "Other"\nplaces = ["panel", "desktop"]\n' >"$P/other/plugin.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-settings -p jantar-testinput || exit 1
    fi
    # Only our plugins: no system data dirs with installed ones.
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/tiles.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# Menu rows (default font 14 px): 4 px padding, 28 px each; $1 = the menu's top, $2 = row.
row() { echo $(($1 + 4 + 28 * $2 + 14)); }

$TI move 300 500 sleep 1000 >>"$D/ti.log" 2>&1
check "the tile is shown" "grep -q 'desktop: 1 tiles' '$LOG'"
check "only the tile's plugin is loaded" "grep -q 'plugin counter loaded' '$LOG' && ! grep -q 'plugin other loaded' '$LOG'"

# The medium tile is 230 x 140 at (600, 100).
$TI move 715 170 sleep 200 click left sleep 300 >>"$D/ti.log" 2>&1
check "a click reaches the plugin" "grep -q 'plugin counter: clicked left 1' '$LOG'"
shot "$D/tiles.png"

$TI move 715 170 sleep 200 press left move 740 190 sleep 100 move 815 270 sleep 100 release left sleep 800 \
    >>"$D/ti.log" 2>&1
check "a dragged tile is saved at its new place" "grep -q '^x = 700' '$CONF' && grep -q '^y = 200' '$CONF'"
check "a drag is not a click" "! grep -q 'plugin counter: clicked left 2' '$LOG'"

# Tile menu: title, "Size", small, medium, large, remove.
$TI move 800 250 sleep 200 click right sleep 400 move 840 "$(row 250 4)" sleep 200 click left sleep 800 \
    >>"$D/ti.log" 2>&1
check "the menu makes the tile large" "grep -q 'size = \"large\"' '$CONF'"

# Wallpaper menu: new folder, "Add a tile…", desktop settings — no plugins listed.
$TI move 300 400 sleep 200 click right sleep 400 >>"$D/ti.log" 2>&1
shot "$D/tiles-menu.png"
$TI move 340 "$(row 400 1)" sleep 200 click left sleep 1500 >>"$D/ti.log" 2>&1
# The one this shell started: the user may have the same page open in the live session.
SETTINGS_PID=$(sed -n 's|.*started .*/jantar-settings (pid \([0-9]*\)).*|\1|p' "$LOG" | tail -1)
check "\"Add a tile…\" opens the plugins page" "[[ -n '$SETTINGS_PID' ]]"
[[ -n $SETTINGS_PID ]] && kill "$SETTINGS_PID"
check "the wallpaper menu adds no tile by itself" "! grep -q 'plugin = \"other\"' '$CONF'"

# A second tile, as the plugins page adds it.
printf '[[desktop.tiles]]\nplugin = "other"\nx = 200\ny = 300\n' >>"$CONF"
sleep 1.5
check "the new tile's plugin is loaded" "grep -q 'plugin other loaded' '$LOG'"
check "two tiles shown" "grep -q 'desktop: 2 tiles' '$LOG'"
shot "$D/tiles-2.png"

$TI move 800 250 sleep 200 click right sleep 400 move 840 "$(row 250 5)" sleep 200 click left sleep 1000 \
    >>"$D/ti.log" 2>&1
check "the menu removes the tile" "! grep -q 'plugin = \"counter\"' '$CONF'"
check "one tile left" "[[ \$(grep 'desktop: [0-9] tiles' '$LOG' | tail -1) == *'1 tiles' ]]"
check "no panics" "! grep -q panicked '$LOG'"
