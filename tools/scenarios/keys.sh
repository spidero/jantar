#!/usr/bin/env bash
# The "Keyboard shortcuts" page of jantar-settings in headless labwc: a click on a shortcut
# and a key press write the key to [keys], the shell gives labwc the new shortcut, and an
# own shortcut ([[keys.custom]]) runs its command; the desktops' keys switch to Super+1….
#
#   tools/scenarios/keys.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-keys.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    # labwc starts with the generated configuration, the shell rewrites only this copy.
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/keys.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
RC=$JANTAR_LABWC_DIR/rc.xml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
click() { $TI move "$1" "$2" sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1; }

"$REL/jantar-settings" --page keys >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 2
shot "$D/keys-1.png"
check "page runs" 'kill -0 $SP 2>/dev/null'
check "default shortcuts reach labwc" 'grep -q "key=\"W-Return\"" "$RC" && grep -q "key=\"F12\"" "$RC"'

# What Shift+Print opens: "Another program" is written, then Jantar's editor again.
click 483 648
check "the screenshot editor's choice is written" 'grep -q "^editor = \"command\"" "$TOML"'
$TI move 700 400 sleep 200 scroll 3 sleep 600 >>"$D/ti.log" 2>&1
shot "$D/keys-shot-editor.png"
$TI move 700 400 sleep 200 scroll -3 sleep 600 >>"$D/ti.log" 2>&1
click 483 591
check "and changed back" 'grep -q "^editor = \"builtin\"" "$TOML"'

# The first row's key button ("New terminal window", Super+Enter) in the 720 px wide window.
click "${KEY_X:-700}" "${KEY_Y:-228}"
shot "$D/keys-2-recording.png"
keys key super+t sleep 800
check "a pressed key is written" 'grep -q "^terminal = \"W-t\"" "$TOML"'
sleep 1
# (The test template keeps its own Super+Return for foot: only one is left now.)
check "labwc gets the new shortcut" 'grep -A1 "key=\"W-t\"" "$RC" | grep -q jantar-term && [[ $(grep -c "key=\"W-Return\"" "$RC") == 1 ]]'
shot "$D/keys-3-recorded.png"

# An own shortcut written by hand: the shell picks it up and labwc runs it.
cat >>"$TOML" <<TOML
[[keys.custom]]
key = "W-y"
command = "touch $SCRATCH/hit"
name = "Test"
TOML
sleep 2
check "an own shortcut reaches labwc" 'grep -q "key=\"W-y\"" "$RC"'
keys key super+y sleep 800
check "an own shortcut runs its command" '[[ -f $SCRATCH/hit ]]'

$TI move 700 400 sleep 200 scroll 20 sleep 800 >>"$D/ti.log" 2>&1
shot "$D/keys-4-bottom.png"
# "Super+1, Super+2…" for the desktops (the page scrolled to its end).
click 483 342
sleep 1
check "the desktops' Super keys reach labwc" 'grep -q "^keys = \"super\"" "$TOML" && grep -q "key=\"W-1\"" "$RC"'

# A new own shortcut from the list of actions and programs.
click "${ADD_X:-528}" "${ADD_Y:-507}"
$TI move 700 400 sleep 200 scroll 20 sleep 800 >>"$D/ti.log" 2>&1
shot "$D/keys-5-new.png"
click 780 412
shot "$D/keys-6-list.png"
click 700 197 # the first choice (the list opens upwards): the run dialog
click 845 379
keys key super+r sleep 800
shot "$D/keys-7-picked.png"
check "a chosen action is saved" 'grep -q "^command = \"jantar-shell msg run\"" "$TOML" && grep -q "^key = \"W-r\"" "$TOML"'

kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
