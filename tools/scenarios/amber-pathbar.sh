#!/usr/bin/env bash
# amber's path line and the line between the panels: the line dragged with the mouse
# (kept in the session file), a click on the path line to type a folder with the folders
# offered under it (Tab completes, Down picks, Enter goes), a file's path showing its
# folder with the file under the cursor, a folder that is not there said under the line;
# the keys help (F1) and Alt+A for the permissions; a folder of the path line clicked;
# the folders gone to from the line offered first when it is typed in again.
# Works only in a scratch home.
#
#   tools/scenarios/amber-pathbar.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-path-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-path.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    H=$SCRATCH/home
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$H/Dokumenty/Faktury" "$H/Dokumenty/Umowy" "$H/Dokumenty/Fotografie" "$H/Dom" \
        "$H/Obrazy" "$H/Muzyka" "$H/.ukryty" "$SCRATCH/kopie"
    printf 'x\n' >"$H/Dokumenty/Umowy/najem.odt"
    printf 'x\n' >"$H/Dokumenty/Umowy/praca.odt"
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
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$H \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-pathbar.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
STATE=$XDG_STATE_HOME/jantar/amber-tabs
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
ptr() { $TI "$@" >>"$D/ti.log" 2>&1; }

ptr move 5 5 sleep 300 # warm up the virtual pointer
(cd "$H" && exec "$REL/jantar-amber" "$H" "$SCRATCH/kopie") >>"$D/amber.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'
shot "$D/amber-path-1-start.png"

# The line between the panels (the window is 150..1130 wide: it is in the middle),
# dragged to the right.
ptr move 640 400 sleep 200 press left sleep 100 move 700 400 sleep 100 move 820 400 sleep 200 \
    release left sleep 300
sleep 0.3
shot "$D/amber-path-2-split.png"

# A click on the left path line: the folder to type in. Ctrl+U clears it, "~/Dok" offers
# Dokumenty, Tab completes it, "F" offers Faktury and Fotografie.
ptr move 300 "85" click left sleep 300
keys key ctrl+u type "~/Dok" sleep 300 &
K=$!
sleep 1.2
shot "$D/amber-path-3-typed.png"
wait $K
keys key Tab sleep 200 type "F" sleep 400 &
K=$!
sleep 1.2
shot "$D/amber-path-4-offered.png"
wait $K
# Down picks the first (Faktury), Enter goes there.
keys key Down key Return sleep 500

# Ctrl+L on the right panel: the whole line selected, a file's path replaces it: its
# folder is shown with the file under the cursor.
keys key Tab key ctrl+g type "~/Dokumenty/Umowy/praca.odt" key Return sleep 500
sleep 0.3
shot "$D/amber-path-5-file.png"

# A folder that is not there: said under the line, Escape leaves it as it was.
keys key ctrl+g type "/nie/ma/takiego" key Return sleep 400 &
K=$!
sleep 1.3
shot "$D/amber-path-6-bad.png"
wait $K
keys key Escape sleep 200

# The keys help names the mouse on the path and the line; Alt+A changes permissions.
keys key F1 sleep 500 &
K=$!
sleep 1
shot "$D/amber-path-7-help.png"
wait $K
keys key Escape sleep 200 key alt+a sleep 500 &
K=$!
sleep 1.2
shot "$D/amber-path-8-perms.png"
wait $K
keys key Escape sleep 200

# The folders of the path line are links: "Dokumenty" in the left one (now
# ~/Dokumenty/Faktury) underlined under the pointer, a click goes there.
ptr move 205 85 sleep 400
sleep 0.2
shot "$D/amber-path-9-crumb.png"
ptr click left sleep 400
check "a folder of the path line goes there" \
    'grep -q "path line: $H/Dokumenty (from $H/Dokumenty/Faktury)" "$D/amber.log"'

# The folders gone to from the line (Umowy, then Faktury) offered at once by Ctrl+L,
# and first among what matches the text typed; kept in their own file.
keys key ctrl+g sleep 400 &
K=$!
sleep 1
shot "$D/amber-path-10-recent.png"
wait $K
keys key ctrl+u type "~/Dokumenty/F" sleep 400 &
K=$!
sleep 1.2
shot "$D/amber-path-11-recent-typed.png"
wait $K
keys key Escape sleep 200
check "the folders gone to are kept, the latest first" \
    '[[ $(cat "$XDG_STATE_HOME/jantar/amber-paths" 2>/dev/null) == "$H/Dokumenty/Umowy"$'"'"'\n'"'"'"$H/Dokumenty/Faktury" ]]'

# Ctrl+Q quits; the session file keeps the folders and where the line was.
keys key ctrl+q sleep 800
sleep 0.5
check "amber quit" '! kill -0 $A 2>/dev/null'
cp "$STATE" "$D/amber-path-state.txt" 2>/dev/null
check "left panel in the folder clicked on the path line" 'grep -qx "L\* $H/Dokumenty" "$STATE"'
check "a file's path shows its folder" 'grep -qx "R\* $H/Dokumenty/Umowy" "$STATE"'
check "the dragged line is kept" 'awk "/^split /{exit !(\$2 > 0.6 && \$2 < 0.7)}" "$STATE" && grep -q "^split " "$STATE"'
