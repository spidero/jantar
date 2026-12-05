#!/usr/bin/env bash
# Moving monitors in jantar-settings (Displays page) in headless labwc with two outputs:
# drag the left monitor to the right of the other, Apply -> the outputs swap places and
# [[display]] is saved; a monitor turned off and on comes back to its saved place
# (restored by the shell).
#
#   tools/scenarios/display-layout.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-layout.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/cache"
    printf 'version = 1\n[wallpaper]\ncolor = "#14243a"\n' >"$SCRATCH/config/jantar/jantar.toml"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" \
            -p jantar-shell -p jantar-settings -p jantar-testinput || exit 1
        cargo build -q --manifest-path "$ROOT/Cargo.toml" -p jantar-displays --example displays || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_CACHE_HOME=$SCRATCH/cache
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --outputs 2 --timeout 60 \
        --script "$ROOT/tools/scenarios/display-layout.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 2560 720"
DISPLAYS=$REL/../debug/examples/displays
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
D=$(dirname "$LOG")

pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
pos() { wlr-randr | awk -v o="$1" '/^[^ ]/ { cur = $1 } cur == o && $1 == "Position:" { print $2; exit }'; }

# find MODE R G B: "x y" of the pixels of that color on screen: the centre of all of them
# (MODE=all) or of the lowest, rightmost group (MODE=low), or nothing.
find() {
    grim -t ppm - | python3 -c '
import sys
data = sys.stdin.buffer.read()
parts = data.split(b"\n", 3)
w, h = map(int, parts[1].split())
px = parts[3]
mode = sys.argv[1]
want = bytes(int(v) for v in sys.argv[2:5])
# The panel (40 px at the bottom) has an accent line too: look above it.
pts = [(x, y) for y in range(0, h - 40, 2) for x in range(0, w, 2)
       if px[(y * w + x) * 3:(y * w + x) * 3 + 3] == want]
if mode == "low" and pts:
    # The lowest row of such pixels, and in it the rightmost button.
    bottom = max(y for _, y in pts)
    pts = [(x, y) for x, y in pts if y > bottom - 40]
    right = max(x for x, _ in pts)
    pts = [(x, y) for x, y in pts if x > right - 50]
if len(pts) > 10:
    xs = [p[0] for p in pts]; ys = [p[1] for p in pts]
    print((min(xs) + max(xs)) // 2, (min(ys) + max(ys)) // 2)
' "$@"
}

LEFT=$(wlr-randr | awk '/^[^ ]/ { cur = $1 } $1 == "Position:" && $2 == "0,0" { print cur; exit }')
RIGHT=$(wlr-randr | awk -v l="$LEFT" '/^[^ ]/ && $1 != l { print $1; exit }')
echo "before: $LEFT at $(pos "$LEFT"), $RIGHT at $(pos "$RIGHT")" >>"$RESULT"

"$REL/jantar-settings" --page displays >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300
sleep 2
shot "$D/layout-1-before.png"

# The selected monitor box is filled with the accent at 25% over the background.
SEL=$(find all 79 57 24)
if [[ -z $SEL ]]; then
    # Fall back: print the colors near the window centre to adjust the scenario.
    fail "selected monitor not found on the screenshot"
else
    read -r sx sy <<<"$SEL"
    # Drag it far to the right (beyond the other monitor) and drop.
    $TI move "$sx" "$sy" press left sleep 100 move $((sx + 120)) "$sy" sleep 100 \
        move $((sx + 420)) "$sy" sleep 100 release left sleep 300
    shot "$D/layout-2-dragged.png"
    APPLY=$(find low 232 160 48)
    if [[ -z $APPLY ]]; then
        fail "Apply button not found"
    else
        read -r ax ay <<<"$APPLY"
        $TI move "$ax" "$ay" click left sleep 1500
        shot "$D/layout-3-applied.png"
        echo "after: $LEFT at $(pos "$LEFT"), $RIGHT at $(pos "$RIGHT")" >>"$RESULT"
        [[ $(pos "$RIGHT") == 0,0 && $(pos "$LEFT") != 0,0 ]] && pass "monitors swapped" \
            || fail "monitors not swapped"
        grep -q '^\[\[display\]\]' "$CONF" && pass "layout saved in jantar.toml" \
            || fail "no [[display]] in jantar.toml"
        sed -n '/\[\[display\]\]/,$p' "$CONF" >>"$RESULT"
    fi
fi
kill "$SP" 2>/dev/null

# Turn the (now right) monitor off and on: labwc puts it back somewhere, the shell moves
# it to the saved place.
$DISPLAYS apply "$LEFT" off >/dev/null 2>&1
sleep 1
$DISPLAYS apply "$LEFT" on >/dev/null 2>&1
ok=""
for _ in $(seq 30); do
    [[ $(pos "$RIGHT") == 0,0 && $(pos "$LEFT") != 0,0 ]] && { ok=1; break; }
    sleep 0.1
done
echo "after off/on: $LEFT at $(pos "$LEFT"), $RIGHT at $(pos "$RIGHT")" >>"$RESULT"
[[ -n $ok ]] && pass "shell restores the saved layout after a monitor comes back" \
    || fail "layout not restored after off/on"
grep -E 'display layout' "$LOG" >>"$RESULT"
grep -iE 'panic' "$D/settings.log" "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
