#!/usr/bin/env bash
# Desktop file operations in headless labwc: "Move to the trash…" from an icon's menu
# (confirmed; a .trashinfo written), several icons dropped on a folder and one on the
# trash (confirmed), "New folder" from the wallpaper menu named in place, renaming in
# place (Enter saves, Esc cancels, a taken name is refused and reported).
#
#   tools/scenarios/desktop-files.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktop-files.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/home/Desktop/Archiwum" "$SCRATCH/data" \
        "$SCRATCH/state" "$SCRATCH/cache"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n' >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/home/Desktop"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    touch "$SCRATCH/home/Desktop/"{a,b,c}.txt
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=C.UTF-8 LC_ALL= LC_MESSAGES= SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 \
        --script "$ROOT/tools/scenarios/desktop-files.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
DESK=$SCRATCH/home/Desktop
TRASH=$SCRATCH/data/Trash
STATE_FILE=$SCRATCH/state/jantar/desktop-icons
# The saved places without the monitor ("@HEADLESS-1<tab>col<tab>row<tab>name").
state() { sed -E 's/^@[^\t]*\t//' "$STATE_FILE" >"$SCRATCH/places" 2>/dev/null; echo "$SCRATCH/places"; }

pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# Cells are 96x100 from (8, 8); x y of the middle of an icon in cell c r.
ix() { echo $((8 + $1 * 96 + 48)); }
iy() { echo $((8 + $1 * 100 + 30)); }
# Menu items are 30 px apart, the first 14 px below and 40 px right of the click.
item() { $TI move $(($1 + 40)) $(($2 + 14 + 30 * ($3 - 1))) sleep 100 click left sleep 600; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
drag() { # from x y to x y
    $TI move "$1" "$2" press left sleep 100 move $(($1 + 20)) "$2" sleep 50 \
        move "$3" "$4" sleep 150 move $(($3 + 1)) "$4" sleep 150 release left sleep 500
}

$TI move 600 400 sleep 300
# Computer (0,0), Trash (0,1), Archiwum (0,2), a.txt (0,3), b.txt (0,4), c.txt (0,5).

# 1. a.txt: right click, "Move to the trash…" (3rd), confirm (1st).
X=$(ix 0); Y=$(iy 3)
$TI move "$X" "$Y" click right sleep 500
shot "$D/files-1-menu.png"
item "$X" "$Y" 3
shot "$D/files-2-confirm.png"
check "the trash asks first" '[[ -e $DESK/a.txt ]]'
item "$X" "$Y" 1
check "moved to the trash" '[[ ! -e $DESK/a.txt && -e $TRASH/files/a.txt ]]'
check "with its .trashinfo" 'grep -q "^Path=$DESK/a.txt$" "$TRASH/info/a.txt.trashinfo" 2>/dev/null'

# 2. Select b.txt and c.txt with a rectangle, drop them on Archiwum (0,2).
$TI move 150 $(($(iy 4) - 10)) press left sleep 100 move 120 $(($(iy 4) + 20)) sleep 50 \
    move 40 $(($(iy 5) + 30)) sleep 200 release left sleep 300
drag "$(ix 0)" "$(iy 4)" "$(ix 0)" "$(iy 2)"
shot "$D/files-3-into-folder.png"
check "two files dropped on a folder" '[[ -e $DESK/Archiwum/b.txt && -e $DESK/Archiwum/c.txt && ! -e $DESK/b.txt ]]'

# 3. A new file dropped on the trash: asks, then goes.
touch "$DESK/d.txt"
sleep 0.6
# d.txt takes the first free cell: (0,3).
drag "$(ix 0)" "$(iy 3)" "$(ix 0)" "$(iy 1)"
shot "$D/files-4-drop-trash.png"
check "a drop on the trash asks first" '[[ -e $DESK/d.txt ]]'
item "$(ix 0)" "$(iy 1)" 1
check "dropped file moved to the trash" '[[ ! -e $DESK/d.txt && -e $TRASH/files/d.txt ]]'

# 4. New folder from the wallpaper menu, named in place. The keyboard is there before the
# menu opens (as a real one): the menu has it and loses it as it closes, which must not
# end the edit that has just begun.
keys sleep 2500 type Photos sleep 200 key Return sleep 600 &
KEYS=$!
sleep 0.8
$TI move 600 300 click right sleep 500
item 600 300 1
shot "$D/files-5-new-folder.png"
check "new folder made" '[[ -d "$DESK/New folder" ]]'
wait "$KEYS"
shot "$D/files-6-named.png"
check "new folder named in place" '[[ -d $DESK/Photos && ! -e "$DESK/New folder" ]]'
check "it stays where the menu opened" 'awk -F"\t" "\$3 == \"Photos\" && \$1 >= 4" "$(state)" | grep -q .'

# 5. Rename e.txt (the selection is the name without .txt): Enter saves.
touch "$DESK/e.txt" "$DESK/g.txt"
sleep 0.6
E=$(awk -F'\t' '$3 == "e.txt" { print $1 " " $2 }' "$(state)")
read -r EC ER <<<"${E:-0 3}"
X=$(ix "$EC"); Y=$(iy "$ER")
$TI move "$X" "$Y" click right sleep 500
item "$X" "$Y" 2
# One input program for the whole edit: its virtual keyboard goes away when it ends,
# and losing the keyboard ends the edit (as it should).
keys type f sleep 1500 key Return sleep 600 &
KEYS=$!
sleep 0.9
# A file that sorts before it appears meanwhile: the edit stays on e.txt.
touch "$DESK/aa.txt"
sleep 0.5
shot "$D/files-7-editing.png"
wait "$KEYS"
check "renamed in place, extension kept" '[[ -e $DESK/f.txt && ! -e $DESK/e.txt ]]'
check "a file appearing meanwhile is left alone" '[[ -e $DESK/aa.txt ]]'
# Esc cancels.
$TI move "$X" "$Y" click right sleep 500
item "$X" "$Y" 2
keys type zzz sleep 100 key Escape sleep 500
check "Esc keeps the name" '[[ -e $DESK/f.txt && ! -e $DESK/zzz.txt ]]'
# A taken name: refused, reported.
$TI move "$X" "$Y" click right sleep 500
item "$X" "$Y" 2
keys type g sleep 100 key Return sleep 600
shot "$D/files-8-taken.png"
check "a taken name is refused" '[[ -e $DESK/f.txt && -e $DESK/g.txt ]]'
check "and reported" 'grep -q "f.txt: File exists" "$LOG"'

grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
grep -E 'desktop:' "$LOG" | tail -15 >>"$RESULT"
