#!/usr/bin/env bash
# The notification history and "do not disturb" in headless labwc on a private session bus:
# notifications go to the list under the bell on the panel, the bell gets a dot, the list
# opens on a click, × removes one, "Clear all" empties it; "do not disturb" (IPC and the
# switch in the list) keeps notifications off the screen, is saved in jantar.toml and lets
# urgent ones through; transient notifications stay out of the list.
#
#   tools/scenarios/notifications-history.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v notify-send >/dev/null && command -v dbus-run-session >/dev/null ||
        { echo "needs notify-send and dbus-run-session" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-noteshist.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["launcher", "spacer", "clock", "notifications"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 TOML_FILE=$SCRATCH/config/jantar/jantar.toml
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 50 \
        --script "$ROOT/tools/scenarios/notifications-history.sh"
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
msg() { "$BIN" msg "$1"; }
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^notifications:' | awk -F'[:,]' '{print $2, $4}'
}
wait_for() { for _ in $(seq 40); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
click() { $TI move "$1" "$2" sleep 200 click left sleep "${3:-700}" >>"$D/ti.log" 2>&1; }
# Pixels in the top right corner (x 900..1279, y 0..150) that differ from the wallpaper.
lit() {
    python3 -I - "$1" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
print(sum(1 for x in range(900, 1280) for y in range(0, 150) if im.getpixel((x, y)) != (0x14, 0x24, 0x3a)))
PY
}
notify() {
    gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
        --method org.freedesktop.Notifications.Notify "$1" 0 '' "$2" "$3" '[]' "$4" "${5:-1200}" >/dev/null 2>>"$D/ti.log"
}

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
read -r x w < <(place)
check "the bell is on the panel (x $x, w $w)" "[[ ${w:-0} -gt 0 ]]"
cx=$((x + w / 2))

notify mail "New mail" "From Anna: lunch?" '{}'
notify backup "Backup finished" "42 files copied" '{}'
notify player "Now playing" "a transient song" "{'transient': <true>}"
sleep 0.5
shot "$D/hist-1.png"
dot=$(python3 -I -c "
from PIL import Image
im = Image.open('$D/hist-1.png').convert('RGB')
print(sum(1 for X in range($x, $x + $w) for Y in range(690, 720) if im.getpixel((X, Y))[2] > 150 and im.getpixel((X, Y))[0] < 80))")
check "the bell shows a dot for unread notifications ($dot px)" "[[ $dot -gt 4 ]]"

# Do not disturb over IPC: saved, and notifications stay off the screen.
r=$(msg do-not-disturb-on)
check "IPC turns do not disturb on ($r)" "[[ \"$r\" == *on* ]]"
wait_for 'do_not_disturb = true' "$TOML_FILE"
check "and it is saved in jantar.toml" "grep -q 'do_not_disturb = true' '$TOML_FILE'"
sleep 1.2
notify chat "Quiet message" "not shown now" '{}'
sleep 0.5
shot "$D/hist-2.png"
n=$(lit "$D/hist-2.png")
check "a notification is not shown while quiet ($n px)" "[[ $n -lt 50 ]] && grep -q 'only in the history (do not disturb)' '$LOG'"
notify power "Battery low" "5% left" "{'urgency': <byte 2>}"
sleep 0.5
shot "$D/hist-3.png"
n=$(lit "$D/hist-3.png")
check "an urgent one still shows ($n px)" "[[ $n -gt 2000 ]]"

# The list: a click on the bell.
click "$cx" 705
wait_for 'notifications popup placed at' "$LOG"
read -r X Y W H _ PH < <(grep -o 'notifications popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
if [[ -z ${PH:-} ]]; then
    fail "the list's place was not logged"
    exit
fi
pass "a click on the bell opens the list (${W}x$H)"
Y=$((720 - PH + Y))
$TI move $((X + 150)) $((Y + 56 + 30)) sleep 400 >>"$D/ti.log" 2>&1
shot "$D/hist-popup.png"

# The switch in the header turns quiet off again.
click $((X + 360 - 12 - 20)) $((Y + 12 + 18))
wait_for 'do_not_disturb = false' "$TOML_FILE"
check "the switch turns do not disturb off" "grep -q 'do_not_disturb = false' '$TOML_FILE'"

# × on the first row removes it; "Clear all" empties the list.
click $((X + 360 - 12 - 14)) $((Y + 56 + 17))
shot "$D/hist-removed.png"
click $((X + 180)) $((Y + 56 + 5 * 66 + 8 + 15))
shot "$D/hist-cleared.png"
python3 -I - "$D/hist-popup.png" "$D/hist-removed.png" "$D/hist-cleared.png" $X $Y >"$D/rows.txt" <<'PY'
import sys
from PIL import Image
x, y = int(sys.argv[4]), int(sys.argv[5])
def ink(path):
    im = Image.open(path).convert("RGB")
    bg = im.getpixel((x + 4, y + 4))
    # Each row: pixels that differ from the background.
    return [sum(1 for X in range(x + 14, x + 340) for Y in range(y + 58 + r * 66, y + 120 + r * 66)
                if sum(abs(a - b) for a, b in zip(im.getpixel((X, Y)), bg)) > 60) for r in range(5)]
for p in sys.argv[1:4]:
    print(" ".join(str(n) for n in ink(p)))
PY
read -r -a before < <(sed -n 1p "$D/rows.txt")
read -r -a removed < <(sed -n 2p "$D/rows.txt")
read -r -a cleared < <(sed -n 3p "$D/rows.txt")
filled() { local c=0; for v in "$@"; do [[ $v -gt 150 ]] && c=$((c + 1)); done; echo $c; }
b=$(filled "${before[@]}"); r=$(filled "${removed[@]}"); c=$(filled "${cleared[@]}")
check "the list has 4 rows: two before, the quiet one, the urgent one, not the transient one ($b; ${before[*]})" "[[ $b -eq 4 ]]"
check "× removes a row ($r)" "[[ $r -eq 3 ]]"
# The middle row of the empty list holds "No notifications".
c=$(filled "${cleared[0]}" "${cleared[1]}" "${cleared[3]}" "${cleared[4]}")
check "Clear all empties it ($c; ${cleared[*]})" "[[ $c -eq 0 ]]"
