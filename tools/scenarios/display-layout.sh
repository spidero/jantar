#!/usr/bin/env bash
# Moving monitors in jantar-settings (Displays page) in headless labwc with two outputs:
# drag the left monitor to the right of the other, Apply -> the outputs swap places and
# a [[profile]] is saved; a monitor turned off and on comes back to its saved place
# (restored by the shell).
#
#   tools/scenarios/display-layout.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    # Monitor positions, scale and switching outputs off come from wlr-randr.
    if ! command -v wlr-randr >/dev/null; then
        echo "display-layout.sh: needs wlr-randr (apt install wlr-randr)" >&2
        exit 1
    fi
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-layout.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/cache"
    # The desktop in the scratch folder, not the real one (its icons would take clicks).
    mkdir -p "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf 'version = 1\n[theme]\nscheme = "jantar"\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n' >"$SCRATCH/config/jantar/jantar.toml"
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
# (MODE=all) or of the lowest / highest group at the right edge (MODE=low / high), or
# nothing.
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
if mode in ("low", "high") and pts:
    # The buttons at the right edge (Refresh, Apply): the lowest or the highest of them.
    right = max(x for x, _ in pts)
    pts = [(x, y) for x, y in pts if x > right - 50]
    if mode == "low":
        bottom = max(y for _, y in pts)
        pts = [(x, y) for x, y in pts if y > bottom - 40]
    else:
        top = min(y for _, y in pts)
        pts = [(x, y) for x, y in pts if y < top + 40]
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
        grep -q '^\[\[profile.display\]\]' "$CONF" && pass "layout saved in jantar.toml" \
            || fail "no [[profile.display]] in jantar.toml"
        sed -n '/\[\[profile\]\]/,$p' "$CONF" >>"$RESULT"
    fi
fi

# Scale 150 % on the selected monitor, Apply, no "Keep": back to 100 % after the countdown.
# The scale list stands at a fixed offset from the Apply button (same window size).
scale_of() { wlr-randr | awk -v o="$1" '/^[^ ]/ { cur = $1 } cur == o && $1 == "Scale:" { print $2; exit }'; }
# Apply's place from Refresh (always lit, at the page's top right): the window moves with
# its monitor whenever the layout changes, and a dimmed Apply has other colors.
anchor() {
    local r
    r=$(find high 232 160 48)
    [[ -n $r ]] && read -r ax ay <<<"$r" && ay=$((ay + 301))
}
pick_scale() {
    anchor
    $TI move $((ax - 250)) $((ay + 160)) click left sleep 400
    shot "$D/scale-$1-open.png"
    # The list opens upwards (little room below): 300, 250, 200, 175, 150 above the box.
    $TI move $((ax - 250)) $((ay + 160 - 31 * 5)) click left sleep 300
}
if [[ -n ${ax:-} ]]; then
    SELNAME=$(wlr-randr | awk '/^[^ ]/ { print $1 }' | while read -r o; do
        [[ $(pos "$o") == 0,0 ]] || echo "$o"; done | head -1)
    # The dragged monitor stays selected.
    pick_scale undo
    $TI move "$ax" "$ay" click left sleep 1500
    shot "$D/scale-undo-ask.png"
    s1=$(scale_of "$SELNAME"); echo "scale while asking: $s1 ($SELNAME)" >>"$RESULT"
    sleep 15
    s2=$(scale_of "$SELNAME"); echo "scale after the countdown: $s2" >>"$RESULT"
    echo "after the countdown: $LEFT at $(pos "$LEFT"), $RIGHT at $(pos "$RIGHT")" >>"$RESULT"
    # Undone to how they stood just before (swapped), not to how the page first read them.
    [[ $(pos "$RIGHT") == 0,0 && $(pos "$LEFT") != 0,0 ]] && pass "the undo keeps the swapped layout" \
        || fail "the undo went back to an older layout"
    [[ $s1 == 1.5* && $s2 == 1.0* ]] && pass "new scale undone without Keep" \
        || fail "scale not undone ($s1 -> $s2)"
    grep -q '^scale = 1.5' "$CONF" && fail "undone scale was saved" || pass "undone scale not saved"
    # Again, and "Keep" (where Apply was): it stays and is saved. The window goes to the
    # other monitor first, by its title bar: on the one made 150 % its right side, with
    # Keep, would leave the screen. Dropped away from the edges: labwc would
    # snap it there.
    anchor
    $TI move $((ax - 300)) $((ay - 353)) press left sleep 100 move $((ax - 350)) $((ay - 333)) sleep 100 \
        move 640 $((ay - 313)) sleep 100 release left sleep 500
    shot "$D/scale-keep-moved.png"
    pick_scale keep
    $TI move "$ax" "$ay" click left sleep 1500
    shot "$D/scale-keep-ask.png"
    # The pointer maps onto the whole layout, now 1280 + 1280/1.5 wide.
    "$REL/jantar-testinput" extent 2133 720 move "$ax" "$ay" click left sleep 500
    shot "$D/scale-keep-done.png"
    sleep 15   # past the countdown: kept means it stays
    s3=$(scale_of "$SELNAME"); echo "scale after Keep: $s3" >>"$RESULT"
    [[ $s3 == 1.5* ]] && grep -q '^scale = 1.5' "$CONF" && pass "kept scale stays and is saved" \
        || fail "kept scale lost ($s3)"
    # "Main (panel)" on the same monitor: the panel moves there (saved at once).
    shot "$D/primary-before.png"
    "$REL/jantar-testinput" extent 2133 720 move $((ax - 271)) $((ay + 234)) click left sleep 1500
    shot "$D/primary-after.png"
    grep -q '^primary = true' "$CONF" && pass "main monitor saved" || fail "main monitor not saved"
    tail -n 5 "$LOG" | grep -q "panel on $SELNAME" && pass "panel moved to $SELNAME" \
        || fail "panel not on $SELNAME"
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
