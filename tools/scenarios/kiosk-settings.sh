#!/usr/bin/env bash
# The "Kiosk" page of jantar-settings in headless labwc: an address, a private window or not,
# a program instead, the minutes; written to jantar.toml, and `jantar-shell kiosk --check`
# takes what the page wrote. Two stand-in browsers are installed.
#
#   tools/scenarios/kiosk-settings.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-kiosk-page.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH"/{config/jantar,data/applications,state,desk,bin}
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[term]\nautostart = false\n' \
        >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '[Desktop Entry]\nType=Application\nName=Zebra\nExec=zebra --all\n' >"$SCRATCH/data/applications/zebra.desktop"
    for p in firefox chromium zebra; do printf '#!/bin/sh\n' >"$SCRATCH/bin/$p"; done
    chmod +x "$SCRATCH/bin/"*
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH USER=recepcja
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 45 --script "$ROOT/tools/scenarios/kiosk-settings.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
click() { ti move "$1" "$2" sleep 200 click left sleep 700; }
keys() { ti key Shift_L sleep 300 "$@" sleep 500; }
"$REL/jantar-settings" --page kiosk >"$D/settings.log" 2>&1 &
SP=$!
ti move 5 5 sleep 300 # warm up the virtual pointer
sleep 2
shot "$D/kiosk-page-1.png"
check "nothing is written by looking" '! grep -q kiosk "$TOML"'
check "the session does not start yet" '! "$BIN" kiosk --check 2>/dev/null'

# Places at 1280x720, tied to the page's spacing.
click 816 273 # the address
keys type "muzeum.example.org/wystawa"
check "the address is written" 'grep -q "^url = \"muzeum.example.org/wystawa\"" "$TOML"'
shot "$D/kiosk-page-2-url.png"
click 483 534 # turn on kiosk mode: only a warning
shot "$D/kiosk-page-2-warning.png"
check "a warning first, nothing written" '! grep -q enabled "$TOML" && ! "$BIN" kiosk --check 2>/dev/null'
click 638 476 # Cancel
check "cancelled: still off" '! grep -q enabled "$TOML"'
click 483 534
click 543 476 # Turn on
check "confirmed: on, the session would start" 'grep -q "^enabled = true" "$TOML" && "$BIN" kiosk --check'
shot "$D/kiosk-page-2-on.png"
click 483 361 # the private window
check "a window that keeps logins" 'grep -q "^private = false" "$TOML"'
click 716 425 # the minutes: the list opens above
shot "$D/kiosk-page-3-minutes.png"
click 716 271
check "the minutes are written ($(grep restart_after "$TOML"))" 'grep -q "^restart_after = 5" "$TOML"'

click 665 231 # a program
check "the address goes out of the way" '! grep -q "^url" "$TOML"'
check "without a program no session" '! "$BIN" kiosk --check 2>/dev/null'
click 816 273 # the installed programs
sleep 0.3
shot "$D/kiosk-page-4-programs.png"
click 760 305 # the first
check "a program from the list" 'grep -q "^command = \"zebra --all\"" "$TOML" && "$BIN" kiosk --check'
shot "$D/kiosk-page-5-program.png"
click 665 202 # the page again
check "the address comes back" 'grep -q "^url = \"muzeum.example.org/wystawa\"" "$TOML"'
ti move 700 500 sleep 200 scroll 30 sleep 700
shot "$D/kiosk-page-6-bottom.png"
check "the window still runs" 'kill -0 $SP 2>/dev/null && ! grep -q panicked "$D/settings.log"'
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
