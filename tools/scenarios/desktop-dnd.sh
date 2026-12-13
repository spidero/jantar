#!/usr/bin/env bash
# Files dragged from another program (a test window of jantar-testinput) onto the desktop
# in headless labwc: onto empty space (moved into the Desktop folder, its icon where it
# was let go), onto a folder icon (moved into it; names with spaces and Polish letters),
# onto the trash (a question first), from another file system (copied, the original
# stays), from a program that offers only copying, and a web address (refused). Then
# the other way: a desktop icon dragged into a window (the program gets the file, the
# icon waits in its cell), let go where nothing takes it (back) and moved on the desktop.
#
#   tools/scenarios/desktop-dnd.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktop-dnd.XXXXXX")
    # Another file system than the scratch directory, for the copy across disks.
    OTHER=$(mktemp -d /dev/shm/jantar-dnd.XXXXXX)
    trap 'rm -rf "$SCRATCH" "$OTHER"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/home/Desktop/Archiwum" "$SCRATCH/home/Docs/Zdjęcia 1" \
        "$SCRATCH/home/Docs/a" "$SCRATCH/home/Docs/b" \
        "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/cache"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n' >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/home/Desktop"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    touch "$SCRATCH/home/Docs/"{x,y,z,k}.txt "$SCRATCH/home/Docs/Zdjęcia 1/a.jpg" "$OTHER/daleki.txt" \
        "$SCRATCH/home/Docs/"{a,b}/d.txt
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=C.UTF-8 LC_ALL= LC_MESSAGES= SCRATCH OTHER
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 \
        --script "$ROOT/tools/scenarios/desktop-dnd.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
DESK=$SCRATCH/home/Desktop
DOCS=$SCRATCH/home/Docs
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
# Drag from the test window (centred: 640 360) to x y. The window is started first, with
# its URIs; its output goes to $D/dnd-N.out.
N=0
drag_in() { # x y [move|copy|both] URI...
    local x=$1 y=$2
    shift 2
    N=$((N + 1))
    "$REL/jantar-testinput" window source "$@" >"$D/dnd-$N.out" 2>>"$D/ti.log" &
    local win=$!
    sleep 0.8
    $TI move 640 360 sleep 100 press left sleep 200 move 600 360 sleep 100 move "$x" "$y" sleep 200 \
        move $((x + 1)) "$y" sleep 200 release left sleep 900
    kill "$win" 2>/dev/null
    wait "$win" 2>/dev/null
}
out() { cat "$D/dnd-$N.out" 2>/dev/null; }

$TI move 600 400 sleep 300
# Computer (0,0), Trash (0,1), Archiwum (0,2).

# 1. x.txt onto empty space at cell (3,2): moved there, its icon in that cell.
drag_in "$(ix 3)" "$(iy 2)" "file://$DOCS/x.txt"
sleep 0.5
shot "$D/dnd-1-desktop.png"
check "moved into the Desktop folder" '[[ -e $DESK/x.txt && ! -e $DOCS/x.txt ]]'
check "the program was told: move" '[[ $(out) == *"FINISHED move"* ]]'
check "its icon where it was let go" 'grep -qP "^3\t2\tx.txt$" "$(state)"'

# 2. y.txt and a folder with a space and a Polish letter onto Archiwum (0,2).
drag_in "$(ix 0)" "$(iy 2)" "file://$DOCS/y.txt" "file://$DOCS/Zdj%C4%99cia%201"
check "two items dropped on a folder" \
    '[[ -e $DESK/Archiwum/y.txt && -e "$DESK/Archiwum/Zdjęcia 1/a.jpg" && ! -e "$DOCS/Zdjęcia 1" ]]'

# 3. z.txt onto the trash: a question first, the button moves it.
drag_in "$(ix 0)" "$(iy 1)" "file://$DOCS/z.txt"
shot "$D/dnd-3-trash-question.png"
check "the trash asks first" '[[ -e $DOCS/z.txt ]] && grep -q "dropped on the trash, asking" "$LOG"'
$TI move "${TRASH_X:-1230}" "${TRASH_Y:-98}" sleep 200 click left sleep 800
check "then it goes to the trash" '[[ ! -e $DOCS/z.txt && -e $TRASH/files/z.txt ]]'

# 4. From another file system: copied, the original stays.
drag_in "$(ix 4)" "$(iy 0)" "file://$OTHER/daleki.txt"
sleep 0.5
check "copied from another file system" '[[ -e $DESK/daleki.txt && -e $OTHER/daleki.txt ]]'
check "the program was told: copy" '[[ $(out) == *"FINISHED copy"* ]]'

# 5. A program that only copies, a name taken: copied as "k (2).txt"... first k.txt itself.
cp "$DOCS/k.txt" "$DESK/k.txt"
sleep 0.5
drag_in "$(ix 5)" "$(iy 0)" copy "file://$DOCS/k.txt"
sleep 0.5
check "only copying offered: copied under a free name" '[[ -e "$DESK/k (2).txt" && -e $DOCS/k.txt ]]'

# 5b. Two files of one name from two folders: the second gets a free name.
drag_in "$(ix 7)" "$(iy 0)" "file://$DOCS/a/d.txt" "file://$DOCS/b/d.txt"
check "two files of one name both arrive" '[[ -e $DESK/d.txt && -e "$DESK/d (2).txt" && ! -e $DOCS/b/d.txt ]]'

# 6. A web address is not taken.
before=$(ls "$DESK" | wc -l)
drag_in "$(ix 6)" "$(iy 0)" "https://example.com/obraz.png"
check "a web address is refused" '[[ $(out) == *CANCELLED* && $(ls "$DESK" | wc -l) == "$before" ]]'

# 7. Desktop -> program: x.txt (3,2) into a window that takes files; a picture of the icon
# follows the pointer over the window.
"$REL/jantar-testinput" window target >"$D/dnd-target.out" 2>>"$D/ti.log" &
win=$!
sleep 0.8
$TI move "$(ix 3)" "$(iy 2)" press left sleep 100 move $(($(ix 3) + 20)) "$(iy 2)" sleep 100 \
    move 600 380 sleep 200 move 620 380 sleep 1500 release left sleep 800 &
ti=$!
sleep 1.4
shot "$D/dnd-7-out.png"
wait "$ti"
sleep 0.3
kill "$win" 2>/dev/null
wait "$win" 2>/dev/null
check "the program got the file" "grep -qx 'DROPPED move file://$DESK/x.txt' '$D/dnd-target.out'"
check "the icon waits in its cell" '[[ -e $DESK/x.txt ]] && grep -qP "^3\t2\tx.txt$" "$(state)"'

# 8. Let go over the panel (takes nothing): back in its cell.
$TI move "$(ix 3)" "$(iy 2)" press left sleep 100 move $(($(ix 3) + 20)) "$(iy 2)" sleep 100 \
    move 700 700 sleep 200 move 701 700 sleep 200 release left sleep 600
check "let go where nothing takes it: back" '[[ -e $DESK/x.txt ]] && grep -qP "^3\t2\tx.txt$" "$(state)"'

# 9. On the desktop it still moves to the cell it is let go in.
$TI move "$(ix 3)" "$(iy 2)" press left sleep 100 move $(($(ix 3) + 20)) "$(iy 2)" sleep 100 \
    move "$(ix 6)" "$(iy 3)" sleep 200 move $(($(ix 6) + 1)) "$(iy 3)" sleep 200 release left sleep 600
check "moved on the desktop" 'grep -qP "^6\t3\tx.txt$" "$(state)"'

shot "$D/dnd-9-end.png"
grep -i 'panic' "$LOG" && fail "no panic" || pass "no panic"
