#!/usr/bin/env bash
# amber, the two-panel file manager, in headless labwc: both panels, marks, F5 copy to
# the other panel, F7 new folder (the caret moved by arrows and a click), F8 to the Trash (confirmed), one panel (Ctrl+P), F6 move,
# and the Trash opened from the desktop (in amber, one panel). Works only in a scratch folder.
#
#   tools/scenarios/amber.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-*.png next
# to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Dokumenty/Faktury" "$SCRATCH/home/Obrazy" "$SCRATCH/home/Muzyka" \
        "$SCRATCH/home/Projekty/jantar" "$SCRATCH/kopie"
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
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    H=$SCRATCH/home
    printf 'Lista zakupów\n' >"$H/notatki.txt"
    head -c 48000 /dev/zero >"$H/raport-2026.pdf"
    head -c 2400000 /dev/zero >"$H/zdjecie-gory.jpg"
    head -c 980 /dev/zero >"$H/skrypt.sh"
    head -c 5300000 /dev/zero >"$H/prezentacja.odp"
    printf '[x]\n' >"$H/.ukryty"
    for f in budzet.ods umowa.odt; do head -c 23000 /dev/zero >"$H/Dokumenty/$f"; done
    printf 'stary\n' >"$SCRATCH/kopie/archiwum.tar.gz"
    # A real picture and a text to look at (F3), in Obrazy so the home listing stays as it is.
    python3 -I - "$H/Obrazy/widok.png" <<'PY'
