#!/usr/bin/env bash
# Wallpaper checks in headless labwc: color, image, broken image, slideshow steps
# (including a quick next + prev), crossfade on and off. Each check compares one pixel
# with the expected color and writes PASS/FAIL lines to target/run-nested/result.txt.
#
# Wallpaper sets: the automatic choice, a named set, a missing set, a folder over a set, and
# a set installed while the slideshow runs.
#
#   tools/scenarios/wallpaper.sh [--no-build]
#
# Run directly: it makes a scratch XDG_CONFIG_HOME with solid-color PNGs, then starts
# tools/run-nested.sh with itself as the --script (your own configuration is not touched).
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    # Outside labwc: prepare and start.
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-wallpaper.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/pics" "$SCRATCH/bad" "$SCRATCH/nopics" \
        "$SCRATCH/data/jantar/wallpapers/amber" "$SCRATCH/data/jantar/wallpapers/other"
    # The desktop in the scratch folder, not the real one (its icons would take clicks).
    mkdir -p "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    python3 - "$SCRATCH/pics" <<'PY'
import struct, sys, zlib
def png(path, rgb, w=64, h=36):
    raw = b"".join(b"\0" + bytes(rgb) * w for _ in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    data += chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    open(path, "wb").write(data)
d = sys.argv[1]
png(f"{d}/a-red.png", (200, 30, 30))
png(f"{d}/b-green.png", (30, 200, 30))
png(f"{d}/c-blue.png", (30, 30, 200))
open(f"{d}/../bad/broken.png", "w").write("not an image\n")
sets = f"{d}/../data/jantar/wallpapers"
png(f"{sets}/amber/1.png", (120, 30, 160))
png(f"{sets}/other/1.png", (200, 200, 30))
png(f"{d}/../cyan.png", (30, 200, 200))
open(f"{sets}/other/set.toml", "w").write('name = "Other"\n[names]\npl = "Inny"\n')
PY
    printf 'version = 1\n[term]\nautostart = false\n[desktop]\nicons = false\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n' >"$SCRATCH/config/jantar/jantar.toml"
    # Sets only from the scratch data directory; an empty pictures folder (no Tapety).
    export XDG_CONFIG_HOME=$SCRATCH/config JANTAR_TEST_PICS=$SCRATCH/pics \
        XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none:/usr/share XDG_PICTURES_DIR=$SCRATCH/nopics
    BUILD=(--release)
    [[ ${1:-} == --no-build ]] && BUILD+=(--no-build)
    "$ROOT/tools/run-nested.sh" "${BUILD[@]}" --headless --script "$ROOT/tools/scenarios/wallpaper.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh): $BIN, $LOG, $RESULT, shot() are set.
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
PICS=$JANTAR_TEST_PICS

pixel() { grim -g "640,300 1x1" -t ppm - | tail -c 3 | od -An -tu1 | xargs; }

# Wait up to 3 s for the pixel to become `want` ("r g b").
expect() {
    local what=$1 want=$2 got=""
    for _ in $(seq 30); do
        got=$(pixel)
        [[ $got == "$want" ]] && { echo "PASS $what" >>"$RESULT"; return; }
        sleep 0.1
    done
    echo "FAIL $what: pixel $got, expected $want" >>"$RESULT"
}

# Replace the configuration and wait until the shell has reloaded it.
config() {
    local n
    n=$(grep -c 'reloading configuration' "$LOG")
    # The terminal and the desktop icons stay off: they would cover the checked pixel.
    printf 'version = 1\n[term]\nautostart = false\n[desktop]\nicons = false\n%s\n' "$1" >"$CONF.tmp" && mv "$CONF.tmp" "$CONF"
    for _ in $(seq 30); do
        (($(grep -c 'reloading configuration' "$LOG") > n)) && return
        sleep 0.1
    done
    echo "FAIL configuration was not reloaded" >>"$RESULT"
}

RED="200 30 30" GREEN="30 200 30" BLUE="30 30 200" NAVY="20 36 58" AMBER="58 44 30"

expect "color at start" "$NAVY"

config "[wallpaper]
mode = \"single\"
color = \"#14243a\"
image = \"$PICS/b-green.png\""
expect "single image" "$GREEN"

config "[wallpaper]
mode = \"single\"
color = \"#3a2c1e\"
image = \"$PICS/../bad/broken.png\""
expect "broken image shows the color" "$AMBER"
grep -q 'wallpaper: cannot show' "$LOG" && echo "PASS broken image is logged" >>"$RESULT" \
    || echo "FAIL broken image is not logged" >>"$RESULT"

SLIDES="[wallpaper]
mode = \"slideshow\"
color = \"#14243a\"
[wallpaper.slideshow]
dir = \"$PICS\"
interval = \"1h\"
shuffle = false"

config "$SLIDES
transition = \"none\""
expect "slideshow starts at the first image" "$RED"
"$BIN" msg wallpaper-next >/dev/null
expect "next without crossfade" "$GREEN"
# Next and back at once: the late result for the blue image must not replace green.
"$BIN" msg wallpaper-next >/dev/null; "$BIN" msg wallpaper-prev >/dev/null
sleep 0.5
expect "next + prev at once stays" "$GREEN"

config "$SLIDES
transition = \"crossfade\"
transition_ms = 300"
"$BIN" msg wallpaper-next >/dev/null
expect "next with crossfade" "$BLUE"

PURPLE="120 30 160" YELLOW="200 200 30" CYAN="30 200 200"
SETS=$XDG_DATA_HOME/jantar/wallpapers
set_config() {
    config "[wallpaper]
mode = \"slideshow\"
color = \"#14243a\"
[wallpaper.slideshow]
transition = \"none\"
shuffle = false
interval = \"${3:-1h}\"
dir = \"$1\"
set = \"$2\""
}
set_config "" ""
expect "no set named: the default set (amber)" "$PURPLE"
set_config "" "other"
expect "a named set" "$YELLOW"
set_config "" "missing"
expect "a missing set falls back to the default" "$PURPLE"
set_config "$PICS" "other"
expect "a folder wins over the set" "$RED"
set_config "" "later" "1s"
expect "a set not installed yet: the default meanwhile" "$PURPLE"
mkdir -p "$SETS/later" && cp "$PICS/../cyan.png" "$SETS/later/1.png"
expect "a set installed while running is picked up" "$CYAN"

config "[wallpaper]
mode = \"single\"
color = \"#14243a\""
expect "back to the color" "$NAVY"

kill -0 "$P" 2>/dev/null && echo "PASS shell still running" >>"$RESULT" \
    || echo "FAIL shell exited" >>"$RESULT"
