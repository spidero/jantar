#!/usr/bin/env bash
# The window list in headless labwc with two foot windows: a click activates a window,
# a second click minimizes it, the pinned foot icon brings a window back, the middle
# button closes one, the window menu closes the other.
#
#   tools/scenarios/tasklist.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v foot >/dev/null || { echo "needs foot" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-tasklist.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/desk"
    # The window list first (buttons from x = 4, 200 px each), then the pinned icons.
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
widgets = ["tasklist", "pinned", "spacer", "clock"]
[panel.widget.pinned]
apps = ["foot.desktop"]
TOML
    printf '[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\nIcon=foot\n' >"$SCRATCH/data/applications/foot.desktop"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/tasklist.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
# The last window list the shell logged, e.g. "0:foot[one]A 1:foot[two]".
windows() { grep -o 'windows: .*' "$LOG" | tail -1 | cut -d' ' -f2-; }
check() { # name, extended regex the window list must match
    if windows | grep -Eq "$2"; then pass "$1"; else fail "$1: $(windows)"; fi
}

foot -T one sh -c 'sleep 60' &
sleep 1
foot -T two sh -c 'sleep 60' &
sleep 1.5
check "two windows listed, the newer active" '^0:foot\[one\][^A ]* 1:foot\[two\][^ ]*A'
shot "$D/tasklist-1.png"

$TI move 600 400 sleep 200 move 104 700 click left sleep 600 >"$D/ti.log" 2>&1
check "a click activates a window" '^0:foot\[one\][^ ]*A'
$TI move 104 700 click left sleep 600 >>"$D/ti.log" 2>&1
check "a click on the active window minimizes it" '^0:foot\[one\][^ ]*m'
# The pinned foot icon (after two 200 px buttons): brings a foot window up.
$TI move 428 700 click left sleep 600 >>"$D/ti.log" 2>&1
check "the pinned icon brings up the program's other window" '^0:foot\[one\][^ ]*A'
shot "$D/tasklist-2.png"
$TI move 304 700 click middle sleep 800 >>"$D/ti.log" 2>&1
check "the middle button closes a window" '^0:foot\[one\][^ ]*$'
# The window menu above the button: Minimize, Maximize, (separator), Close.
$TI move 104 700 click right sleep 600 move 124 682 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
[[ -z $(windows) ]] && pass "the window menu closes a window" || fail "menu close: $(windows)"
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
