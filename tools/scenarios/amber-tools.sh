#!/usr/bin/env bash
# amber's everyday tools: the clipboard (Ctrl+C, Ctrl+X, Ctrl+V, also with other programs
# through wl-copy and wl-paste), searching (Alt+F7), favourite folders (Ctrl+D),
# changing permissions (File menu), renaming many (Ctrl+M). Works only in a scratch folder.
#
#   tools/scenarios/amber-tools.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-tools-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-tools.XXXXXX")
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
confirm_quit = false    # F10 quits at once
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    H=$SCRATCH/home
    printf 'Lista zakupów: mleko, chleb\n' >"$H/notatki.txt"
    head -c 48000 /dev/zero >"$H/raport-2026.pdf"
    head -c 2400000 /dev/zero >"$H/zdjecie-gory.jpg"
    printf '#!/bin/sh\necho hej\n' >"$H/skrypt.sh"
    for f in budzet.ods umowa.odt; do head -c 23000 /dev/zero >"$H/Dokumenty/$f"; done
    printf 'Mleko 2 l\n' >"$H/Dokumenty/lista.txt"
    printf 'nic tu nie ma\n' >"$H/Dokumenty/inna.txt"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$SCRATCH/home \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-tools.sh"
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

: >"$D/amber-tools.log"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Kopie" >>"$D/amber-tools.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# --- Clipboard ---
# Ctrl+C on notatki.txt, Tab, Ctrl+V: a copy in Kopie.
to notatki
keys key ctrl+c sleep 300 key Tab sleep 200 key ctrl+v sleep 1200
check "Ctrl+C, Ctrl+V copies" '[[ -f $H/Kopie/notatki.txt && -f $H/notatki.txt ]]'
# Other programs read it as files.
check "wl-paste sees a GNOME copy" \
    '[[ $(timeout 3 wl-paste -n -t x-special/gnome-copied-files | head -1) == copy ]]'
check "wl-paste sees a URI list" \
    'timeout 3 wl-paste -n -t text/uri-list | grep -q "^file://$H/notatki.txt"'

# Ctrl+X on skrypt.sh, Ctrl+V in the other panel: moved.
keys key Tab sleep 200
to skrypt
keys key ctrl+x sleep 300 key Tab sleep 200 key ctrl+v sleep 1200
check "Ctrl+X, Ctrl+V moves" '[[ -f $H/Kopie/skrypt.sh && ! -e $H/skrypt.sh ]]'
check "after a move the clipboard is free" \
    '! timeout 3 wl-paste -n -l 2>/dev/null | grep -q gnome-copied-files'

# Files from another program: wl-copy offers a URI list, amber pastes it.
printf 'file://%s/raport-2026.pdf\r\n' "$H" | wl-copy -t text/uri-list
sleep 0.5
keys key ctrl+v sleep 1200
check "paste from another program" '[[ -f $H/Kopie/raport-2026.pdf && -f $H/raport-2026.pdf ]]'
# A GNOME cut from another program moves.
printf 'cut\nfile://%s/zdjecie-gory.jpg' "$H" | wl-copy -t x-special/gnome-copied-files
sleep 0.5
keys key ctrl+v sleep 1500
check "a GNOME cut moves" '[[ -f $H/Kopie/zdjecie-gory.jpg && ! -e $H/zdjecie-gory.jpg ]]'
shot "$D/amber-tools-1-clipboard.png"

# Mark menu with the clipboard items.
keys key F9 sleep 300 key Right sleep 400
shot "$D/amber-tools-2-mark-menu.png"
keys key Escape sleep 200

