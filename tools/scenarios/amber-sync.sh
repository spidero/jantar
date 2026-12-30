#!/usr/bin/env bash
# amber's folder synchronizing (Commands → Synchronize folders…): the two panels' folders
# compared, the differences listed with the way each is copied (Space turns a line's way,
# Left/Right set it), then copied with their dates kept; nothing is deleted.
# Works only in a scratch home.
#
#   tools/scenarios/amber-sync.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-sync-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-sync.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    H=$SCRATCH/home
    L=$H/Zdjęcia
    R=$SCRATCH/pendrive/Zdjęcia
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$L/Wakacje/Morze" "$R"
    # Only on the left: a file and a whole folder; only on the right: a file.
    printf 'lewy\n' >"$L/plaża.jpg"
    printf 'fala\n' >"$L/Wakacje/Morze/fala.jpg"
    printf 'prawy\n' >"$R/góry.jpg"
    # The same on both sides: not listed.
    printf 'to samo\n' >"$L/kot.jpg"
    cp -p "$L/kot.jpg" "$R/kot.jpg"
    # Newer on the left, newer on the right.
    printf 'nowy lewy\n' >"$L/notatki.txt"
    printf 'stary\n' >"$R/notatki.txt"
    touch -d '2026-01-02 10:00' "$L/notatki.txt"
    touch -d '2025-06-01 10:00' "$R/notatki.txt"
    printf 'stary\n' >"$L/lista.txt"
    printf 'nowy prawy\n' >"$R/lista.txt"
    touch -d '2025-06-01 10:00' "$L/lista.txt"
    touch -d '2026-01-02 10:00' "$R/lista.txt"
    # Different, the same date: skipped unless chosen.
    printf 'wersja lewa\n' >"$L/opis.txt"
    printf 'prawa\n' >"$R/opis.txt"
    touch -d '2025-09-09 09:00' "$L/opis.txt" "$R/opis.txt"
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
[amber]
sidebar = false         # the clicks below are measured without it
confirm_quit = false    # Ctrl+Q quits at once
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$H L R \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-sync.sh"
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
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
ptr() { $TI "$@" >>"$D/ti.log" 2>&1; }
mtime() { stat -c %Y "$1" 2>/dev/null; }

ptr move 5 5 sleep 300 # warm up the virtual pointer
(cd "$HOME" && exec "$REL/jantar-amber" "$L" "$R") >>"$D/amber.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# F9, the third menu (Commands), the fifth line: Synchronize folders…
keys key F9 sleep 200 key Right sleep 100 key Right sleep 200 key Down key Down key Down key Down \
    sleep 200 &
K=$!
sleep 1.2
shot "$D/amber-sync-1-menu.png"
wait $K
keys key Return sleep 800
sleep 0.3
shot "$D/amber-sync-2-list.png"
check "six differences found" 'grep -q "sync: 6 difference" "$D/amber.log"'

# The list, by name: góry.jpg (←), lista.txt (←), notatki.txt (→), opis.txt (–),
# plaża.jpg (→), Wakacje/ (→). Space turns góry.jpg to skipped, Right sends opis.txt
# to the right.
keys key space sleep 200 key Down key Down key Down key Right sleep 300 &
K=$!
sleep 1.4
shot "$D/amber-sync-3-chosen.png"
wait $K
keys key Return sleep 1500
sleep 0.5
shot "$D/amber-sync-4-done.png"

check "a file only on the left copied right" '[[ $(cat "$R/plaża.jpg" 2>/dev/null) == lewy ]]'
check "a folder only on the left copied whole" '[[ $(cat "$R/Wakacje/Morze/fala.jpg" 2>/dev/null) == fala ]]'
check "newer on the left replaces the right" '[[ $(cat "$R/notatki.txt") == "nowy lewy" ]]'
check "its date kept" '[[ $(mtime "$R/notatki.txt") == $(mtime "$L/notatki.txt") ]]'
check "newer on the right replaces the left" '[[ $(cat "$L/lista.txt") == "nowy prawy" ]]'
check "a line set to skip is not copied" '[[ ! -e $L/góry.jpg ]]'
check "a line set to the right is copied" '[[ $(cat "$R/opis.txt") == "wersja lewa" ]]'
check "nothing deleted" '[[ -f $R/góry.jpg && -f $L/kot.jpg && -f $R/kot.jpg ]]'

# Again: only góry.jpg is left, and Escape closes it without copying.
keys key F9 sleep 200 key Right sleep 100 key Right sleep 200 key Down key Down key Down key Down \
    key Return sleep 800
check "again: one difference" 'grep -q "sync: 1 difference" "$D/amber.log"'
keys key Escape sleep 300
check "Escape copies nothing" '[[ ! -e $L/góry.jpg ]]'

keys key ctrl+q sleep 800
sleep 0.5
check "amber quit" '! kill -0 $A 2>/dev/null'
