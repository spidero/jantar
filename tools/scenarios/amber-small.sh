#!/usr/bin/env bash
# amber's small tools: a new file (Shift+F4), a terminal in the folder (Alt+T), folder sizes
# (Space, Alt+Shift+Enter), the filter (Ctrl+S), checksums (File menu) with a pasted sum.
# Works only in a scratch folder.
#
#   tools/scenarios/amber-small.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-small-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-small.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Dokumenty" "$SCRATCH/home/Obrazy" "$SCRATCH/home/Muzyka" "$SCRATCH/home/Kopie"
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
    H=$SCRATCH/home
    printf 'Lista zakupów: mleko, chleb\n' >"$H/notatki.txt"
    head -c 48000 /dev/zero >"$H/raport-2026.pdf"
    head -c 2400000 /dev/zero >"$H/zdjecie-gory.jpg"
    printf '#!/bin/sh\necho hej\n' >"$H/skrypt.sh"
    for f in budzet.ods umowa.odt; do head -c 23000 /dev/zero >"$H/Dokumenty/$f"; done
    head -c 3000000 /dev/zero >"$H/Muzyka/a.ogg"
    printf 'abc' >"$H/obraz.iso"
    # A terminal that only says where it was opened.
    printf '#!/bin/sh\npwd >"%s/terminal"\n' "$SCRATCH" >"$SCRATCH/fake-term"
    chmod +x "$SCRATCH/fake-term"
    printf 'Mleko 2 l\n' >"$H/Dokumenty/lista.txt"
    printf 'nic tu nie ma\n' >"$H/Dokumenty/inna.txt"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export TERMINAL=$SCRATCH/fake-term XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$SCRATCH/home \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-small.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# Escape from the start of the panel, then the quick search to `name`.
to() { keys key Escape sleep 100 key Home sleep 100 type "$1" sleep 300 key Escape sleep 200; }

: >"$D/amber-small.log"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Kopie" >>"$D/amber-small.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# --- New file, terminal ---
keys key shift+F4 sleep 300 type "nowy.txt" sleep 200 key Return sleep 500
check "Shift+F4 makes an empty file" '[[ -f $H/nowy.txt && ! -s $H/nowy.txt ]]'
printf 'keep' >"$H/jest.txt"
keys key shift+F4 sleep 300 type "jest.txt" sleep 200 key Return sleep 500 key Escape sleep 200
check "a file that is there is left alone" '[[ $(cat "$H/jest.txt") == keep ]]'
keys key alt+t sleep 800
check "Alt+T opens a terminal in the folder" '[[ $(cat "$SCRATCH/terminal") == "$H" ]]'

# --- Folder sizes ---
to Muzyka
keys key space sleep 800
check "Space counts the folder" 'grep -q "counted $H/Muzyka: 3000000" "$D/amber-small.log"'
grim "$D/amber-small-size.png"
keys key space sleep 200 key alt+shift+Return sleep 1200
check "Alt+Shift+Enter counts them all" 'grep -q "counted $H/Dokumenty: " "$D/amber-small.log"'

# --- Filter ---
# Only raport-2026.pdf is left: Ctrl+A, F8 moves nothing else to the Trash.
keys key ctrl+s sleep 200 type "raport" sleep 400
grim "$D/amber-small-filter.png"
keys key Return sleep 200 key ctrl+a sleep 200 key F8 sleep 400 key Return sleep 1200
check "commands work on what the filter shows" \
    '[[ ! -e $H/raport-2026.pdf && -f $H/notatki.txt && -d $H/Dokumenty ]]'
keys key Escape sleep 400

# --- Checksums ---
SUM=ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
to obraz.
printf '%s\n' "$SUM" | wl-copy
# The File menu: Checksums is above Quit (the last one).
sums() { keys key Escape sleep 100 key F9 sleep 200 key Up sleep 100 key Up sleep 100 key Return sleep 700; }
sums
check "the sums are counted" 'grep -q "checksums of $H/obraz.iso.*$SUM" "$D/amber-small.log"'
keys key ctrl+v sleep 500
grim "$D/amber-small-sums.png"
# "Copy SHA-256" is left of Close.
wl-copy other
keys key Tab sleep 200 key Return sleep 400
check "the sum is copied" '[[ $(timeout 3 wl-paste -n) == "$SUM" ]]'
printf '%s  obraz.iso\n' "${SUM/ba/ab}" >"$H/SHA256SUMS"
to obraz.
sums
grim "$D/amber-small-differs.png"
keys key Escape sleep 200

check "amber still runs" 'kill -0 $A 2>/dev/null'
check "no errors in the log" '! grep -E "ERROR|panicked" "$D/amber-small.log"'
kill $A 2>/dev/null