# --- Search ---
# From the home folder: *.txt containing "mleko" (case ignored), also in subfolders.
keys key Tab sleep 200 key alt+F7 sleep 300 key ctrl+u type "*.txt" sleep 200
shot "$D/amber-tools-3-search.png"
keys key Return sleep 300 type "mleko" key Return sleep 1500
check "search finds 3 files" 'grep -q "search: 3 found" "$D/amber-tools.log"'
shot "$D/amber-tools-4-results.png"
# F5 on a result copies it from its own folder.
keys key F5 sleep 300 key Return sleep 1200
check "F5 copies a result" '[[ -f $H/Kopie/lista.txt && -f $H/Dokumenty/lista.txt ]]'
# Backspace leaves the results; a search finding nothing says so.
keys key BackSpace sleep 300 key alt+F7 sleep 300 key ctrl+u type "*.xyz" key Return sleep 300 \
    key Return sleep 1000
check "nothing found" 'grep -q "search: 0 found" "$D/amber-tools.log"'
shot "$D/amber-tools-5-nothing.png"
keys key Return sleep 300

# --- Favourites ---
TOML=$SCRATCH/config/jantar/jantar.toml
to Dokumenty
keys key Return sleep 300 key ctrl+d sleep 300 key Return sleep 600
check "Ctrl+D adds the folder" 'grep -q "^favourites = \[\"~/Dokumenty\"\]" "$TOML"'
keys key BackSpace sleep 300 key ctrl+d sleep 400
shot "$D/amber-tools-6-favourites.png"
# The favourite opens; there Ctrl+D offers to remove it.
keys key Return sleep 500 key ctrl+d sleep 300 key Down sleep 100 key Return sleep 600
check "Ctrl+D removes it again" 'grep -qE "^favourites = \[ *\]" "$TOML"'

# --- Permissions (File, Change permissions: above Checksums, which only files have, and Quit) ---
chmod 644 "$H/Dokumenty/inna.txt"
perms() { keys key F9 sleep 300 key Up sleep 100 key Up sleep 100 key Up sleep 100 key Return sleep 400 "$@"; }
to inna
perms key ctrl+u type "u+x,go-r" sleep 300
shot "$D/amber-tools-7-perms.png"
keys key Return sleep 500
check "u+x,go-r gives 700" '[[ $(stat -c %a "$H/Dokumenty/inna.txt") == 700 ]]'
# Not a mode: Enter keeps the dialog, nothing changes.
perms key ctrl+u type "9" key Return sleep 300 key Escape sleep 300
check "a wrong mode changes nothing" '[[ $(stat -c %a "$H/Dokumenty/inna.txt") == 700 ]]'
# A folder with what it holds (Ctrl+Space ticks the box).
keys key BackSpace sleep 400
to Kopie
keys key F9 sleep 300 key Up sleep 100 key Up sleep 100 key Return sleep 400 key ctrl+u type "go-rwx" key ctrl+space sleep 200 key Return sleep 600
check "go-rwx inside a folder" \
    '[[ $(stat -c %a "$H/Kopie") == 700 && -z $(find "$H/Kopie" -perm /077) && -n $(ls "$H/Kopie") ]]'

# --- Renaming many: everything in Kopie ---
before=$(ls "$H/Kopie" | wc -l)
keys key Return sleep 400 key ctrl+a sleep 200 key ctrl+m sleep 300 key ctrl+u type "x" sleep 300
shot "$D/amber-tools-8-rename-twice.png"
keys key Return sleep 300 key Escape sleep 300
check "the same name twice renames nothing" '[[ -f $H/Kopie/notatki.txt ]]'
keys key ctrl+m sleep 300 key ctrl+u type "plik-[C].[E]" sleep 300
shot "$D/amber-tools-9-rename.png"
keys key Return sleep 600
check "Ctrl+M renames all" \
    '[[ $(ls "$H/Kopie" | grep -cE "^plik-[0-9]\.") == "$before" && -f $H/Kopie/plik-1.txt ]]'

keys key F10 sleep 500
sleep 0.5
check "amber closed" '! kill -0 $A 2>/dev/null'
check "no warnings" '! grep -q "WARN" "$D/amber-tools.log"'
