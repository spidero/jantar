#!/usr/bin/env bash
# amber's archives: a ZIP opened as a folder (Enter, Backspace), copying out of it (F5),
# adding to it (F5 into it) and deleting in it (F8), dragging out of it (onto the other
# panel and into another program), packing (Alt+F5: ZIP, tar.gz, 7z when
# 7z is installed) and unpacking (Alt+F9). Works only in a scratch folder.
#
#   tools/scenarios/amber-archives.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-arc-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-arc.XXXXXX")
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
    printf 'Mleko 2 l\n' >"$H/Dokumenty/lista.txt"
    printf 'nowy\n' >"$H/Kopie/nowy.txt"
    # A ZIP with a folder only implied by its entries, and a tar.gz.
    python3 -I - "$H/paczka.zip" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("czytaj.md", "# Paczka\n")
    z.writestr("dokumenty/a.txt", "pierwszy\n")
    z.writestr("dokumenty/b.txt", "drugi\n")
    z.writestr("dokumenty/stare/c.txt", "trzeci\n")
PY
    tar -czf "$H/zrodla.tar.gz" -C "$H" Dokumenty
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$SCRATCH/home \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-archives.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
K=$H/Kopie
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# Escape from the start of the panel, then the quick search to `name`.
to() { keys key Escape sleep 100 key Home sleep 100 type "$1" sleep 300 key Escape sleep 200; }
zipnames() { python3 -I -c 'import sys, zipfile; print("\n".join(zipfile.ZipFile(sys.argv[1]).namelist()))' "$1"; }

: >"$D/amber-arc.log"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$K" >>"$D/amber-arc.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# --- A ZIP as a folder ---
to paczka
keys key Return sleep 800
check "Enter opens the ZIP" 'grep -q "archive: 4 entries in $H/paczka.zip" "$D/amber-arc.log"'
shot "$D/amber-arc-1-zip.png"
to dokumenty
keys key Return sleep 400
shot "$D/amber-arc-2-inside.png"
# F5 copies a.txt out to the other panel.
to a.txt
keys key F5 sleep 300 key Return sleep 1000
check "F5 copies out of the ZIP" '[[ $(cat "$K/a.txt" 2>/dev/null) == pierwszy ]]'
# F6 out of an archive only says why not.
to b.txt
keys key F6 sleep 400
shot "$D/amber-arc-3-no-move.png"
keys key Return sleep 300
check "F6 moves nothing out" '[[ ! -e $K/b.txt ]] && zipnames "$H/paczka.zip" | grep -qx dokumenty/b.txt'
# F8 deletes inside the ZIP.
keys key F8 sleep 400
shot "$D/amber-arc-4-delete.png"
keys key Return sleep 1200
check "F8 deletes in the ZIP" '! zipnames "$H/paczka.zip" | grep -qx dokumenty/b.txt && zipnames "$H/paczka.zip" | grep -qx dokumenty/a.txt'

# F5 from the other panel adds to the ZIP, into the folder shown.
keys key Tab sleep 200
to nowy
keys key F5 sleep 400
shot "$D/amber-arc-5-add.png"
keys key Return sleep 1200
check "F5 into the ZIP adds" 'zipnames "$H/paczka.zip" | grep -qx dokumenty/nowy.txt'
keys key Tab sleep 200

# Dragged out of the ZIP onto the other panel: taken out straight into its folder.
# (Rows: ".." at y 138, stare 164, a.txt 190, nowy.txt 216; the other panel from x 820.)
rm -f "$K/a.txt"
$TI move 300 190 press left sleep 100 move 330 196 sleep 100 move 900 300 sleep 200 move 905 300 \
    sleep 300 release left sleep 1200 >>"$D/ti.log" 2>&1
check "dragged out of the ZIP onto the other panel" '[[ $(cat "$K/a.txt" 2>/dev/null) == pierwszy ]]'
# Into another program: taken out to a folder of its own, then the list sent. The window
# that takes it opens once the drag has begun (a press in amber would raise amber over it).
$TI move 300 216 press left sleep 100 move 330 222 sleep 1500 move 600 380 sleep 200 move 620 380 \
    sleep 1500 release left sleep 1500 >>"$D/ti.log" 2>&1 &
ti=$!
sleep 0.6
"$REL/jantar-testinput" window target >"$D/arc-dnd-target.out" 2>>"$D/ti.log" &
win=$!
sleep 2
shot "$D/amber-arc-drag-out.png"
wait "$ti"
kill "$win" 2>/dev/null
wait "$win" 2>/dev/null
got=$(sed -n 's/^DROPPED copy file:\/\///p' "$D/arc-dnd-target.out")
check "dragged out of the ZIP into a program" '[[ $got == */amber-open-$A/drag-*/nowy.txt && -f $got ]]'

# Backspace twice: out of the archive, the cursor on it.
keys key BackSpace sleep 300 key BackSpace sleep 400

# --- Packing ---
to notatki
keys key alt+F5 sleep 400
shot "$D/amber-arc-6-pack.png"
keys key ctrl+u type "$K/notatki.tar.gz" sleep 200 key Return sleep 1200
check "Alt+F5 packs a tar.gz" 'tar -tzf "$K/notatki.tar.gz" 2>/dev/null | grep -qx notatki.txt'
to Dokumenty
keys key alt+F5 sleep 300 key Return sleep 1200
check "Alt+F5 packs a folder into a ZIP" 'zipnames "$K/Dokumenty.zip" | grep -qx Dokumenty/lista.txt'
if command -v 7z >/dev/null; then
    to raport
    keys key alt+F5 sleep 300 key ctrl+u type "$K/raport.7z" sleep 200 key Return sleep 2000
    check "Alt+F5 packs a 7z" '7z l "$K/raport.7z" 2>/dev/null | grep -q raport-2026.pdf'
fi

# --- Unpacking: the tar.gz, read-only (F8 does nothing there) ---
to zrodla
keys key alt+F9 sleep 400
shot "$D/amber-arc-7-unpack.png"
keys key Return sleep 1200
check "Alt+F9 unpacks the tar.gz" '[[ -f $K/Dokumenty/lista.txt ]]'
keys key Return sleep 800
check "Enter opens the tar.gz" 'grep -q "entries in $H/zrodla.tar.gz" "$D/amber-arc.log"'
keys key F8 sleep 600
check "a tar.gz stays as it was" 'tar -tzf "$H/zrodla.tar.gz" | grep -q Dokumenty/lista.txt'
shot "$D/amber-arc-8-tar.png"

keys key ctrl+q sleep 500
sleep 0.5
check "amber closed" '! kill -0 $A 2>/dev/null'
check "no warnings" '! grep -q "WARN" "$D/amber-arc.log"'
