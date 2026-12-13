#!/usr/bin/env bash
# The live system's note in headless labwc: a stand-in /run/live with the medium and no
# persistence partition; the shell says once that changes are not kept, its button opens
# the help page (a stand-in xdg-open), and the mark in the runtime directory stays.
#
#   tools/scenarios/live.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-live.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/bin" \
        "$SCRATCH/live/medium" "$SCRATCH/live/persistence" "$SCRATCH/run" "$SCRATCH/desk"
    chmod 700 "$SCRATCH/run"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '#!/bin/sh\necho "$@" >>"%s/opened"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/xdg-open"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state XDG_RUNTIME_DIR=$SCRATCH/run JANTAR_LOG=debug LANG=en_US.UTF-8 \
        PATH="$SCRATCH/bin:$PATH" OPENED=$SCRATCH/opened JANTAR_LIVE_DIR=$SCRATCH/live
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 30 \
        --script "$ROOT/tools/scenarios/live.sh"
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
wait_for() { for _ in $(seq 60); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
wait_for 'live system without persistence' "$LOG"
wait_for 'notifications shown: 1' "$LOG"
sleep 0.5
check "a live system without persistence says so" \
    "grep -q 'live system without persistence' '$LOG' && grep -q 'notifications shown: 1' '$LOG'"
check "once per login (a mark in the runtime directory)" "[[ -e $XDG_RUNTIME_DIR/jantar-live-note ]]"
shot "$D/live-note.png"
# Its button, at the bottom right of the note.
$TI move 1173 157 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
wait_for 'install.html#live' "$OPENED"
check "the button opens the help page ($(tail -1 "$OPENED" 2>/dev/null))" \
    "grep -q 'install.html#live' '$OPENED' && grep -q 'notifications hidden' '$LOG'"
check "no panics" "! grep -q panicked '$LOG'"
