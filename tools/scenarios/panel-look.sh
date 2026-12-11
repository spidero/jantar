#!/usr/bin/env bash
# The panel's look in headless labwc: the default floating panel (95 % wide), the
# launcher's logo sticks out above the panel and takes clicks there, rounded corners,
# the accent line and the blurred wallpaper behind it, and autohide (the panel fades out
# when the pointer leaves, comes back at the screen edge).
#
#   tools/scenarios/panel-look.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-panel-look.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    # A picture for the blur: a set from jantar-wallpapers next to this repository or
    # installed, else a plain color (the blur check is skipped).
    WALL=""
    for w in "$ROOT/../jantar-wallpapers/mountains/mountains-4.webp" \
        /usr/share/jantar/wallpapers/mountains/mountains-4.webp; do
        [[ -f $w ]] && { WALL=$(realpath "$w"); break; }
    done
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
color = "#3a5a7a"
image = "$WALL"
[panel]
widgets = ["launcher", "pinned", "tasklist", "spacer", "clock"]
TOML
    [[ -n $WALL ]] || sed -i '/^image = ""$/d' "$SCRATCH/config/jantar/jantar.toml"
    export WALL
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/panel-look.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
count() { grep -c -- "$1" "$LOG"; }
# The launcher's rect in the last panel layout: "x y w h" (device px of the surface).
launcher() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^launcher:' | awk -F'[:,]' '{print $2, $3, $4, $5}'
}

$TI move 600 300 sleep 600 >>"$D/ti.log" 2>&1
check "the panel surface has room for the logo (95% wide)" "grep -q 'panel drawn 1216x56' '$LOG'"
read -r lx ly lw lh < <(launcher)
check "the launcher has a place (x $lx, w $lw)" "[[ ${lw:-0} -gt 0 ]]"
shot "$D/panel-logo.png"
# The logo's top part, above the 40 px panel (the panel starts at 680).
# The 95 % panel is centred: 32 px from the left edge.
cx=$((32 + lx + lw / 2))
$TI move "$cx" 672 sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
check "a click on the logo above the panel opens the menu" "grep -q 'application menu opened' '$LOG'"
shot "$D/panel-logo-menu.png"
$TI key Escape sleep 400 >>"$D/ti.log" 2>&1
# Beside the logo, above the panel: the click goes to the desktop (no second menu).
opened=$(count 'application menu opened')
$TI move $((32 + lx + lw + 300)) 672 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
check "the room beside the logo lets clicks through" "[[ $(count 'application menu opened') -eq $opened ]]"

# Rounded corners and the accent line.
sed -i 's/^\[panel\]$/[panel]\nradius = 14\nline = true\nlength = "70%"/' "$TOML"
sleep 1.2
shot "$D/panel-rounded.png"
check "rounded, shorter panel drawn" "grep -q 'panel drawn 896x56' '$LOG'"

# The blurred wallpaper behind the panel.
if [[ -n $WALL ]]; then
    sed -i 's/^radius = 14$/radius = 14\nblur = 12/' "$TOML"
    sleep 2
    check "blur: the panel gets the wallpaper's small copy" "grep -q 'panel backdrop' '$LOG'"
    shot "$D/panel-blur.png"
fi

# Autohide: fades out after the pointer leaves, back at the screen edge.
sed -i 's/^radius = 14$/radius = 14\nautohide = true/' "$TOML"
$TI move 600 300 sleep 2500 >>"$D/ti.log" 2>&1
check "autohide: the panel hides" "grep -q 'panel hidden' '$LOG'"
shot "$D/panel-hidden.png"
$TI move 640 719 sleep 600 >>"$D/ti.log" 2>&1
check "autohide: it comes back at the screen edge" "grep -q 'panel shown' '$LOG'"
shot "$D/panel-revealed.png"
$TI move 600 300 sleep 1500 >>"$D/ti.log" 2>&1
check "autohide: it hides again" "[[ $(count 'panel hidden') -ge 2 ]]"
sed -i '/^autohide = true$/d' "$TOML"
sleep 1.2
check "autohide off: it shows again" "[[ $(count 'panel fades in') -ge 1 ]] || ! grep -q 'panel hidden' '$LOG'"
check "no panics" "! grep -q panicked '$LOG'"
