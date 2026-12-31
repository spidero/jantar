#!/usr/bin/env bash
# Short films of Jantar's functions for the website and posts, recorded in the demo of
# tools/screenshots.sh (headless labwc, no personal files): one .mp4 for each clip, 1920x1080.
#
#   tools/videos.sh OUT [CLIP...]      clips: menu look amber shot term saver (default: all)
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
    export VIDEO_OUT CLIPS="${*:-menu look amber shot term saver}" DEMO_SCRIPT="$ROOT/tools/videos.sh"
    exec "$ROOT/tools/screenshots.sh" --no-build ${WALLPAPER:+"$WALLPAPER"}
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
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
amber() { HOME=$HOME_DEMO demo-sandbox "$REL/jantar-amber" "$@" >>"$D/amber.log" 2>&1 & AP=$!; }
end_amber() { end "$AP"; pkill -f -- "$HOME_DEMO/" 2>/dev/null; sleep 0.4; }
PRINTS="$HOME_DEMO/Pictures/Photos to print"

clip_menu() {
    amber "$PRINTS" "$HOME_DEMO"; sleep 2
    act move 640 400 key Shift_L sleep 500; go
    rec menu
    tap "$(widget_x launcher)" 700 40 900
    typed '12*7'; pause 1500
    keys BackSpace BackSpace BackSpace BackSpace
    typed photo; pause 2600
    keys Escape Escape; pause 500; go
    cut_; end_amber
}
clip_look() {
    "$REL/jantar-settings" --page appearance >>"$D/settings.log" 2>&1 & SP=$!
    sleep 2.5
    act move 640 400 key Shift_L sleep 300; go
    rec look
    go; sleep 6
    cut_; end "$SP"
}
clip_amber() {
    amber "$HOME_DEMO" "$HOME_DEMO/Pictures/Holidays"; sleep 2
    act move 900 640 key Shift_L sleep 500; MX=900 MY=640; go
    rec amber
    pause 600; keys Down Down Insert Insert; pause 500
    keys F5; pause 1300; keys Return; pause 1200; go
    cut_; end_amber
}
clip_shot() { :; }
clip_term() {
    rec term
    act key Shift_L sleep 300 key F12 sleep 900; typed 'uname -sr'; keys Return; pause 700
    keys ctrl+shift+t; pause 500; typed 'ls /usr/share/jantar/wallpapers'; keys Return; pause 1200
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
