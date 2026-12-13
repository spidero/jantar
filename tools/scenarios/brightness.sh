#!/usr/bin/env bash
# Brightness and the media keys in headless labwc, with a stand-in backlight
# (JANTAR_BACKLIGHT_DIR) and a stand-in pactl: the brightness keys change the backlight
# and show the on-screen display, which goes away by itself; the volume keys change
# and mute the sound; the volume popup has a brightness row whose slider sets it (never
# below 1 %) and whose wheel changes it.
#
#   tools/scenarios/brightness.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-brightness.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["launcher", "spacer", "volume", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    # The stand-in: level and mute in $VOL_STATE, events appended to $VOL_EVENTS;
    # $VOL_STATE missing = no sound server.
    cat >"$SCRATCH/bin/pactl" <<'PA'
#!/usr/bin/env bash
[[ -f $VOL_STATE ]] || { echo "Connection failure" >&2; exit 1; }
read -r level muted <"$VOL_STATE"
event() { echo "Event 'change' on sink #0" >>"$VOL_EVENTS"; }
case "$1" in
get-sink-volume) echo "Volume: front-left: 0 /  $level% / 0 dB,   front-right: 0 /  $level% / 0 dB" ;;
get-sink-mute) echo "Mute: $muted" ;;
set-sink-volume)
    case $3 in
    -*%) level=$((level + ${3%\%})); ((level < 0)) && level=0 ;;
    +*%) d=${3#+}; level=$((level + ${d%\%})) ;;
    *%) level=${3%\%} ;;
    esac
    echo "$level $muted" >"$VOL_STATE"; event ;;
set-sink-mute) [[ $muted == yes ]] && muted=no || muted=yes; echo "$level $muted" >"$VOL_STATE"; event ;;
subscribe) exec tail -n0 -F "$VOL_EVENTS" 2>/dev/null ;;
*) exit 1 ;;
esac
PA
    chmod +x "$SCRATCH/bin/pactl"
    echo "40 no" >"$SCRATCH/vol"
    # A stand-in backlight: the shell sets it through logind, which refuses an unknown
    # device, then by writing the file.
    mkdir -p "$SCRATCH/backlight/jantar_test"
    echo 1000 >"$SCRATCH/backlight/jantar_test/max_brightness"
    echo 500 >"$SCRATCH/backlight/jantar_test/brightness"
    echo raw >"$SCRATCH/backlight/jantar_test/type"
    : >"$SCRATCH/events"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        PATH="$SCRATCH/bin:$PATH" VOL_STATE=$SCRATCH/vol VOL_EVENTS=$SCRATCH/events \
        JANTAR_BACKLIGHT_DIR=$SCRATCH/backlight LIGHT=$SCRATCH/backlight/jantar_test/brightness
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 30 \
        --script "$ROOT/tools/scenarios/brightness.sh"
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
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep -E '^[a-z]+:[0-9]' | sed -n '3p' |
        awk -F'[:,]' '{print $2, $3, $4}'
}
light() { cat "$LIGHT"; }
msg() { "$BIN" msg "$1" 2>&1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
check "the backlight is found" "grep -q 'backlight: jantar_test' '$LOG'"
r=$(msg brightness-up)
sleep 0.5
check "brightness-up answers ok ($r)" "[[ '$r' == ok ]]"
check "brightness-up raises it by 5 % ($(light))" "[[ $(light) == 550 ]]"
check "the OSD shows it" "grep -q 'osd shown: Brightness 55%' '$LOG'"
shot "$D/osd-brightness.png"
msg brightness-down >/dev/null; msg brightness-down >/dev/null
sleep 0.5
check "two steps down ($(light))" "[[ $(light) == 450 ]]"
sleep 1.7
check "the OSD goes away by itself" "grep -q 'osd hidden' '$LOG'"
for _ in $(seq 12); do msg brightness-down >/dev/null; done
sleep 0.6
check "never below 1 % ($(light))" "[[ $(light) == 10 ]]"
msg brightness-up >/dev/null
sleep 0.4

r=$(msg volume-up)
sleep 0.6
check "volume-up ($r, $(cat "$VOL_STATE"))" "grep -q '^45 no' '$VOL_STATE'"
check "the OSD shows the volume" "grep -q 'osd shown: Volume { muted: false } 45%' '$LOG'"
msg volume-mute >/dev/null
sleep 0.6
check "volume-mute ($(cat "$VOL_STATE"))" "grep -q '^45 yes' '$VOL_STATE'"
shot "$D/osd-muted.png"
msg volume-mute >/dev/null
check "an unknown command is refused" "[[ \$(msg brightness-sideways) == error* ]]"

# The volume popup has the brightness row (the row 46 px below the volume slider).
read -r x y w < <(place)
$TI move $((x + w / 2)) 700 sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
read -r X Y W H _ PH < <(grep -o 'volume popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
if [[ -n ${PH:-} ]]; then
    Y=$((720 - PH + Y))
    check "the popup is taller with the brightness row (h $H)" "[[ $H -ge 120 ]]"
    shot "$D/volume-brightness-popup.png"
    RY=$((Y + 14 + 36 + 10 + 18))
    $TI move $((X + 148)) "$RY" sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
    check "a click on the brightness slider sets it ($(light))" "(( $(light) >= 490 && $(light) <= 510 ))"
    $TI move $((X + 148)) "$RY" sleep 200 press left sleep 200 move $((X + 20)) "$RY" sleep 300 \
        release left sleep 700 >>"$D/ti.log" 2>&1
    check "dragging it to the left end stops at 1 % ($(light))" "[[ $(light) == 10 ]]"
    $TI move $((X + 148)) "$RY" sleep 200 scroll -2 sleep 700 >>"$D/ti.log" 2>&1
    check "the wheel on the row raises it ($(light), sound $(cat "$VOL_STATE"))" "[[ $(light) == 110 ]] && grep -q '^45 ' '$VOL_STATE'"
else
    fail "the popup's place was not logged"
fi
$TI move 600 300 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
check "no panics" "! grep -q panicked '$LOG'"
