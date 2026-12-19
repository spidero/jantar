#!/usr/bin/env bash
# amber, the two-panel file manager, in headless labwc: both panels, marks, F5 copy to
# the other panel, F7 new folder, F8 to the Trash (confirmed), one panel (Ctrl+P), F6 move,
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

# F7: a new folder, typed in one call (the virtual keyboard goes away after it).
keys key F7 sleep 300 type "Nowy" sleep 300 &
K=$!
sleep 1.1
shot "$D/amber-4-newfolder.png"
wait $K
keys key Return sleep 500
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

# F2 renames the file under the cursor.
keys key F2 sleep 300 key ctrl+u type "nowa.sh" key Return sleep 600
check "F2 renames" '[[ -f $SCRATCH/kopie/nowa.sh && ! -e $SCRATCH/kopie/skrypt.sh ]]'

# A file made outside shows up in the panel by itself: find it and put it in the Trash.
printf 'x\n' >"$H/zzz-z-zewnatrz.txt"
sleep 0.8
keys key Tab type zzz key F8 sleep 500 key Return sleep 800
check "live refresh" '[[ -f $XDG_DATA_HOME/Trash/files/zzz-z-zewnatrz.txt ]]'

# Sorting by size (Ctrl+F6), the menu (F9, View) and About (Help, second item).
keys key ctrl+F6 sleep 300
sleep 0.3
shot "$D/amber-9-sorted.png"
keys key F9 key Right key Right key Right sleep 300
sleep 0.3
shot "$D/amber-10-menu.png"
keys key Right key Down key Return sleep 300
sleep 0.4
shot "$D/amber-11-about.png"
keys key Escape key F1 sleep 300
sleep 0.4
shot "$D/amber-12-keys.png"
keys key Escape key F10 sleep 300
sleep 0.5
check "F10 quits" '! kill -0 $A 2>/dev/null'

# The Trash on the desktop (the second icon of the first column): a double click opens it
# in amber (no mimeapps.list names another file manager), in one panel.
TX=$((8 + 96 / 2)); TY=$((8 + 100 + 30))
$TI move "$TX" "$TY" click left sleep 120 click left sleep 1500 >>"$D/ti.log" 2>&1
A=$(pgrep -nx jantar-amber)
check "desktop Trash opens amber" '[[ -n $A ]] && tr "\0" " " </proc/$A/cmdline | grep -q "trash:///"'
shot "$D/amber-7-trash.png"
[[ -n $A ]] && kill "$A" 2>/dev/null
check "no errors" '! grep -qi "panicked" "$D/amber.log"'
