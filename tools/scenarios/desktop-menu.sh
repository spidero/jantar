# Scenario for tools/run-nested.sh --script: the desktop (right-click) menu.
#
#   tools/run-nested.sh --release --headless --script tools/scenarios/desktop-menu.sh
#
# Screenshots go to target/run-nested/menu-*.png. To check the "Wallpaper settings" action,
# put a fake `jantar-settings` first in PATH when starting run-nested.sh (the menu item is
# disabled without it); the result lists the menu events and the started program.
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
TI=$ROOT/target/release/jantar-testinput
[[ -x $TI ]] || cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-testinput
D=$ROOT/target/run-nested

# Headless labwc has no pointer until the first virtual one appears: warm up first.
$TI move 10 10 sleep 300
$TI move 400 300 click right sleep 300
shot "$D/menu-1-open.png"
$TI move 440 318 sleep 200
shot "$D/menu-2-hover.png"
$TI move 100 100 click left sleep 300
shot "$D/menu-3-closed.png"
# Near the right edge the menu flips to the left of the pointer.
$TI move 1200 600 click right sleep 300
shot "$D/menu-4-edge.png"
$TI move 1120 618 sleep 100 click left sleep 500
grep -E 'menu|started' "$LOG" >>"$RESULT" || true
