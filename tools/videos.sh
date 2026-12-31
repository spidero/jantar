#!/usr/bin/env bash
# Short films of Jantar's functions for the website and posts, recorded in the demo of
# tools/screenshots.sh (headless labwc, no personal files): one .mp4 for each clip, 1920x1080.
#
#   tools/videos.sh OUT [CLIP...]      clips: menu tiles settings amber term saver shot (default: all)
#
# DEMO_LANG=pl_PL.UTF-8 films in Polish, WALLPAPER=FILE as for tools/screenshots.sh. Needs wf-recorder, wlr-randr and built release
# binaries; the rest as tools/screenshots.sh.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
    [[ $# -ge 1 ]] || { sed -n '2,10p' "$0"; exit 2; }
    command -v wf-recorder >/dev/null || { echo "needs wf-recorder" >&2; exit 2; }
    mkdir -p "$1"
    VIDEO_OUT=$(realpath "$1")
    shift
    export VIDEO_OUT CLIPS="${*:-menu tiles settings amber term saver shot}" DEMO_SCRIPT="$ROOT/tools/videos.sh"
    exec "$ROOT/tools/screenshots.sh" --no-build ${WALLPAPER:+"$WALLPAPER"}
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
export LC_ALL=${DEMO_LANG:-en_US.UTF-8}
wlr-randr --output HEADLESS-1 --custom-mode 1920x1080 --scale 1.5
sleep 1.5

# Input is gathered in ACT and sent by one program, so that the pointer and the keyboard stay.
ACT=() MX=640 MY=400
act() { ACT+=("$@"); }
pause() { act sleep "$1"; }
go() { "$REL/jantar-testinput" extent 1280 720 "${ACT[@]}" >>"$D/ti.log" 2>&1; ACT=(); }
# Move to X Y as a hand does: slowly, fast, slowly.
glide() {
    local x y n=${3:-32}
    while read -r x y; do act move "$x" "$y" sleep 14; done < <(
        awk -v a="$MX" -v b="$MY" -v c="$1" -v d="$2" -v n="$n" \
            'BEGIN { for (i = 1; i <= n; i++) { t = i / n; t = t * t * (3 - 2 * t); printf "%d %d\n", a + (c - a) * t, b + (d - b) * t } }')
    MX=$1 MY=$2
}
tap() { glide "$1" "$2" "${3:-32}"; pause 160; act click left; pause "${4:-600}"; }
typed() { local i; for ((i = 0; i < ${#1}; i++)); do act type "${1:i:1}" sleep 85; done; }
keys() { local k; for k in "$@"; do act key "$k" sleep 260; done; }
rec() {
    wf-recorder -y -D -r 30 -c libx264 -p preset=ultrafast -p crf=12 -x yuv420p -f "$VIDEO_OUT/$1.mp4" >>"$D/rec.log" 2>&1 &
    REC=$!
    sleep 1
}
cut_() { kill -INT "$REC"; wait "$REC"; REC=; }
widget_x() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep "^$1:" | awk -F'[:,]' '{print 32 + $2 + int($4 / 2)}'
}
end() { kill "$1" 2>/dev/null; wait "$1" 2>/dev/null; sleep 0.5; }
# The demo's home as /home/demo, so that no temporary path shows.
amber() { DEMO_HOME=1 demo-sandbox "$REL/jantar-amber" "${@/#$HOME_DEMO//home/demo}" >>"$D/amber.log" 2>&1 & AP=$!; }
end_amber() { end "$AP"; pkill -f -- "jantar-amber /home/demo/" 2>/dev/null; sleep 0.4; }
PRINTS="$HOME_DEMO/Pictures/Photos to print" DOCS="$HOME_DEMO/Documents" FIND=photo
[[ ${DEMO_LANG:-} != pl* ]] || PRINTS="$HOME_DEMO/Obrazy/Zdjęcia do druku" DOCS="$HOME_DEMO/Dokumenty" FIND=zdj

clip_menu() {
    amber "$PRINTS" "$HOME_DEMO"; sleep 2
    act move 640 400 key Shift_L sleep 500; go
    rec menu
    tap "$(widget_x launcher)" 700 40 900
    typed '12*7'; pause 1500
    keys BackSpace BackSpace BackSpace BackSpace
    typed "$FIND"; pause 2600
    keys Escape Escape; pause 500; go
    cut_; end_amber
}
# A row of the desktop's menu opened at Y.
row() { echo $(($1 + 4 + 28 * $2 + 14)); }
# Close the settings of this demo (the shell started them), not the user's own.
end_settings() {
    local p
    for p in $(pgrep -x jantar-settings); do
        tr '\0' '\n' <"/proc/$p/environ" 2>/dev/null | grep -qxF "XDG_CONFIG_HOME=$XDG_CONFIG_HOME" && kill "$p"
    done
    sleep 0.5
}
# "Add a tile…" on the desktop, the weather switched on, its tile dragged to its place.
clip_tiles() {
    act move 640 420 key Shift_L sleep 400; go
    rec tiles
    glide 760 300; pause 200; act click right; pause 700
    tap 800 "$(row 300 1)" 14 2200
    glide 700 520
    local i; for i in 1 2 3 4 5 6 7 8 9; do act scroll 1 sleep 110; done; pause 500
    tap 680 579 18 1500            # Weather, "On the desktop"
    tap 980 30 28 1200             # the window closed: the tile is there
    glide 1165 87; act press left; pause 150; glide 1135 400 40; act release left; pause 300
    glide 900 560 24; pause 700    # and dragged to its place
    go; cut_; end_settings
}
# The settings: pages, then the look, which changes at once.
clip_settings() {
    act move 640 420 key Shift_L sleep 400; go
    rec settings
    glide 760 300; pause 200; act click right; pause 700
    tap 800 "$(row 300 2)" 14 1800
    tap 345 124 24 1300            # Appearance
    tap 660 210 24 1500            # the schemes: Jantar, Dark
    tap 790 210 18 1500
    tap 752 296 18 1100            # the accent color: violet, orange
    tap 668 296 18 1300
    tap 530 210 20 1300            # Light again
    tap 345 159 20 1700            # Panel
    tap 345 360 20 1700            # Power
    go; cut_; end_settings
}
clip_amber() {
    amber "$PRINTS" "$DOCS"; sleep 2
    act move 900 640 key Shift_L sleep 500; MX=900 MY=640; go
    rec amber
    pause 500; keys Down; act key ctrl+shift+q; pause 1400          # quick view
    keys Down; pause 900; keys Down; pause 900; keys Down; pause 900
    act key ctrl+shift+q; pause 700
    keys Insert Insert; pause 500; keys F5; pause 1100; keys Return; pause 1500; go
    cut_; end_amber
}
# Shift+Print: an area, an arrow, a text and a blurred part, saved.
clip_shot() {
    amber "$PRINTS" "$DOCS"; sleep 2
    act move 1262 640 key Shift_L sleep 400; MX=1262 MY=640; go
    rec shot
    "$BIN" msg screenshot-area >>"$D/msg.log" 2>&1; sleep 0.8
    glide 160 60; act press left; glide 1120 610 40; act release left; pause 700
    act key a sleep 300; glide 640 420; act press left; glide 480 200; act release left; pause 600
    act key Return; pause 2600; go
    cut_; end_amber
}
clip_term() {
    rec term
    act key Shift_L sleep 300 key F12 sleep 900; typed 'jantar-shell --version'; keys Return; pause 900
    keys ctrl+shift+t; pause 500; typed 'cal -3'; keys Return; pause 1700
    keys F12; pause 900; go
    cut_
}
clip_saver() {
    printf '[screensaver]\nanimation = "aquarium"\n' >>"$TOML"; sleep 1.5
    rec saver
    "$BIN" msg screensaver >>"$D/msg.log" 2>&1; sleep 9
    cut_
    act move 640 300 sleep 200 move 660 320 sleep 600; go
}
for c in $CLIPS; do "clip_$c"; echo "PASS $c" >>"$RESULT"; done
