#!/usr/bin/env bash
# amber's columns: the line before a column's head, dragged, makes the column wider or
# narrower and keeps its width in [amber.widths]; a double click on the line gives it its
# usual width again; View > Columns… hides the Size column ([amber] size_column). Works
# only in a scratch folder.
#
#   tools/scenarios/amber-columns.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots
# amber-columns-*.png next to it; exit status 1 on a failure.
set -uo pipefail
if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-columns.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Dokumenty" "$SCRATCH/home/Kopie"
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
    printf 'hello\n' >"$H/a.txt"
    head -c 123456 /dev/zero >"$H/duży plik o długiej nazwie.bin"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/none JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        HOME=$SCRATCH/home JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-columns.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
CONF=$SCRATCH/config/jantar/jantar.toml
AL=$D/amber-columns.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
ti() { $TI "$@" >>"$D/ti.log" 2>&1; }
widths() { sed -n '/^\[amber.widths\]/,/^\[/p' "$CONF"; }

: >"$AL"
ti move 5 5 sleep 300 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Kopie" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'
shot "$D/amber-columns-1.png"

# The left panel's heads (y 112): the line before Modified at x 509, before Size at 433.
ti move 509 112 sleep 200 press left sleep 200 move 490 112 sleep 100 move 459 112 sleep 300 \
    release left sleep 800
check "a dragged line keeps the column's width" 'widths | grep -qE "^date = (1[6-9]|[2-5][0-9])$"'
check "the drag does not sort" '! grep -q "sorted by" "$AL"'
shot "$D/amber-columns-2-date-wider.png"

# A double click on the line (where it is now) gives the column its usual width.
ti move 459 112 sleep 200 click left sleep 80 click left sleep 800
check "a double click forgets the width" '! widths | grep -q "^date ="'
shot "$D/amber-columns-3-usual.png"

# Size narrower: its line dragged to the right.
ti move 433 112 sleep 200 press left sleep 200 move 450 112 sleep 100 move 463 112 sleep 300 \
    release left sleep 800
check "a column made narrower keeps its width" 'widths | grep -q "^size = [3-6]$"'
shot "$D/amber-columns-4-size-narrow.png"

# View > Columns…: the first line is Size; Space hides it.
keys key F9 sleep 200 key Right key Right key Right sleep 200 \
    key Down key Down key Down key Down key Down key Down key Down key Down key Down key Down sleep 200 key Return sleep 600
shot "$D/amber-columns-5-dialog.png"
keys key space sleep 300 key Return sleep 1000
check "View > Columns hides Size" 'grep -q "^size_column = false" "$CONF"'
check "and keeps Modified" 'grep -q "^date_column = true" "$CONF"'
shot "$D/amber-columns-6-no-size.png"
check "amber still runs" 'kill -0 $A 2>/dev/null'
kill $A 2>/dev/null