import struct, sys, zlib
w, h = 480, 300
rows = b"".join(
    b"\0" + bytes(c for x in range(w) for c in (
        40 + 180 * x // w, 90 + 100 * y // h, 160 - 80 * y // h if y < h * 2 // 3 else 60))
    for y in range(h))
def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) \
    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
open(sys.argv[1], "wb").write(png)
PY
    {
        echo "Wycieczka w Bieszczady"
        echo
        for i in $(seq 1 40); do echo "$i. dzień: szlak, schronisko, $((i * 7 % 23 + 5)) km"; done
    } >"$H/Obrazy/opis.txt"
    touch -d '2026-11-02 09:15' "$H/raport-2026.pdf" "$H/Muzyka"
    touch -d '2026-12-18 17:40' "$H/zdjecie-gory.jpg"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$SCRATCH/home \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber.sh"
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
ti() { $TI "$@" >>"$D/ti.log" 2>&1; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }

$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
(cd "$H" && exec "$REL/jantar-amber" "$H" "$SCRATCH/kopie") >>"$D/amber.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'
shot "$D/amber-1-panels.png"

# Marks: Insert on two files (the cursor starts on the first folder).
keys key End key Up key Insert key Insert key Up
sleep 0.5
shot "$D/amber-2-marks.png"

# F5: the dialog with the other panel's folder, Enter copies the two marked files.
keys key F5 sleep 600 &
K=$!
sleep 0.8
shot "$D/amber-3-copy.png"
wait $K
keys key Return sleep 800
check "copied to the other panel" '[[ -f $SCRATCH/kopie/skrypt.sh && -f $SCRATCH/kopie/zdjecie-gory.jpg ]]'
check "originals stay" '[[ -f $H/skrypt.sh ]]'

# F7: a new folder, typed in one call (the virtual keyboard goes away after it); the
# arrows move the caret in the line ("Nwy", two to the left, "o").
keys key F7 sleep 300 type "Nwy" key Left key Left type "o" sleep 300 &
K=$!
sleep 1.1
shot "$D/amber-4-newfolder.png"
wait $K
# A click at the line's start puts the caret there: Delete takes the "N", typed again
# (with the caret still after "No" it would make "NoNy").
ti move 360 267 sleep 200 click left sleep 300
keys key Delete type "N" key Return sleep 500
check "new folder" '[[ -d $H/Nowy ]]'

# F8 on the new folder: asks first, Enter moves it to the Trash.
keys key F8 sleep 600 &
K=$!
sleep 0.8
shot "$D/amber-5-trash-ask.png"
wait $K
keys key Return sleep 800
check "folder in the Trash" '[[ ! -e $H/Nowy && -d $XDG_DATA_HOME/Trash/files/Nowy ]]'

# Tab to the other panel, Ctrl+P: one panel.
keys key Tab key ctrl+p sleep 300
sleep 0.4
shot "$D/amber-6-single.png"

# F6 in the one panel: the archive (below "..") goes to the other panel's folder.
keys key Down key F6 sleep 500 key Return sleep 800
check "moved to the other panel" '[[ -f $H/archiwum.tar.gz && ! -e $SCRATCH/kopie/archiwum.tar.gz ]]'
keys key ctrl+p sleep 300

# Quick search "s" in the copies, F5 back home: the name is taken, the question comes;
# Right moves from Skip to Keep both.
keys type s key F5 sleep 500 key Return sleep 800 &
K=$!
sleep 1.6
shot "$D/amber-8-conflict.png"
wait $K
keys key Right key Return sleep 800
check "conflict keeps both" '[[ $(ls "$H" | grep -c "^skrypt") == 2 ]]'

# Shift+F6 renames the file under the cursor.
keys key shift+F6 sleep 300 key ctrl+u type "nowa.sh" key Return sleep 600
check "Shift+F6 renames" '[[ -f $SCRATCH/kopie/nowa.sh && ! -e $SCRATCH/kopie/skrypt.sh ]]'

# A file made outside shows up in the panel by itself: find it and put it in the Trash.
printf 'x\n' >"$H/zzz-z-zewnatrz.txt"
sleep 0.8
keys key Tab type zzz key F8 sleep 500 key Return sleep 800
check "live refresh" '[[ -f $XDG_DATA_HOME/Trash/files/zzz-z-zewnatrz.txt ]]'

# Sorting by size (Ctrl+F6), the menu (F9, View) and About (Help, third item).
keys key ctrl+F6 sleep 300
sleep 0.3
shot "$D/amber-9-sorted.png"
keys key F9 key Right key Right key Right sleep 300
sleep 0.3
shot "$D/amber-10-menu.png"
keys key Right key Down key Down key Return sleep 300
sleep 0.4
shot "$D/amber-11-about.png"
keys key Escape key F1 sleep 300
sleep 0.4
shot "$D/amber-12-keys.png"
keys key Escape

# Drag and drop (amber is both the program the files come from and the one they go to,
# through the compositor). notatki.txt onto the other panel: one file system, moved.
$TI move 230 397 press left sleep 100 move 250 397 sleep 100 move 700 420 sleep 200 \
    move 900 420 sleep 1500 release left sleep 800 >>"$D/ti.log" 2>&1 &
K=$!
sleep 1.6
shot "$D/amber-13-drag.png"
wait $K
# Beside the pointer (at 900 420): the label's edge, in the accent color.
label() { python3 -I -c 'from PIL import Image; import sys; im = Image.open(sys.argv[1]).convert("RGB")
r, g, b = im.getpixel((960, 430)); sys.exit(not (b > 150 and r < 90))' "$1"; }
check "what is dragged shows at the pointer" 'label "$D/amber-13-drag.png"'
check "dragged to the other panel" '[[ -f $SCRATCH/kopie/notatki.txt && ! -e $H/notatki.txt ]]'
# raport-2026.pdf onto the Dokumenty row: into that folder.
$TI move 230 319 press left sleep 100 move 250 319 sleep 100 move 230 200 sleep 200 \
    move 230 163 sleep 600 release left sleep 800 >>"$D/ti.log" 2>&1
check "dragged into a folder" '[[ -f $H/Dokumenty/raport-2026.pdf && ! -e $H/raport-2026.pdf ]]'
# "skrypt (2).sh" out to another program: the desktop.
$TI move 230 345 press left sleep 100 move 250 345 sleep 100 move 90 450 sleep 200 \
    move 80 460 sleep 600 release left sleep 1000 >>"$D/ti.log" 2>&1
check "dragged to the desktop" '[[ -f "$SCRATCH/desk/skrypt (2).sh" ]]'

# Two marked folders: the label counts them. Let go on their own panel, they stay.
keys key Home key Down key Insert key Insert
$TI move 230 163 press left sleep 100 move 250 163 sleep 100 move 700 420 sleep 200 \
    move 900 420 sleep 1500 move 400 560 sleep 300 release left sleep 800 >>"$D/ti.log" 2>&1 &
K=$!
sleep 1.6
shot "$D/amber-13b-drag-two.png"
wait $K
check "the label shows for two" 'label "$D/amber-13b-drag-two.png"'
check "let go at home they stay" '[[ -d $H/Dokumenty && -d $H/Muzyka ]]'
keys sleep 300
shot "$D/amber-13c-drag-over.png"
check "the label goes with the drag" '! label "$D/amber-13c-drag-over.png"'
keys key Home key Down key Insert key Insert

# Marking by mask (+ on the keypad), then Shift+F2: what differs between the panels.
$TI move 400 520 click left sleep 300 >>"$D/ti.log" 2>&1
keys key Home key KP_Add sleep 300 key ctrl+u type "*.sh" sleep 200 &
K=$!
sleep 1.2
shot "$D/amber-14-mask.png"
wait $K
keys key Return sleep 300 key KP_Subtract sleep 200 key ctrl+u type "*" key Return sleep 300
keys key shift+F2 sleep 300
sleep 0.3
shot "$D/amber-15-compare.png"
keys key KP_Subtract sleep 200 key ctrl+u type "*" key Return key Tab key KP_Subtract sleep 200 \
    key ctrl+u type "*" key Return key Tab sleep 300

# Properties of Dokumenty (Alt+Enter): size of what is inside, permissions.
keys key Home key Down key alt+Return sleep 800
sleep 0.4
shot "$D/amber-16-properties.png"
keys key Escape

# F3 on a text and on a picture, in Obrazy.
keys key Home key Down key Down key Down key Return sleep 400 key End key F3 sleep 900
sleep 0.4
shot "$D/amber-17-view-text.png"
keys key Escape key Home key Down key F3 sleep 600
sleep 0.4
shot "$D/amber-18-view-picture.png"
keys key Escape

# Ctrl+T: a second tab, which goes back home.
keys key ctrl+t sleep 300 key BackSpace sleep 400
sleep 0.3
shot "$D/amber-19-tabs.png"
# Alt+F1 on the right panel: its places (the session keeps Alt+F2 for running commands).
keys key Tab key alt+F1 sleep 400
sleep 0.3
shot "$D/amber-20-places.png"
keys key Escape key Tab
# The right mouse button on a row of the left panel.
$TI move 300 240 click right sleep 400 >>"$D/ti.log" 2>&1
sleep 0.3
shot "$D/amber-21-context.png"
# Ctrl+Q asks first; Escape keeps amber; ticking "Do not ask again" (Ctrl+Space) and
# Return quits and keeps [amber] confirm_quit = false.
keys key Escape key ctrl+q sleep 500
shot "$D/amber-22-quit-ask.png"
keys key Escape sleep 300
check "Ctrl+Q asks before quitting" 'kill -0 $A 2>/dev/null'
keys key ctrl+q sleep 400 key ctrl+space sleep 200 key Return sleep 300
sleep 0.5
check "Ctrl+Q quits" '! kill -0 $A 2>/dev/null'
check "and asks no more" 'grep -q "^confirm_quit = false" "$SCRATCH/config/jantar/jantar.toml"'

# The Trash on the desktop (the second icon of the first column): a double click opens it
# in amber (no mimeapps.list names another file manager), in one panel.
TX=$((8 + 96 / 2)); TY=$((8 + 100 + 30))
$TI move "$TX" "$TY" click left sleep 120 click left sleep 1500 >>"$D/ti.log" 2>&1
A=$(pgrep -nx jantar-amber)
check "desktop Trash opens amber" '[[ -n $A ]] && tr "\0" " " </proc/$A/cmdline | grep -q "trash:///"'
shot "$D/amber-7-trash.png"
[[ -n $A ]] && kill "$A" 2>/dev/null
check "no errors" '! grep -qi "panicked" "$D/amber.log"'
