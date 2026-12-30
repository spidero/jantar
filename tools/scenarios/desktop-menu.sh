#!/usr/bin/env bash
# The desktop's right-click menu: it opens, closes on a click elsewhere, flips at the
# screen's edge, and "New folder" makes one on the desktop.
#
#   tools/scenarios/desktop-menu.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots menu-*.png there;
# exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktop-menu.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/desk"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[panel]\nlength = "100%%"\n' >"$SCRATCH/config/jantar/jantar.toml"
    # Never the user's own desktop folder.
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/desktop-menu.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
TI="$(dirname "$BIN")/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }

# Headless labwc has no pointer until the first virtual one appears: warm up first.
$TI move 10 10 sleep 300
$TI move 400 300 click right sleep 300
shot "$D/menu-1-open.png"
$TI move 440 318 sleep 200
shot "$D/menu-2-hover.png"
$TI move 100 100 click left sleep 300
shot "$D/menu-3-closed.png"
# Near the right edge the menu flips to the left of the pointer.
$TI move 1200 600 click right sleep 300
shot "$D/menu-4-edge.png"
check "nothing happened by looking" '[[ -z $(ls -A "$SCRATCH/desk") ]] && ! grep -q "menu: " "$LOG"'
$TI move 1120 618 sleep 100 click left sleep 500
check "the first line makes a folder" '[[ -d "$SCRATCH/desk/New folder" ]]'
check "no panics" '! grep -qi panicked "$LOG"'
