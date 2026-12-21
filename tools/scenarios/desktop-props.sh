#!/usr/bin/env bash
# A desktop file's properties in headless labwc: "Properties" from its menu opens
# jantar-settings --file, which shows the file and the programs that open its type; one
# picked and set as the default lands in mimeapps.list, and "Open" starts it with the file.
#
#   tools/scenarios/desktop-props.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-desktop-props.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/home/Desktop" "$SCRATCH/data/applications" \
        "$SCRATCH/state" "$SCRATCH/cache" "$SCRATCH/sys" "$SCRATCH/bin"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[term]\nautostart = false\n' \
        >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/home/Desktop"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf 'some notes\n' >"$SCRATCH/home/Desktop/notes.txt"
    # Only the system's MIME types and icons, not its programs: the list is the test's own.
    ln -s /usr/share/mime "$SCRATCH/sys/mime"
    ln -s /usr/share/icons "$SCRATCH/sys/icons"
    for n in alpha beta; do
        printf '#!/bin/sh\necho "$@" >"%s/opened-%s"\n' "$SCRATCH" "$n" >"$SCRATCH/bin/$n"
        chmod +x "$SCRATCH/bin/$n"
        printf '[Desktop Entry]\nType=Application\nName=%s Editor\nExec=%s %%f\nMimeType=text/plain;\n' \
            "${n^}" "$SCRATCH/bin/$n" >"$SCRATCH/data/applications/$n.desktop"
    done
    printf '[Default Applications]\ntext/plain=alpha.desktop\n' >"$SCRATCH/config/mimeapps.list"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-settings \
            -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/sys \
        XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug \
        LANG=C.UTF-8 LC_ALL= LC_MESSAGES= SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/desktop-props.sh"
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
# Cells are 96x100 from (8, 8); x y of the middle of an icon in cell c r.
ix() { echo $((8 + $1 * 96 + 48)); }
iy() { echo $((8 + $1 * 100 + 30)); }
# Menu items are 30 px apart, the first 14 px below and 40 px right of the click.
item() { $TI move $(($1 + 40)) $(($2 + 14 + 30 * ($3 - 1))) sleep 100 click left sleep 600; }
props() { pgrep -f -- "jantar-settings --file" >/dev/null; }

$TI move 600 400 sleep 300
# Computer (0,0), Trash (0,1), notes.txt (0,2).
X=$(ix 0); Y=$(iy 2)
$TI move "$X" "$Y" click right sleep 500
shot "$D/props-1-menu.png"
# Open, Rename…, Move to the trash…, Properties.
item "$X" "$Y" 4
sleep 1.5
check "Properties opens the file's window" props
shot "$D/props-2-window.png"
# The program list (the window is centred: 540×560 at 370,47 with its title).
$TI move 573 437 click left sleep 600
shot "$D/props-3-list.png"
# It opens upwards: Beta Editor is the line just above the field.
$TI move 573 406 click left sleep 500
$TI move 828 437 click left sleep 800
shot "$D/props-4-default.png"
check "the picked program becomes the default" \
    'grep -q "^text/plain=beta.desktop" "$SCRATCH/config/mimeapps.list"'
check "only for the file's type" '[[ $(grep -c "=" "$SCRATCH/config/mimeapps.list") -eq 1 ]]'
$TI move 788 598 click left sleep 1200
check "Open starts it with the file" 'grep -q "/Desktop/notes.txt" "$SCRATCH/opened-beta" 2>/dev/null'
check "and the window closes" '! props'
[[ -e $SCRATCH/opened-alpha ]] && fail "the old default was started"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
