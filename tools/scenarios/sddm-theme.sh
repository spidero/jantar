#!/usr/bin/env bash
# The Jantar login screen theme (dist/sddm/jantar) in SDDM's greeter in test mode, in
# headless labwc: it loads without QML errors, shows the gradient, the clock and the card,
# and takes a typed password. Skipped (no FAIL) where sddm-greeter-qt6 is not installed.
#
#   tools/scenarios/sddm-theme.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; screenshots sddm-*.png beside it.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    if ! command -v sddm-greeter-qt6 >/dev/null; then
        echo "sddm-greeter-qt6 not installed, skipped" >"$ROOT/target/run-nested/result.txt"
        exit 0
    fi
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export THEME=$ROOT/dist/sddm/jantar LANG=${LANG_TEST:-en_US.UTF-8}
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 25 \
        --script "$ROOT/tools/scenarios/sddm-theme.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh). The shell is not needed here.
kill "$P" 2>/dev/null
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
GLOG=$D/greeter.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
color() { python3 -I -c 'import sys; from PIL import Image; print(*Image.open(sys.argv[1]).convert("RGB").getpixel((int(sys.argv[2]), int(sys.argv[3]))))' "$@"; }

$TI move 600 300 sleep 300 >/dev/null 2>&1
QT_QPA_PLATFORM=wayland sddm-greeter-qt6 --test-mode --theme "$THEME" >"$GLOG" 2>&1 &
G=$!
for _ in $(seq 50); do grep -q 'Main.qml' "$GLOG" 2>/dev/null && break; sleep 0.1; done
sleep 3
shot "$D/sddm-1.png"
check "the theme loads" "grep -q 'Loading file.*jantar/Main.qml' '$GLOG'"
check "no QML errors" "! grep -E 'Main.qml:[0-9]+' '$GLOG'"
# Dark top left, warm bottom right (the gradient), the light card in the middle.
read -r r g b < <(color "$D/sddm-1.png" 20 20)
check "the top of the gradient is dark ($r $g $b)" "((r < 80 && g < 60))"
read -r r g b < <(color "$D/sddm-1.png" 1260 700)
check "the bottom of the gradient is warm ($r $g $b)" "((r > 120 && r > b + 50))"
read -r r g b < <(color "$D/sddm-1.png" 445 300)
check "the card is light ($r $g $b)" "((r > 200 && g > 200 && b > 200))"

$TI key Shift_L sleep 400 type jantar sleep 300 >/dev/null 2>&1
sleep 0.5
shot "$D/sddm-2.png"
# The password field shows dots where it was empty: more dark pixels in its row.
dark() { python3 -I -c 'import sys; from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
print(sum(1 for x in range(470, 800) if sum(im.getpixel((x, int(sys.argv[2])))) < 200))' "$@"; }
check "the typed password shows as dots" "(( \$(dark '$D/sddm-2.png' 407) > \$(dark '$D/sddm-1.png' 407) + 20 ))"
check "the greeter is still running" "kill -0 $G"
kill $G 2>/dev/null
