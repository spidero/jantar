#!/usr/bin/env bash
# amber's plugin columns: no plugin runs until one of its columns is shown; View >
# Columns… lists the plugins' columns and keeps the ticked ones in [amber] columns; a
# shown column is asked for the files it matches only (and only those on the screen);
# a plugin stuck in an endless loop is turned off while amber keeps working; hiding
# the columns stops the plugins. Works only in a scratch folder.
#
#   tools/scenarios/amber-plugins.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots
# amber-plugins-*.png next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-plugins.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Dokumenty" "$SCRATCH/home/Kopie"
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
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    P=$SCRATCH/data/jantar/plugins
    mkdir -p "$P/lengths" "$P/spin"
    cat >"$P/lengths/plugin.toml" <<'TOML'
title = { en = "Lengths", pl = "Długości" }
places = ["amber"]
match = ["*.txt"]

[[columns]]
id = "chars"
title = { en = "Characters", pl = "Znaki" }
width = 8
TOML
    cat >"$P/lengths/plugin.lua" <<'LUA'
return {
  column = function(id, path, info)
    jantar.log("column " .. id .. " " .. info.name)
    local text = jantar.read(path) or ""
    return #text .. " zn."
  end,
}
LUA
    cat >"$P/spin/plugin.toml" <<'TOML'
title = "Spin"
places = ["amber"]
match = ["*.txt"]

[[columns]]
id = "x"
title = "Spin"
TOML
    printf 'return { column = function() while true do end end }\n' >"$P/spin/plugin.lua"
    H=$SCRATCH/home
    printf 'hello\n' >"$H/a.txt"
    printf 'zakupy: mleko, chleb\n' >"$H/b.txt"
    head -c 3000 /dev/zero >"$H/obraz.png"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/none JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        HOME=$SCRATCH/home JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-plugins.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
CONF=$SCRATCH/config/jantar/jantar.toml
AL=$D/amber-plugins.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# View (the fourth menu), its seventh line: Columns…
columns() { keys key F9 sleep 200 key Right key Right key Right sleep 200 \
    key Down key Down key Down key Down key Down key Down sleep 200 key Return sleep 600; }

: >"$AL"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Kopie" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'
check "no plugin runs without its columns shown" '! grep -q "plugin .* loaded" "$AL"'

# View > Columns…: both plugins' columns, none ticked; Space ticks the first (Lengths).
columns
shot "$D/amber-plugins-1-dialog.png"
keys key space sleep 300
shot "$D/amber-plugins-2-ticked.png"
keys key Return sleep 1200
check "the ticked column is kept in [amber] columns" 'grep -q "^columns = \[\"lengths.chars\"\]" "$CONF"'
check "its plugin starts" 'grep -q "plugin lengths loaded" "$AL"'
check "the other plugin does not" '! grep -q "plugin spin loaded" "$AL"'
check "the column is asked for a matching file" 'grep -q "plugin lengths: column chars a.txt" "$AL"'
check "and for each one" 'grep -q "plugin lengths: column chars b.txt" "$AL"'
check "not for other files" '! grep -q "column chars obraz.png" "$AL"'
check "a file is asked for once" '[[ $(grep -c "column chars a.txt" "$AL") == 1 ]]'
shot "$D/amber-plugins-3-column.png"

# A new file shows up with its cell.
printf 'nowy\n' >"$H/c.txt"
sleep 1.2
check "a new file is asked for" 'grep -q "plugin lengths: column chars c.txt" "$AL"'

# The endless plugin too: turned off, amber keeps working.
columns
keys key Down sleep 200 key space sleep 200 key Return sleep 2500
check "both columns kept" 'grep -q "^columns = \[\"lengths.chars\", \"spin.x\"\]" "$CONF"'
check "the stuck plugin is turned off" 'grep -q "plugin spin turned off: .*plugin took too long" "$AL"'
check "the other plugin's answers are kept" '[[ $(grep -c "column chars a.txt" "$AL") == 1 ]]'
check "amber still runs" 'kill -0 $A 2>/dev/null'
printf 'jeszcze\n' >"$H/d.txt"
sleep 1.2
check "the other plugin still answers" 'grep -q "plugin lengths: column chars d.txt" "$AL"'
shot "$D/amber-plugins-4-both.png"

# Both columns hidden: the plugins stop.
columns
keys key space sleep 200 key Down sleep 200 key space sleep 200 key Return sleep 1000
check "no columns kept" 'grep -q "^columns = \[\]" "$CONF"'
check "the plugins stop" 'grep -q "plugin lengths stopped" "$AL"'

keys key F10 sleep 500
grep -iE 'panic' "$AL" >>"$RESULT" && fail "panic" || pass "no panics"
kill "$A" 2>/dev/null
