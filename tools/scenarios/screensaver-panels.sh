#!/usr/bin/env bash
# The screensaver's panels ([[screensaver.panels]]) in headless labwc: the clock, the
# month and a plugin's tile stand where the configuration puts them, a plugin that is not
# installed is left out, the battery panel stays away without a battery; shown to place
# them (IPC "screensaver-edit") the pointer stays, a panel is dragged and its new place
# written to jantar.toml, and Esc ends it.
#
#   tools/scenarios/screensaver-panels.sh [--no-build]
#   IMAGE=picture.jpg tools/scenarios/screensaver-panels.sh   (screenshots with a wallpaper)
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-saver-panels.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    P=$SCRATCH/data/jantar/plugins
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/desk" "$P/sky"
    if [[ -n ${IMAGE:-} ]]; then
        WALL="image = \"$IMAGE\""
    else
        WALL='color = "#3a5a7a"'
    fi
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
$WALL
[desktop]
icons = false
[term]
autostart = false
[screensaver]
# Not 0: with the screensaver off its plugins do not run. Never reached here.
after = 60
dim = 0.4
animation = "none"
[[screensaver.panels]]
panel = "clock"
x = 0.5
y = 0.4
size = "large"
[[screensaver.panels]]
panel = "calendar"
x = 0.85
y = 0.3
[[screensaver.panels]]
panel = "sky"
x = 0.15
y = 0.8
size = "medium"
[[screensaver.panels]]
panel = "battery"
x = 0.85
y = 0.8
[[screensaver.panels]]
panel = "missing"
x = 0.5
y = 0.8
TOML
    cat >"$P/sky/plugin.lua" <<'LUA'
local p = {}
function p.view(place)
  return { text = "21°", icon = "weather-few-clouds", title = "Kraków",
           lines = { "Partly cloudy", "Wind 12 km/h" } }
end
return p
LUA
    printf 'title = "Sky"\nplaces = ["desktop"]\n' >"$P/sky/plugin.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=${LANG_TEST:-en_US.UTF-8}
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/screensaver-panels.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
count() { grep -c "$1" "$LOG"; }
# light PNG X0 Y0 X1 Y1: near-white pixels in a box (text of the panels).
light() {
    python3 -I -c 'import sys; from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB").crop(tuple(int(v) for v in sys.argv[2:6]))
print(sum(1 for p in im.getdata() if min(p) > 225))' "$@"
}

$TI move 1200 100 sleep 200 >>"$D/ti.log" 2>&1
sleep 0.5
r=$("$BIN" msg screensaver 2>&1)
check "IPC screensaver answers ok ($r)" "[[ '$r' == ok ]]"
sleep 1
shot "$D/panels.png"
check "the clock stands in the middle ($(light "$D/panels.png" 440 180 840 400) light pixels)" \
    "(( \$(light '$D/panels.png' 440 180 840 400) > 500 ))"
check "the month on the right" "(( \$(light '$D/panels.png' 980 120 1240 320) > 200 ))"
check "the plugin's tile on the left" "(( \$(light '$D/panels.png' 80 500 300 650) > 100 ))"
check "nothing where the missing plugin would be" "(( \$(light '$D/panels.png' 560 540 720 620) == 0 ))"
check "no battery panel without a battery" "(( \$(light '$D/panels.png' 1000 520 1240 640) == 0 ))"
$TI move 1100 150 sleep 400 >>"$D/ti.log" 2>&1
sleep 1.2
$TI move 1000 200 sleep 400 >>"$D/ti.log" 2>&1
check "a move ends the preview" "[[ \$(count 'screensaver hidden') -eq 1 ]]"

# Placing the panels.
r=$("$BIN" msg screensaver-edit 2>&1)
check "IPC screensaver-edit answers ok ($r)" "[[ '$r' == ok ]]"
sleep 0.8
check "shown to place the panels" "grep -q 'screensaver shown on 1 output(s) (Edit)' '$LOG'"
shot "$D/edit.png"
$TI move 900 400 sleep 1500 >>"$D/ti.log" 2>&1
check "a move does not end it" "[[ \$(count 'screensaver hidden') -eq 1 ]]"
# The month from (1088, 216) by (-300, +200).
$TI move 1088 216 sleep 300 press left move 1000 300 sleep 100 move 788 416 sleep 200 release left sleep 1200 \
    >>"$D/ti.log" 2>&1
check "the dragged panel is saved" "grep -q 'screensaver panel 1 placed at 0.61' '$LOG'"
check "its place is in jantar.toml" "grep -q '^x = 0.61' '$CONF' && grep -q '^y = 0.57\\|^y = 0.58' '$CONF'"
check "the other panels keep theirs" "grep -q '^panel = \"missing\"' '$CONF' && grep -c '^\\[\\[screensaver.panels\\]\\]' '$CONF' | grep -qx 5"
check "still shown after the file changed" "[[ \$(count 'screensaver hidden') -eq 1 ]]"
shot "$D/moved.png"
check "the month is in its new place" "(( \$(light '$D/moved.png' 660 320 920 520) > 200 && \$(light '$D/moved.png' 980 120 1240 320) == 0 ))"
$TI key Shift_L sleep 400 key Escape sleep 400 >>"$D/ti.log" 2>&1
check "Esc ends it" "[[ \$(count 'screensaver hidden') -eq 2 ]]"
check "no panics" "! grep -q panicked '$LOG'"

# The list in jantar-settings ("Power" page): the panels as the file has them.
"$REL/jantar-settings" --page power >>"$D/settings.log" 2>&1 &
SET=$!
sleep 3
shot "$D/settings-panels.png"
kill "$SET" 2>/dev/null
check "the settings page opened" "! grep -q panicked '$D/settings.log'"
