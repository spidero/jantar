#!/usr/bin/env bash
# The window list shows the icon an X11 window (XWayland) set for itself when its program
# has no desktop file (an AppImage run as it is: issue #52). An xterm of a class no theme
# knows gets a small red _NET_WM_ICON a moment after it shows, as some programs set it late.
#
#   tools/scenarios/x11-icon.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    for p in xterm xprop xwininfo; do
        command -v $p >/dev/null || { echo "needs $p" >&2; exit 1; }
    done
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-x11-icon.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/rt"
    chmod 700 "$SCRATCH/rt"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["tasklist", "spacer", "clock"]
TOML
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/x11-icon.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
windows() { grep -o 'windows: .*' "$LOG" | tail -1 | cut -d' ' -f2-; }

xterm -name jantarx11test -class Jantarx11test -T first -e sleep 30 &
for _ in $(seq 30); do
    W=$(xwininfo -root -children 2>/dev/null | grep -i jantarx11test | grep -o '0x[0-9a-f]*' | head -1)
    [[ -n $W ]] && break
    sleep 0.2
done
sleep 1
APP=$(windows | grep -o "[0-9]*:[^[ ]*\[first\]" | sed "s/^[0-9]*://; s/\\[first\\]//")
[[ -n $APP ]] && pass "the X11 window is listed as $APP" || fail "no X11 window: $(windows)"
grep -q "] X11 icon for $APP" "$LOG" && fail "an icon before the window set one" \
    || pass "no X11 icon before the window sets one"

# A 7×7 red icon (xprop sets at most 64 values), then a new title (the window list is updated on it).
PIX=$(printf '0xffff0000,%.0s' $(seq 49))
# xprop takes one format letter for each value: 2 sizes and 49 pixels.
xprop -id "$W" -f _NET_WM_ICON "32$(printf 'c%.0s' $(seq 51))" -set _NET_WM_ICON "7,7,${PIX%,}"
xprop -id "$W" -f _NET_WM_NAME 8u -set _NET_WM_NAME second
xprop -id "$W" -f WM_NAME 8s -set WM_NAME second
sleep 1.5
FILE=$(grep -o "X11 icon for $APP: .*" "$LOG" | tail -1 | sed 's/.*: //')
if [[ -n $FILE && -s $FILE ]]; then pass "the window's own icon is taken: ${FILE##*/}"; else
    fail "no X11 icon taken: $(grep -E 'X11 icon' "$LOG" | tail -3)"; fi
shot "$D/x11-icon.png"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
