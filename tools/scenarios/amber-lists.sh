#!/usr/bin/env bash
# amber's work on many files, as in Total Commander: all the files from the subfolders in
# one list (Ctrl+Shift+B), duplicates, splitting a file and joining the parts, the quick
# view beside (Ctrl+Shift+Q). Works only in a scratch folder.
#
#   tools/scenarios/amber-lists.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-lists-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-lists.XXXXXX")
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
[amber.keys]            # these have none of their own
duplicates = "Ctrl+Shift+D"
split = "Ctrl+Shift+S"
join = "Ctrl+Shift+J"
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    H=$SCRATCH/home
    mkdir -p "$H/Zdjecia/Gory" "$H/Zdjecia/Morze" "$H/.ukryte"
    head -c 300000 /dev/urandom >"$H/Zdjecia/Gory/szczyt.raw"
    cp "$H/Zdjecia/Gory/szczyt.raw" "$H/Zdjecia/Morze/kopia.raw"
    cp "$H/Zdjecia/Gory/szczyt.raw" "$H/Kopie/szczyt.raw"
    head -c 300000 /dev/urandom >"$H/Zdjecia/Morze/fala.raw"
    printf 'Lista: mleko, chleb\n' >"$H/lista.txt"
    printf 'Lista: mleko, chleb\n' >"$H/Dokumenty/stara-lista.txt"
    printf 'co innego, też tyle\n' >"$H/Dokumenty/inna.txt"
    printf 'tajne\n' >"$H/.ukryte/tajne.txt"
    for i in $(seq 200); do echo "wiersz $i"; done >"$H/a-dlugi.txt"
    head -c 2500000 /dev/urandom >"$H/film.bin"
    cp "$ROOT/docs/screenshots/lock.png" "$H/Obrazy/"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$SCRATCH/home \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 100 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-lists.sh"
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

L=$D/amber-lists.log
: >"$L"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Muzyka" >>"$L" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# --- All files from subfolders ---
all=$(find "$H" -path "$H/.*" -prune -o -type f -print | wc -l)
keys key ctrl+shift+b sleep 900
check "every file in one list" 'grep -q "search: $all found" "$L"'
shot "$D/amber-lists-1-all.png"
# F5 on one of them copies it to the other panel, without its folders.
to Zdjecia/Morze/fala
keys key F5 sleep 300 key Return sleep 800
check "F5 copies out of the list" '[[ -f $H/Muzyka/fala.raw ]]'
# F2 looks anew: the copy is there too.
keys key F2 sleep 900
check "F2 finds the new file" 'grep -q "search: $((all + 1)) found" "$L"'
# The filter stays over it, and hidden files are looked for when they are to show.
keys key ctrl+s sleep 300 type raw sleep 300 key Return sleep 200 key F2 sleep 900
shot "$D/amber-lists-1b-filter.png"
keys key ctrl+s sleep 300 key Escape sleep 300
keys key ctrl+h sleep 900
hidden=$(find "$H" -type f -print | wc -l)
check "hidden files shown: looked for anew" 'tail -5 "$L" | grep -q "search: $hidden found"'
keys key ctrl+h sleep 900
check "and hidden again" 'tail -5 "$L" | grep -q "search: $((all + 1)) found"'
rm "$H/Muzyka/fala.raw"
# Again: back to the folder.
keys key ctrl+shift+b sleep 500
to Dokumenty
keys key Return sleep 400 key BackSpace sleep 400
shot "$D/amber-lists-2-back.png"

# --- Duplicates ---
keys key ctrl+shift+d sleep 1200
check "two groups of duplicates" 'grep -q "duplicates: 2 group" "$L"'
shot "$D/amber-lists-3-duplicates.png"
# One of the three to the Trash: the other two stay, still a group.
to Kopie/szczyt
keys key F8 sleep 400 key Return sleep 900
shot "$D/amber-lists-4-one-less.png"
check "only the chosen one is gone" \
    '[[ ! -e $H/Kopie/szczyt.raw && -f $H/Zdjecia/Gory/szczyt.raw && -f $H/Zdjecia/Morze/kopia.raw ]]'
check "the other duplicates untouched" '[[ -f $H/lista.txt && -f $H/Dokumenty/stara-lista.txt ]]'
keys key ctrl+shift+b sleep 600 key ctrl+shift+b sleep 400

# --- Splitting and joining ---
to film
keys key ctrl+shift+s sleep 400
shot "$D/amber-lists-5-split.png"
# Too many parts: the dialog stays and says so.
keys key ctrl+u type "1 B" sleep 200 key Return sleep 300
shot "$D/amber-lists-6-split-wrong.png"
check "a wrong size splits nothing" '[[ -z $(ls "$H/Muzyka") ]]'
keys key ctrl+u type "1 MB" key Return sleep 900
check "three parts and the sum" '[[ $(ls "$H/Muzyka" | tr "\n" " ") == "film.bin.001 film.bin.002 film.bin.003 film.bin.crc " ]]'
check "the parts are the file" 'cat "$H/Muzyka/"film.bin.00? | cmp -s - "$H/film.bin"'
# Again: refused, the parts are there.
to film
keys key ctrl+shift+s sleep 400 key ctrl+u type "1 MB" key Return sleep 500
shot "$D/amber-lists-7-split-again.png"
keys key Escape sleep 200
# Joined in the first panel under another name, from the second part.
keys key Tab sleep 200
to film.bin.002
keys key ctrl+shift+j sleep 400
shot "$D/amber-lists-8-join.png"
keys key ctrl+u type "$H/caly.bin" key Return sleep 900
check "joined into the same file" 'cmp -s "$H/caly.bin" "$H/film.bin"'
# A damaged part is told, no file is left.
printf 'X' | dd of="$H/Muzyka/film.bin.002" bs=1 seek=100 conv=notrunc 2>/dev/null
keys key ctrl+shift+j sleep 400 key ctrl+u type "$H/zly.bin" key Return sleep 900
shot "$D/amber-lists-9-damaged.png"
check "a damaged part leaves no file" '[[ ! -e $H/zly.bin ]]'
keys key Escape sleep 200 key Tab sleep 200

# --- Quick view ---
to a-dlugi
keys key ctrl+shift+q sleep 700
check "the quick view shows the file" 'grep -q "quick view: $H/a-dlugi.txt" "$L"'
shot "$D/amber-lists-10-quick.png"
keys key shift+Page_Down sleep 400
shot "$D/amber-lists-11-quick-scrolled.png"
# The cursor moves on: a folder, then a picture in it.
to Obrazy
sleep 0.5
check "it follows the cursor" 'grep -q "quick view: $H/Obrazy" "$L"'
shot "$D/amber-lists-12-quick-folder.png"
keys key Return sleep 400 key Home key Down sleep 1500
shot "$D/amber-lists-13-quick-picture.png"
check "a picture beside" 'grep -q "quick view: $H/Obrazy/.*png" "$L"'
# The menu is over it, Tab changes the sides, the same key ends it.
keys key F9 sleep 200 key Left key Left sleep 300
shot "$D/amber-lists-14-quick-menu.png"
keys key Escape sleep 200 key Tab sleep 700
shot "$D/amber-lists-15-quick-other-side.png"
keys key Tab sleep 300 key ctrl+shift+q sleep 400
check "the quick view is off" 'tail -n 30 "$L" | grep -q "quick view: false"'
shot "$D/amber-lists-16-off.png"

keys key ctrl+q sleep 500
sleep 0.5
check "amber closed" '! kill -0 $A 2>/dev/null'
check "no warnings" '! grep -q "WARN" "$L"'
