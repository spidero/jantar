#!/usr/bin/env bash
# Text selected with the mouse in amber's viewer (F3) and copied to the clipboard: a word,
# a line longer than the window, a piece dragged over, past the edge (the text scrolls),
# everything; one of two files compared. Works only in a scratch folder.
#
#   tools/scenarios/amber-viewer.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-viewer-*.png
# next to it; exit status 1 on a failure. Needs wl-paste (wl-clipboard).
set -uo pipefail
if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v wl-paste >/dev/null || { echo "wl-paste is missing: sudo apt install wl-clipboard" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-viewer.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/cache" "$SCRATCH/home/Teksty"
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
sidebar = false
confirm_quit = false
[amber.keys]
compare_files = "Ctrl+Shift+C"
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    H=$SCRATCH/home
    {
        printf 'Zażółć gęślą jaźń\n\twcięty tabulatorem\n'
        head -c 700 /dev/zero | tr '\0' x
        printf '\n'
        seq -f 'wiersz %g' 4 200
    } >"$H/Teksty/a1.txt"
    sed -e 's/^wiersz 6$/inny/' "$H/Teksty/a1.txt" >"$H/Teksty/a2.txt"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        HOME=$SCRATCH/home JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-viewer.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
AL=$D/amber-viewer.log
FILE=$H/Teksty/a1.txt
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
clip() { timeout 3 wl-paste -n 2>/dev/null; }

: >"$AL"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
"$REL/jantar-amber" "$H/Teksty" "$H/Teksty" >>"$AL" 2>&1 &
A=$!
sleep 2
# Over the whole output, so that places in it are known.
keys key super+Up sleep 500 key Home key Down key F3 sleep 500
shot "$D/amber-viewer-1-open.png"

X=30                          # a little right of where lines start
Y=${VIEW_Y:-65}               # the middle of the first line
LH=${VIEW_LH:-17}
line() { echo $((Y + ($1 - 1) * LH)); }

# Every step is one call: a virtual keyboard goes away with its program.
keys move $X "$(line 1)" click left sleep 80 click left sleep 200 key ctrl+c sleep 400
check "two clicks: a word" '[[ $(clip) == "Zażółć" ]]'
sleep 0.5
keys move 300 "$(line 3)" click left sleep 80 click left sleep 80 click left sleep 200 key ctrl+c sleep 400
check "three clicks: a line, whole though cut on screen" '[[ $(clip) == "$(sed -n 3p "$FILE")" ]]'
sleep 0.5
keys move 900 "$(line 2)" press left sleep 50 move 400 "$(line 1)" sleep 50 move 4 "$(line 1)" sleep 100 \
    release left sleep 200 key ctrl+c sleep 400
shot "$D/amber-viewer-2-dragged.png"
check "dragged over two lines, the tab kept" '[[ $(clip) == "$(sed -n 1,2p "$FILE")" ]]'

# Held at the bottom edge: scrolled, so more is selected than fits in the window.
keys move 12 "$(line 1)" press left sleep 50 move 200 400 sleep 50 move 200 719 sleep 1500 release left \
    sleep 200 key ctrl+c sleep 400
shot "$D/amber-viewer-3-scrolled.png"
N=$(clip | wc -l)
echo "INFO lines selected past the edge: $N" >>"$RESULT"
check "the text scrolls while it is selected" '((N > 45)) && [[ $(clip | head -1) == "Zażółć gęślą jaźń" ]]'

keys key ctrl+a sleep 100 key ctrl+c sleep 400
check "everything" 'cmp -s <(clip) <(head -c -1 "$FILE")'
clip >/dev/null
keys key Escape sleep 300

# Two files compared: the right one.
keys key Home key Down key Insert key Insert sleep 200 key ctrl+shift+c sleep 900 \
    move 900 "$(line 4)" click left sleep 80 click left sleep 80 click left sleep 200 key ctrl+c sleep 400
shot "$D/amber-viewer-4-compared.png"
echo "INFO from the right one: $(clip | head -c 60)" >>"$RESULT"
check "a line of the right file" '[[ $(clip) == "inny" ]]'
keys key Escape sleep 200 key ctrl+q sleep 500
check "no panic" '! grep -qi "panicked" "$AL"'
