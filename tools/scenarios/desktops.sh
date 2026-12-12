#!/usr/bin/env bash
# Virtual desktops in headless labwc: Ctrl+F2 switches, Ctrl+Shift+F3 sends the focused
# window to desktop 3 (and follows it), the switcher on the panel and the wheel over the
# wallpaper switch, the window list shows only the current desktop's windows, and a
# changed `count` reaches labwc.
#
#   tools/scenarios/desktops.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v foot >/dev/null || { echo "needs foot" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktops.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["desktops", "tasklist", "spacer", "clock"]
[desktops]
names = ["Main", "Web"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=${JANTAR_LOG:-debug} LANG=en_US.UTF-8 \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    # labwc starts with the generated configuration, the shell rewrites only this copy.
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 50 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/desktops.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
# The last desktop state the shell logged, e.g. "2 of 4 [Main,Web,3,4]; windows on 0:1 1:3".
desks() { grep -o 'desktops: .*' "$LOG" | tail -1 | cut -d' ' -f2-; }
check() { # name, extended regex the desktop state must match
    if desks | grep -Eq "$2"; then pass "$1"; else fail "$1: $(desks)"; fi
}
key() { $TI key Shift_L sleep 400 key "$1" sleep 700 >>"$D/ti.log" 2>&1; }

check "four desktops, the first one current" '^1 of 4 \[Main,Web,3,4\]'
foot -T one sh -c 'sleep 60' &
sleep 1
foot -T two sh -c 'sleep 60' &
sleep 1.5
check "new windows on the current desktop" '^1 of 4 .* 0:1 1:1$'
shot "$D/desktops-1.png"

key ctrl+shift+F3
check "Ctrl+Shift+F3 takes the window to desktop 3" '^3 of 4 .* 0:1 1:3$'
shot "$D/desktops-2.png"
key ctrl+F2
check "Ctrl+F2 switches to an empty desktop" '^2 of 4 .* 0:1 1:3$'
# The wheel over the wallpaper (away from the desktop name labwc shows in the middle; the first virtual pointer only
# adds the capability, hence the extra move): one step down = the next desktop.
$TI move 180 180 sleep 300 >>"$D/ti.log" 2>&1
$TI move 200 200 sleep 300 scroll 1 sleep 700 >>"$D/ti.log" 2>&1
check "the wheel over the wallpaper switches" '^3 of 4 .* 0:1 1:3$'
# The switcher's first button ("Main") at the panel's left end.
$TI move 30 700 sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
check "a click on the switcher goes back, the window stays where it was" '^1 of 4 .* 0:1 1:3$'

sed -i 's/^names = .*/count = 2/' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 2
check "a smaller count reaches labwc, windows of removed desktops go to the first" '^1 of 2 \[1,2\]; .* 0:1 1:1$'
shot "$D/desktops-3.png"

# The settings page.
"$REL/jantar-settings" --page desktops >"$D/settings.log" 2>&1 &
SP=$!
sleep 2.5
shot "$D/desktops-settings.png"
# "Super+1, Super+2…" reaches labwc's keys; a typed name keeps its inner space.
$TI move 665 288 sleep 200 click left sleep 1000 >>"$D/ti.log" 2>&1
grep -q 'key="W-1"' "$JANTAR_LABWC_DIR/rc.xml" && pass "Super keys from the settings page" \
    || fail "Super keys: $(grep -o 'key="[^"]*Desktop[^"]*"' "$JANTAR_LABWC_DIR/rc.xml" | head -3)"
$TI key Shift_L sleep 400 move 833 180 sleep 200 click left sleep 300 type 'My web' sleep 1000 >>"$D/ti.log" 2>&1
grep -q '^names = \["My web"\]' "$XDG_CONFIG_HOME/jantar/jantar.toml" && pass "a typed name" \
    || fail "name: $(grep names "$XDG_CONFIG_HOME/jantar/jantar.toml")"
shot "$D/desktops-settings-2.png"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null

[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
