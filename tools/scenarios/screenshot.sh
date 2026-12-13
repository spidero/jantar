#!/usr/bin/env bash
# Screenshots in headless labwc (the real grim, stand-ins for wl-copy and xdg-open):
# "screenshot" saves the whole screen to $XDG_PICTURES_DIR/Screenshots and copies it,
# with a notification whose click opens it; "screenshot-area" freezes the screen and opens the
# editor: a drag picks an area (its handles change it), a click a monitor, Enter saves and copies,
# Ctrl+C copies, Ctrl+S saves, B pixelates, Esc cancels.
#
#   tools/scenarios/screenshot.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-screenshot.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin" \
        "$SCRATCH/pics"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\nXDG_PICTURES_DIR="%s/pics"\n' "$SCRATCH" "$SCRATCH" \
        >"$SCRATCH/config/user-dirs.dirs"
    printf '#!/bin/sh\ncat >"%s/clip.png"\n' "$SCRATCH" >"$SCRATCH/bin/wl-copy"
    printf '#!/bin/sh\necho "$@" >>"%s/opened"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/wl-copy" "$SCRATCH/bin/xdg-open"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 XDG_PICTURES_DIR=$SCRATCH/pics \
        PATH="$SCRATCH/bin:$PATH" SHOTS=$SCRATCH/pics/Screenshots CLIP=$SCRATCH/clip.png OPENED=$SCRATCH/opened
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/screenshot.sh"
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
msg() { "$BIN" msg "$1" 2>&1; }
count() { find "$SHOTS" -name '*.png' 2>/dev/null | wc -l; }
size() { python3 -c 'import struct,sys; d=open(sys.argv[1],"rb").read(24); print(*struct.unpack(">II", d[16:24]))' "$1"; }
newest() { ls -t "$SHOTS"/*.png 2>/dev/null | head -1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
r=$(msg screenshot)
sleep 1.5
check "screenshot answers ok ($r)" "[[ '$r' == ok ]]"
check "a picture is saved ($(count))" "[[ $(count) == 1 ]]"
f=$(newest)
check "of the whole screen ($(size "$f"))" "[[ '$(size "$f")' == '1280 720' ]]"
check "it is on the clipboard" "cmp -s '$f' '$CLIP'"
check "the notification says so" "grep -q 'screenshot saved: .*clipboard: true' '$LOG'"
shot "$D/screenshot-note.png"
# A click on the note (top right) opens the picture.
$TI move 1100 60 sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
check "a click on the note opens it ($(cat "$OPENED" 2>/dev/null))" "grep -qF '$f' '$OPENED'"

# The editor: Shift+Print freezes the screen; a drag picks an area and leaves it open (with
# its toolbars); Enter saves and copies.
r=$(msg screenshot-area)
sleep 0.8
check "screenshot-area answers ok ($r)" "[[ '$r' == ok ]]"
check "the monitor is frozen first" "grep -q 'screenshot: freezing 1 monitor' '$LOG'"
check "the editor is up" "grep -q 'choosing an area on 1 monitor' '$LOG'"
$TI move 300 200 sleep 300 press left sleep 200 move 500 300 sleep 200 move 700 450 sleep 1500 \
    release left sleep 300 >>"$D/ti.log" 2>&1 &
TP=$!
sleep 1.6
shot "$D/screenshot-select.png"
wait $TP
check "releasing the drag takes nothing yet ($(count))" "[[ $(count) == 1 ]]"
shot "$D/screenshot-editor.png"
# A tooltip names the tool and its key.
$TI move 284 474 sleep 500 >>"$D/ti.log" 2>&1
shot "$D/screenshot-tip-pencil.png"
$TI move 644 474 sleep 500 >>"$D/ti.log" 2>&1
shot "$D/screenshot-tip-blur.png"
# The east handle (700,325) dragged to 800: the area grows to 500 wide.
$TI move 700 325 sleep 300 press left sleep 200 move 760 325 sleep 200 move 800 325 sleep 300 \
    release left sleep 300 key Return sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
check "Enter saves the area ($(count))" "[[ $(count) == 2 ]]"
f=$(newest)
check "with the resized size ($(size "$f"))" "[[ '$(size "$f")' == '500 250' ]]"
check "and copies it" "cmp -s '$f' '$CLIP'"

# A click without a drag: the monitor, as a selection; Enter takes it.
msg screenshot-area >/dev/null
sleep 0.8
$TI move 640 360 sleep 300 click left sleep 400 key Return sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
f=$(newest)
check "a click selects the monitor ($(count), $(size "$f"))" "[[ $(count) == 3 && '$(size "$f")' == '1280 720' ]]"

# Ctrl+C only copies: no new file.
rm -f "$CLIP"
msg screenshot-area >/dev/null
sleep 0.8
$TI move 200 150 sleep 300 press left sleep 200 move 420 260 sleep 300 release left sleep 300 \
    key ctrl+c sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
check "Ctrl+C copies without saving ($(count))" "[[ $(count) == 3 && -s '$CLIP' ]]"
check "Ctrl+C's picture is the area ($(size "$CLIP"))" "[[ '$(size "$CLIP")' == '220 110' ]]"

# Ctrl+S only saves: a new file, the clipboard as it was.
before=$(stat -c %Y "$CLIP")
msg screenshot-area >/dev/null
sleep 0.8
$TI move 200 150 sleep 300 press left sleep 200 move 420 260 sleep 300 release left sleep 300 \
    key ctrl+s sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
f=$(newest)
check "Ctrl+S saves without copying ($(count))" "[[ $(count) == 4 ]] && grep -q 'screenshot saved: .*clipboard: false' '$LOG'"

# Mark-up: the pixelate tool (B) over the area, then Enter. The picture is still the area's size.
msg screenshot-area >/dev/null
sleep 0.8
$TI move 200 150 sleep 300 press left sleep 200 move 420 260 sleep 300 release left sleep 300 \
    key b sleep 200 move 230 170 press left sleep 200 move 380 240 sleep 200 release left sleep 300 \
    key Return sleep 300 >>"$D/ti.log" 2>&1
sleep 1.5
f=$(newest)
check "a marked-up picture is saved ($(count), $(size "$f"))" "[[ $(count) == 5 && '$(size "$f")' == '220 110' ]]"

# Esc cancels.
msg screenshot-area >/dev/null
sleep 0.8
$TI key Shift_L sleep 400 key Escape sleep 400 >>"$D/ti.log" 2>&1
sleep 1
check "Esc cancels ($(count))" "[[ $(count) == 5 ]] && grep -q 'screenshot: cancelled' '$LOG'"

# [screenshot] editor = "none": no toolbars, releasing the drag saves and copies at once.
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
printf '\n[screenshot]\neditor = "none"\n' >>"$CONF"
sleep 1
rm -f "$CLIP"
msg screenshot-area >/dev/null
sleep 0.8
$TI move 100 100 sleep 300 press left sleep 200 move 200 160 sleep 200 move 300 180 sleep 1200 \
    release left sleep 300 >>"$D/ti.log" 2>&1 &
TP=$!
sleep 1.4
shot "$D/screenshot-simple.png"
wait $TP
sleep 1.5
f=$(newest)
check "editor = none: the drag is taken at once ($(count), $(size "$f"))" \
    "[[ $(count) == 6 && '$(size "$f")' == '200 80' ]] && cmp -s '$f' '$CLIP'"

# editor = "command": Shift+Print starts that program instead (here one that leaves a mark).
printf '#!/bin/sh\necho "$@" >"%s"\n' "$D/other-editor" >"$D/other-editor.sh"
chmod +x "$D/other-editor.sh"
sed -i 's/^editor = "none"$/editor = "command"/' "$CONF"
printf 'command = "%s gui --flag"\n' "$D/other-editor.sh" >>"$CONF"
sleep 1
msg screenshot-area >/dev/null
sleep 1
check "editor = command: the program starts ($(cat "$D/other-editor" 2>/dev/null))" \
    "[[ '$(cat "$D/other-editor" 2>/dev/null)' == 'gui --flag' ]]"
check "and the editor does not ($(grep -c 'choosing an area' "$LOG"))" \
    "[[ $(grep -c 'choosing an area' "$LOG") == 7 ]]"
check "no panics" "! grep -q panicked '$LOG'"
