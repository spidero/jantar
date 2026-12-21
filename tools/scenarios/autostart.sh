#!/usr/bin/env bash
# XDG autostart in headless labwc: `jantar-shell autostart` starts the entries of the
# test autostart directories once jantar-shell answers, follows the rules (a user's file
# replaces the system one, Hidden, OnlyShowIn, TryExec, programs Jantar replaces) and,
# with a polkit agent among the entries, does not look for another one.
#
#   tools/scenarios/autostart.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-autostart.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    user=$SCRATCH/config/autostart
    system=$SCRATCH/xdg/autostart
    bin=$SCRATCH/bin
    mkdir -p "$user" "$system" "$bin" "$SCRATCH/config/jantar" "$SCRATCH/out"
    # The desktop in the scratch folder, not the real one (its icons would take clicks).
    mkdir -p "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    # Each test program leaves a file named after itself.
    for p in started replaced-system own polkit-test-agent kde-only hidden-one; do
        printf '#!/bin/sh\ntouch "%s/%s"\n' "$SCRATCH/out" "$p" >"$bin/$p"
        chmod +x "$bin/$p"
    done
    entry() { printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s\n%s' "$2" "$bin/$2" "${3:-}" >"$1"; }
    entry "$system/started.desktop" started "NoDisplay=true\n"
    entry "$system/same.desktop" replaced-system
    entry "$user/same.desktop" own
    entry "$system/agent.desktop" polkit-test-agent
    entry "$system/kde.desktop" kde-only "OnlyShowIn=KDE;\n"
    entry "$system/hidden.desktop" hidden-one
    printf '[Desktop Entry]\nHidden=true\n' >"$user/hidden.desktop"
    entry "$system/missing.desktop" started "TryExec=no-such-program-here\n"
    printf '[Desktop Entry]\nType=Application\nExec=xapp-sn-watcher\n' >"$system/tray.desktop"
    echo 'version = 1' >"$SCRATCH/config/jantar/jantar.toml"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_CONFIG_DIRS=$SCRATCH/xdg
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 20 \
        --script "$ROOT/tools/scenarios/autostart.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }

OUT=$(dirname "$XDG_CONFIG_HOME")/out
AUTOLOG=$(dirname "$LOG")/autostart.log
XDG_CURRENT_DESKTOP=jantar:wlroots "$BIN" autostart >"$AUTOLOG" 2>&1
sleep 1
check "entry started (NoDisplay does not matter)" '[[ -e $OUT/started ]]'
check "the user's file replaces the system one" '[[ -e $OUT/own && ! -e $OUT/replaced-system ]]'
check "Hidden=true in the user's directory turns it off" '[[ ! -e $OUT/hidden-one ]]'
check "OnlyShowIn=KDE skipped" '[[ ! -e $OUT/kde-only ]]'
check "polkit agent from autostart, no other looked for" \
    '[[ -e $OUT/polkit-test-agent ]] && ! grep -q "polkit agent" "$AUTOLOG"'
check "tray watcher left to Jantar" '! grep -q "tray.desktop" "$AUTOLOG"'
check "jantar-shell answered first" '! grep -q "does not answer" "$AUTOLOG"'
LIST=$(XDG_CURRENT_DESKTOP=jantar:wlroots "$BIN" autostart --list)
check "--list gives the reasons" 'grep -q "skip  missing.desktop  (not installed)" <<<"$LIST" && grep -q "skip  tray.desktop  (Jantar does this itself)" <<<"$LIST"'
cat "$AUTOLOG" >>"$RESULT"
