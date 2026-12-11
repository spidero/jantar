#!/usr/bin/env bash
# The volume widget in headless labwc, with a stand-in pactl (its state in a file, the
# real sound server untouched): it shows the level, the wheel changes it, stopping at
# 100 %, a middle click mutes, a left click opens the popup (its slider sets and drags
# the level, its button mutes), a change made elsewhere shows, and without a sound
# server the widget is hidden.
#
#   tools/scenarios/volume.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-volume.XXXXXX")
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
    : >"$SCRATCH/events"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        PATH="$SCRATCH/bin:$PATH" VOL_STATE=$SCRATCH/vol VOL_EVENTS=$SCRATCH/events
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 30 \
        --script "$ROOT/tools/scenarios/volume.sh"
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
# The widget's place in the last panel layout: "x y w" (logical px).
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep -E '^[a-z]+:[0-9]' | sed -n '3p' |
        awk -F'[:,]' '{print $2, $3, $4}'
}
last() { grep 'volume: VolState' "$LOG" | tail -1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
check "the level is read ($(last))" "last | grep -q 'level: Some(40), muted: false'"
read -r x y w < <(place)
cx=$((x + w / 2)); cy=$((720 - 20))
check "the widget has a place (x $x, w $w)" "[[ ${w:-0} -gt 0 ]]"
shot "$D/volume-40.png"

$TI move "$cx" "$cy" sleep 200 scroll -2 sleep 600 >>"$D/ti.log" 2>&1
check "wheel up raises it ($(last))" "last | grep -q 'level: Some(50)'"
$TI scroll 1 sleep 600 >>"$D/ti.log" 2>&1
check "wheel down lowers it ($(last))" "last | grep -q 'level: Some(45)'"
$TI scroll -20 sleep 800 >>"$D/ti.log" 2>&1
check "it stops at 100 % ($(cat "$VOL_STATE"))" "grep -q '^100 ' '$VOL_STATE'"

$TI click middle sleep 600 >>"$D/ti.log" 2>&1
check "a middle click mutes ($(last))" "last | grep -q 'muted: true'"
$TI click middle sleep 600 >>"$D/ti.log" 2>&1
check "a second one unmutes ($(last))" "last | grep -q 'muted: false'"

# The popup: "volume popup placed at X Y W H on a panel Some((PW, PH))", X and Y
# relative to the panel at the bottom of the 1280x720 output.
$TI click left sleep 700 >>"$D/ti.log" 2>&1
check "a left click opens the popup" "grep -q 'volume popup opened' '$LOG'"
read -r X Y W H _ PH < <(grep -o 'volume popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
if [[ -n ${PH:-} ]]; then
    Y=$((720 - PH + Y))
    shot "$D/volume-popup.png"
    # Slider row at y + 14 + 18; the track runs from x + 70 to x + 226 (0-100 %).
    RY=$((Y + 32))
    $TI move $((X + 148)) "$RY" sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
    check "a click on the slider sets the level ($(cat "$VOL_STATE"))" "grep -qE '^(49|50|51) ' '$VOL_STATE'"
    $TI move $((X + 100)) "$RY" sleep 200 press left sleep 200 move $((X + 180)) "$RY" sleep 200 \
        move $((X + 226)) "$RY" sleep 300 release left sleep 700 >>"$D/ti.log" 2>&1
    check "dragging the slider follows the pointer ($(cat "$VOL_STATE"))" "grep -q '^100 ' '$VOL_STATE'"
    $TI move $((X + 32)) "$RY" sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
    check "the popup's button mutes ($(last))" "last | grep -q 'muted: true'"
    shot "$D/volume-popup-muted.png"
    $TI move $((X + 120)) "$RY" sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
    check "the slider unmutes ($(last))" "last | grep -q 'muted: false'"
else
    fail "the popup's place was not logged"
fi
$TI move 600 300 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1

# Changed elsewhere (another program): the event brings the new state.
echo "10 no" >"$VOL_STATE"; echo "Event 'change' on sink #0" >>"$VOL_EVENTS"
sleep 0.6
check "a change made elsewhere shows ($(last))" "last | grep -q 'level: Some(10), muted: false'"

# The sound server goes away: the widget is hidden.
rm -f "$VOL_STATE"; echo "Event 'change' on server" >>"$VOL_EVENTS"
sleep 0.6
read -r x y w < <(place)
check "no sound server: hidden ($(last), w $w)" "last | grep -q 'level: None' && [[ $w -eq 0 ]]"
# The widget removed: the threads and the pactl follower stop.
echo "40 no" >"$VOL_STATE"
sed -i 's/"volume", //' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 1.5
check "no volume widget: pactl subscribe stopped" "! pgrep -f 'tail -n0 -F $VOL_EVENTS' >/dev/null"
check "no panics" "! grep -q panicked '$LOG'"
