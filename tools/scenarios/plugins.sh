#!/usr/bin/env bash
# Lua plugins on the panel in headless labwc: a plugin reacts to clicks, a timer updates
# another, a command widget shows a program's output, a plugin stuck in an endless loop
# is turned off while the shell keeps running, a plugin's file change reloads it, an icon
# the theme does not have leaves no empty place.
#
#   tools/scenarios/plugins.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-plugins.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    P=$SCRATCH/data/jantar/plugins
    mkdir -p "$SCRATCH/config/jantar" "$P" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["counter", "stuck", "cmd", "ticker", "missing", "slow", "plain", "noicon", "onlyicon", "spacer", "clock"]
[plugins.counter]
start = 5
[plugins.cmd]
command = "echo out-$((40 + 2))"
interval = 1
TOML
    cat >"$P/counter.lua" <<'LUA'
local p, n = {}, 0
function p.init(cfg) n = cfg.start or 0 end
function p.view() return { text = "count " .. n, icon = "utilities-terminal" } end
function p.click(b) n = n + 1; jantar.log("clicked", b, n) end
return p
LUA
    cat >"$P/stuck.lua" <<'LUA'
return { view = function() return "stuck" end, click = function() while true do end end }
LUA
    # A pattern that backtracks for minutes inside one C call (no instruction counted).
    cat >"$P/slow.lua" <<'LUA'
return { view = function() return "slow" end,
         click = function() jantar.log("slow start"); ("a"):rep(5000):find(".-.-.-.-.-.-.-b") end }
LUA
    cat >"$P/ticker.lua" <<'LUA'
local p, ticks = {}, 0
local function tick()
  ticks = ticks + 1
  local load = jantar.read("/proc/loadavg") or "?"
  jantar.log("tick", ticks, load:match("^%S+"))
  jantar.timer(0.5, tick)
end
function p.init() tick() end
function p.view() return "t" .. ticks end
return p
LUA
    # The same text without an icon and with one no theme has; and nothing but such an icon.
    echo 'return { view = function() return "same" end }' >"$P/plain.lua"
    echo 'return { view = function() return { text = "same", icon = "no-such-icon" } end }' >"$P/noicon.lua"
    echo 'return { view = function() return { text = "", icon = "no-such-icon" } end }' >"$P/onlyicon.lua"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 PLUGINS=$P
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 30 \
        --script "$ROOT/tools/scenarios/plugins.sh"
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
# The centre x of widget number $1 (0-based) in the last panel layout.
centre() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep -E '^[a-z]+:[0-9]' | sed -n "$(($1 + 1))p" |
        awk -F'[:,]' '{print $2 + int($4 / 2)}'
}

$TI move 600 400 sleep 1500 >>"$D/ti.log" 2>&1
check "plugins loaded" "grep -q 'plugin counter loaded' '$LOG' && grep -q 'plugin ticker loaded' '$LOG'"
check "a missing plugin is reported once" "[[ \$(grep -c 'no widget or plugin \"missing\"' '$LOG') -eq 1 ]]"
check "the command widget shows the output" "grep 'panel layout:' '$LOG' | tail -1 | grep -qv 'plugin:0,0,0,0 plugin:0,0,0,0 plugin:0,0,0,0'"

x=$(centre 0)
$TI move "$x" 700 sleep 200 click left sleep 300 click left sleep 300 >>"$D/ti.log" 2>&1
check "a click reaches the plugin (settings applied: 5 -> 7)" "grep -q 'plugin counter: clicked left 7' '$LOG'"

ticks=$(grep -c 'plugin ticker: tick' "$LOG")
check "a timer updates a plugin (${ticks} ticks)" "[[ $ticks -ge 3 ]]"

x=$(centre 1)
t0=$(date +%s%N)
$TI move "$x" 700 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
check "an endless loop turns the plugin off" "grep -q 'plugin stuck turned off: .*took too long' '$LOG'"
$TI move 900 700 sleep 200 click right sleep 400 >>"$D/ti.log" 2>&1
check "the shell still answers (panel menu)" "grep -q 'panel menu opened' '$LOG'"
before=$(grep -c 'plugin ticker: tick' "$LOG")
sleep 1.2
after=$(grep -c 'plugin ticker: tick' "$LOG")
check "other plugins keep running ($before -> $after ticks)" "[[ $after -gt $before ]]"
$TI move 600 300 click left sleep 200 >>"$D/ti.log" 2>&1

# A plugin stuck inside a C function stops only its own thread.
x=$(centre 5)
$TI move "$x" 700 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
check "the slow plugin started its pattern" "grep -q 'plugin slow: slow start' '$LOG'"
n=$(grep -c 'panel menu opened' "$LOG")
$TI move 900 700 sleep 200 click right sleep 400 >>"$D/ti.log" 2>&1
check "the shell answers while a plugin hangs" "[[ \$(grep -c 'panel menu opened' '$LOG') -gt $n ]]"
$TI move 600 300 click left sleep 200 >>"$D/ti.log" 2>&1
before=$(grep -c 'plugin ticker: tick' "$LOG")
sleep 1.2
after=$(grep -c 'plugin ticker: tick' "$LOG")
check "other plugins keep running while one hangs ($before -> $after)" "[[ $after -gt $before ]]"

# Editing a plugin's file and the config reloads it.
sed -i 's/count /n /' "$PLUGINS/counter.lua"
sed -i 's/start = 5/start = 1/' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 1.5
check "a changed plugin is reloaded" "[[ \$(grep -c 'plugin counter loaded' '$LOG') -ge 2 ]]"

shot "$D/plugins.png"
# The last three plugins' widths (panel layout: plugin:x,y,w,h …).
read -r plain noicon only < <(grep 'panel layout:' "$LOG" | tail -1 | grep -oE 'plugin:[0-9,]+' | tail -3 |
    cut -d, -f3 | tr '\n' ' '; echo)
check "a missing icon leaves no empty place ($plain, $noicon)" '[[ $plain -gt 16 && $noicon -eq $plain ]]'
check "a plugin with only a missing icon can still be clicked ($only)" '[[ $only -gt 16 ]]'
check "no panics" "! grep -q panicked '$LOG'"
