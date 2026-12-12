#!/usr/bin/env bash
# Window decorations in Jantar's colors ([windows]) in headless labwc: two windows (one
# focused), the window menu (Alt+Space), then the dark scheme and the settings changed in
# jantar.toml, applied at once (labwc --reconfigure).
#
#   tools/scenarios/windows.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-windows.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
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
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/windows.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh). The windows get their own app id: the test
# configuration maximizes foot.
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
OVERRIDE=$JANTAR_LABWC_DIR/themerc-override
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }

check "light colors written" 'grep -q "menu.items.bg.color: #f2f2f0" "$OVERRIDE"'
check "corners and shadows in rc.xml" 'grep -q "<dropShadows>yes" "$JANTAR_LABWC_DIR/rc.xml"'
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
LC_ALL=C.UTF-8 foot --app-id jantar-demo --title "Okno w tle" -W 70x16 sh -c 'echo "okno nieaktywne"; sleep 60' >/dev/null 2>&1 &
W1=$!
sleep 1
LC_ALL=C.UTF-8 foot --app-id jantar-demo --title "Okno aktywne" -W 80x20 sh -c 'echo "okno aktywne"; sleep 60' >/dev/null 2>&1 &
W2=$!
sleep 1.5
shot "$D/windows-1-light.png"

# The window menu of labwc in the same colors.
keys key alt+space sleep 1500 key Escape &
K=$!
sleep 1.2
shot "$D/windows-2-menu.png"
wait $K

# The dark scheme: the shell writes the override again and labwc reads it.
cat >>"$TOML" <<'TOML'
[theme]
scheme = "dark"
TOML
sleep 1.5
check "dark colors written" 'grep -q "menu.items.bg.color: #232529" "$OVERRIDE"'
shot "$D/windows-3-dark.png"

# Square corners, no shadow, the title on the left.
cat >>"$TOML" <<'TOML'
[windows]
corner_radius = 0
shadows = false
title_align = "left"
TOML
sleep 1.5
check "settings applied" 'grep -q "justify: left" "$OVERRIDE" && grep -q "<dropShadows>no" "$JANTAR_LABWC_DIR/rc.xml"'
shot "$D/windows-4-square.png"
kill $W1 $W2 2>/dev/null
check "shell still runs" 'kill -0 $P 2>/dev/null'
