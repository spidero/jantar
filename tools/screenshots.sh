#!/usr/bin/env bash
# The README's and the website's main screenshots, in headless labwc with a clean demo
# setup (the default look, a wallpaper from jantar-wallpapers, no personal files):
# docs/screenshots/desktop.png and menu.png.
#
#   tools/screenshots.sh [--no-build] [WALLPAPER]
#
# WALLPAPER defaults to ../jantar-wallpapers/mountains/mountains-4.webp.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
    build=1
    [[ ${1:-} == --no-build ]] && { build=0; shift; }
    WALL=$(realpath "${1:-$ROOT/../jantar-wallpapers/mountains/mountains-4.webp}") || exit 1
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-shots.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk/Projects" \
        "$SCRATCH/desk/Photos"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
image = "$WALL"
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if ((build)); then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-term \
            -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 OUT=$ROOT/docs/screenshots
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --wait 3 --timeout 40 \
        --script "$ROOT/tools/screenshots.sh"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
OUT=${OUT_DIR:-$(cd "$D/../../docs/screenshots" && pwd)}

# A terminal with a neutral prompt.
"$REL/jantar-term" --standalone -e env PS1='demo@jantar:~$ ' HOME=/tmp bash --norc --noprofile \
    >>"$D/term.log" 2>&1 &
sleep 1.5
$TI move 900 200 sleep 200 type 'uname -sr; echo $XDG_SESSION_DESKTOP' key Return sleep 600 >>"$D/ti.log" 2>&1
$TI move 1100 300 sleep 400 >>"$D/ti.log" 2>&1
shot "$OUT/desktop.png"

# The application menu, opened from the logo.
$TI move 30 700 sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
shot "$OUT/menu.png"
$TI key Escape sleep 400 >>"$D/ti.log" 2>&1
echo "PASS screenshots in $OUT" >>"$RESULT"
