#!/usr/bin/env bash
# Desktop icons in headless labwc with two outputs: icons on the primary output, a
# drag saves the position, a double click opens (a test entry that only touches a file),
# a new file shows up, the trash is emptied through its menu.
#
#   tools/scenarios/desktop.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktop.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/home/Desktop/Projekty" "$SCRATCH/data/Trash/files" \
        "$SCRATCH/data/Trash/info" "$SCRATCH/state" "$SCRATCH/cache"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n' >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/home/Desktop"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '[Desktop Entry]\nType=Application\nName=Test\nIcon=utilities-terminal\nExec=touch %s/opened\n' \
        "$SCRATCH" >"$SCRATCH/home/Desktop/test.desktop"
    chmod +x "$SCRATCH/home/Desktop/test.desktop"
    # Not executable: shown as a plain file; opening it asks before its command runs.
    printf '[Desktop Entry]\nType=Application\nName=Zzz\nExec=touch %s/untrusted\n' \
        "$SCRATCH" >"$SCRATCH/home/Desktop/obcy.desktop"
    touch "$SCRATCH/home/Desktop/notatki.txt" "$SCRATCH/data/Trash/files/stary.txt" \
        "$SCRATCH/data/Trash/info/stary.txt.trashinfo"
    # Nothing the system has may start: xdg-open only notes what it was given.
    mkdir -p "$SCRATCH/bin"
    printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s/xdg-open.log"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/xdg-open"
    export PATH=$SCRATCH/bin:$PATH
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --outputs 2 --timeout 60 \
        --script "$ROOT/tools/scenarios/desktop.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 2560 720"
D=$(dirname "$LOG")
DESK=$SCRATCH/home/Desktop
STATE_FILE=$SCRATCH/state/jantar/desktop-icons
# The saved places without the monitor ("@HEADLESS-1<tab>col<tab>row<tab>name").
state() { sed -E 's/^@[^\t]*\t//' "$STATE_FILE" >"$SCRATCH/places" 2>/dev/null; echo "$SCRATCH/places"; }

pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
icons() { grep -o 'desktop: [0-9]* icons' "$LOG" | tail -1 | grep -o '[0-9]*'; }
# Cells are 96 px wide from (8, 8).
CELL_W=96

$TI move 600 400 sleep 300
shot "$D/desktop-1.png"
n=$(icons)
# computer, trash, Projekty, notatki.txt, obcy.desktop (plain file), Test (entry)
[[ $n == 6 ]] && pass "6 icons on the desktop" || fail "icons: ${n:-none} (want 6)"
PRIMARY=$(grep -o 'panel on [A-Z0-9-]*' "$LOG" | head -1 | awk '{print $3}')
echo "primary: $PRIMARY" >>"$RESULT"

# The column holds: computer (0,0), trash (0,1), Projekty (0,2), notatki (0,3),
# obcy.desktop (0,4), Test (0,5)
# (folders first, then by name).
# Row height: 6 + 48 + 4 + 2 lines + 6; with the default 14 px font a line is 18 px.
ROW=100
ix() { echo $((8 + $1 * CELL_W + CELL_W / 2)); }

# Drag notatki.txt (0,3) to around column 3, row 1.
NX=$(ix 0 3); NY=$((8 + 3 * ROW + 30))
$TI move "$NX" "$NY" press left sleep 100 move $((NX + 50)) "$NY" sleep 50 \
    move $((NX + 3 * CELL_W)) $((NY - 2 * ROW)) sleep 100 release left sleep 400
shot "$D/desktop-2-dragged.png"
if grep -q "notatki.txt" "$(state)" 2>/dev/null; then
    cell=$(awk -F'\t' '$3 == "notatki.txt" { print $1 "," $2 }' "$(state)")
    [[ $cell == 3,1 ]] && pass "dragged icon saved at cell 3,1" || fail "dragged icon at $cell (want 3,1)"
else
    fail "no saved position"
fi

# Double click on Test (0,5): its Exec touches $SCRATCH/opened.
TX=$(ix 0 5); TY=$((8 + 5 * ROW + 30))
$TI move "$TX" "$TY" click left sleep 120 click left sleep 800
[[ -e $SCRATCH/opened ]] && pass "double click starts the entry's program" || fail "entry not started"
# The untrusted entry (0,4) only asks (a notification with "Trust and run"): not run,
# not handed to xdg-open.
UX=$(ix 0 4); UY=$((8 + 4 * ROW + 30))
$TI move "$UX" "$UY" click left sleep 120 click left sleep 800
shot "$D/desktop-trust.png"
grep -q 'obcy.desktop is not trusted, asking' "$LOG" && [[ ! -e $SCRATCH/untrusted ]] &&
    ! grep -q 'obcy.desktop' "$SCRATCH/xdg-open.log" 2>/dev/null &&
    pass "non-executable entry asks first" || fail "non-executable entry"
# "Trust and run": made executable, then started.
$TI move "${TRUST_X:-1230}" "${TRUST_Y:-110}" sleep 200 click left sleep 800
[[ -x $DESK/obcy.desktop && -e $SCRATCH/untrusted ]] &&
    pass "trust and run makes it executable and starts it" || fail "trust and run"

# A new file appears.
touch "$DESK/nowy.txt"
sleep 0.5
[[ $(icons) == 7 ]] && pass "new file shows up" || fail "icons after a new file: $(icons)"

# Rectangle from the empty cell (1,2) over Projekty (0,2) and nowy.txt (0,3), shot while
# held; then drag the two together five columns right.
$TI move 150 228 press left sleep 100 move 120 260 sleep 50 move 40 368 sleep 1500 release left sleep 300 &
BAND=$!
sleep 1.2
shot "$D/desktop-band.png"
wait "$BAND"
PX=$(ix 0 2); PY=$((8 + 2 * ROW + 30))
$TI move "$PX" "$PY" press left sleep 100 move $((PX + 50)) "$PY" sleep 50 \
    move $((PX + 5 * CELL_W)) "$PY" sleep 100 release left sleep 400
shot "$D/desktop-group.png"
cells=$(awk -F'\t' '$3 == "Projekty" || $3 == "nowy.txt" { print $3 "=" $1 "," $2 }' "$(state)" | LC_ALL=C sort | xargs)
[[ $cells == "Projekty=5,2 nowy.txt=5,3" ]] && pass "rectangle selects two icons, dragged together" \
    || fail "after the group drag: $cells (want Projekty=5,2 nowy.txt=5,3)"
cell=$(awk -F'\t' '$3 == "notatki.txt" { print $1 "," $2 }' "$(state)")
[[ $cell == 3,1 ]] && pass "other icons stay" || fail "notatki.txt at $cell"

# Trash (0,1): right click -> "Empty trash…" (2nd item) -> confirm (1st item).
RX=$(ix 0 1); RY=$((8 + 1 * ROW + 30))
$TI move "$RX" "$RY" click right sleep 400
shot "$D/desktop-3-menu.png"
$TI move $((RX + 40)) $((RY + 44)) sleep 100 click left sleep 400
shot "$D/desktop-4-confirm.png"
$TI move $((RX + 40)) $((RY + 14)) sleep 100 click left sleep 600
shot "$D/desktop-5-emptied.png"
[[ -z $(ls -A "$SCRATCH/data/Trash/files") ]] && pass "trash emptied after confirming" || fail "trash not emptied"
grep -q 'trash emptied' "$LOG" && pass "logged" || fail "no log of emptying"

grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
grep -E 'desktop|menu' "$LOG" | tail -12 >>"$RESULT"
