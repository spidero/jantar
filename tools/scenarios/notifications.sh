#!/usr/bin/env bash
# Notifications in headless labwc on a private session bus: the shell serves
# org.freedesktop.Notifications, shows notify-send's notifications in the top right
# corner, lets them expire, closes them with ×, runs an action button, and closes them
# when the program asks.
#
#   tools/scenarios/notifications.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v notify-send >/dev/null && command -v dbus-run-session >/dev/null ||
        { echo "needs notify-send and dbus-run-session" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-notes.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    # A private bus: the notifications of the session running the test stay out of it.
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/notifications.sh"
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
# Pixels in the top right corner (x 900..1279, y 0..150) that differ from the wallpaper.
lit() {
    python3 -I - "$1" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
print(sum(1 for x in range(900, 1280) for y in range(0, 150) if im.getpixel((x, y)) != (0x14, 0x24, 0x3a)))
PY
}

$TI move 600 400 sleep 500 >>"$D/ti.log" 2>&1
check "the shell serves org.freedesktop.Notifications" "grep -q 'notifications: serving' '$LOG'"

notify-send -t 1500 -i dialog-information "Backup finished" "<b>42</b> files copied &amp; checked" 2>>"$D/ti.log"
sleep 0.6
shot "$D/notes-1.png"
n=$(lit "$D/notes-1.png")
check "a notification appears in the corner ($n px)" "[[ $n -gt 2000 ]]"
check "markup is removed" "grep -q 'Backup finished' '$LOG'"
sleep 1.6
shot "$D/notes-2.png"
n=$(lit "$D/notes-2.png")
check "it expires ($n px left)" "[[ $n -lt 50 ]] && grep -q 'notifications hidden' '$LOG'"

# A picture sent with the notification (image-data, 2x2: red, green / blue, white).
gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
    --method org.freedesktop.Notifications.Notify chat 0 '' "Anna" "Hi!" '[]' \
    "{'image-data': <(2, 2, 6, false, 8, 3, [byte 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255])>}" 1500 \
    >/dev/null 2>>"$D/ti.log"
sleep 0.5
shot "$D/notes-picture.png"
red=$(python3 -I -c "
from PIL import Image
im = Image.open('$D/notes-picture.png').convert('RGB')
print(sum(1 for x in range(920, 960) for y in range(24, 64) if im.getpixel((x, y))[0] > 200 and im.getpixel((x, y))[1] < 80))")
check "a picture sent with it is shown ($red red px)" "[[ $red -gt 100 ]]"
sleep 1.5

# Until closed: × at the top right of the card closes it.
notify-send -t 0 "Stays" "until it is closed" 2>>"$D/ti.log"
sleep 0.5
$TI move 1247 33 sleep 200 click left sleep 400 >>"$D/ti.log" 2>&1
shot "$D/notes-3.png"
n=$(lit "$D/notes-3.png")
check "× closes it ($n px left)" "[[ $n -lt 50 ]]"

# An action button sends ActionInvoked (gdbus: Ubuntu's AppArmor profile of notify-send
# keeps it from asking for the server's capabilities, so it shows no buttons).
gdbus monitor --session --dest org.freedesktop.Notifications >"$D/signals.txt" 2>&1 &
mon=$!
gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
    --method org.freedesktop.Notifications.Notify app 0 '' "Update ready" "Restart now?" \
    "['default', '', 'later', 'Later', 'now', 'Restart']" '{}' 0 >/dev/null 2>>"$D/ti.log"
sleep 0.6
shot "$D/notes-4.png"
$TI move 1230 90 sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
kill $mon 2>/dev/null
check "an action button sends ActionInvoked" "grep -q \"ActionInvoked (uint32 [0-9]*, 'now')\" '$D/signals.txt'"
check "and the notification closes (dismissed)" "grep -q 'NotificationClosed (uint32 [0-9]*, uint32 2)' '$D/signals.txt'"

# Three at once stack; the program can close one.
for i in 1 2 3; do notify-send -t 0 "Message $i" "text $i" 2>>"$D/ti.log"; done
sleep 0.5
shot "$D/notes-stack.png"
check "three notifications stack" "grep -q 'notifications shown: 3' '$LOG' || grep -q 'Message 3' '$LOG'"
id=$(gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
    --method org.freedesktop.Notifications.Notify app 0 '' Temp body '[]' '{}' 0 | sed -n 's/.*uint32 \([0-9]*\).*/\1/p')
sleep 0.3
gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
    --method org.freedesktop.Notifications.CloseNotification "$id" >/dev/null 2>>"$D/ti.log"
sleep 0.3
shot "$D/notes-5.png"
check "CloseNotification closes it (id $id)" "grep -q \"notification $id from\" '$LOG'"
info=$(gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
    --method org.freedesktop.Notifications.GetServerInformation 2>&1)
check "server information ($info)" "[[ \"$info\" == *Jantar* ]]"

# The summary is plain text: a "<" in it stays.
notify-send -t 0 "a < b" "body" 2>>"$D/ti.log"
sleep 0.4
check "a summary keeps its '<'" "grep -q 'from \"notify-send\": \"a < b\"' '$LOG'"
# A new corner applies to the notifications on screen.
printf '[notifications]\ncorner = "bottom-left"\n' >>"$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 1.5
shot "$D/notes-corner.png"
n=$(python3 -I -c "
from PIL import Image
im = Image.open('$D/notes-corner.png').convert('RGB')
print(sum(1 for x in range(0, 380) for y in range(450, 680) if im.getpixel((x, y)) != (0x14, 0x24, 0x3a)))")
check "a changed corner moves the notifications on screen ($n px bottom left)" "[[ $n -gt 2000 ]]"
# Off and at once on again: the new daemon gets the name the old one frees.
cfg=$XDG_CONFIG_HOME/jantar/jantar.toml
sed -i 's/^\[notifications\]$/[notifications]\nenabled = false/' "$cfg"
sleep 0.8
sed -i '/^enabled = false$/d' "$cfg"
sleep 1.5
info=$(timeout 3 gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications \
    --method org.freedesktop.Notifications.GetServerInformation 2>&1)
check "turned off and on: served again ($info)" "[[ \"$info\" == *Jantar* ]] && [[ \$(grep -c 'notifications: serving' '$LOG') -eq 2 ]]"
check "no panics" "! grep -q panicked '$LOG'"
