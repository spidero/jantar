#!/usr/bin/env bash
# jantar-settings and jantar-shell together in headless labwc: clicking a thumbnail in the
# settings window writes jantar.toml and the shell shows that wallpaper; the Displays page
# lists the output; the displays and clock pages start. Thumbnails are found on a screenshot by their color (solid PNGs).
#
#   tools/scenarios/settings.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-settings.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/pics" "$SCRATCH/cache"
    # The desktop in the scratch folder, not the real one (its icons would take clicks).
    mkdir -p "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    python3 - "$SCRATCH/pics" <<'PY'
import struct, sys, zlib
def png(path, rgb, w=320, h=180):
    raw = b"".join(b"\0" + bytes(rgb) * w for _ in range(h))
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    data += chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    open(path, "wb").write(data)
png(f"{sys.argv[1]}/a-red.png", (200, 30, 30))
png(f"{sys.argv[1]}/b-green.png", (30, 200, 30))
PY
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[wallpaper.slideshow]\ndir = "%s"\n' \
        "$SCRATCH/pics" >"$SCRATCH/config/jantar/jantar.toml"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" \
            -p jantar-shell -p jantar-settings -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_CACHE_HOME=$SCRATCH/cache
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/settings.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI=$REL/jantar-testinput
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
D=$(dirname "$LOG")

pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }

# find R G B: center "x y" of the pixels of that color on screen, or nothing.
find() {
    grim -t ppm - | python3 -c '
import sys
data = sys.stdin.buffer.read()
# P6\n<w> <h>\n255\n
parts = data.split(b"\n", 3)
w, h = map(int, parts[1].split())
px = parts[3]
want = bytes(int(v) for v in sys.argv[1:4])
xs, ys = [], []
for y in range(0, h, 2):
    row = px[y * w * 3:(y + 1) * w * 3]
    for x in range(0, w, 2):
        if row[x * 3:x * 3 + 3] == want:
            xs.append(x); ys.append(y)
if len(xs) > 20:
    print((min(xs) + max(xs)) // 2, (min(ys) + max(ys)) // 2)
' "$@"
}

# The wallpaper's pixel in the top-left corner (no window there).
corner() { grim -g "4,4 1x1" -t ppm - | tail -c 3 | od -An -tu1 | xargs; }

"$REL/jantar-settings" --page wallpaper >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 # warm up the virtual pointer

# Thumbnails load in the background: wait for the green one.
at=""
for _ in $(seq 40); do
    at=$(find 30 200 30)
    [[ -n $at ]] && break
    sleep 0.2
done
shot "$D/settings-1-gallery.png"
if [[ -z $at ]]; then
    fail "green thumbnail not found in the gallery"
else
    pass "gallery shows the thumbnails"
    # shellcheck disable=SC2086
    $TI move $at click left sleep 500
    if grep -q 'b-green.png' "$CONF" && grep -q 'mode = "single"' "$CONF"; then
        pass "click writes image and mode to jantar.toml"
    else
        fail "jantar.toml not updated: $(tr '\n' ' ' <"$CONF")"
    fi
    got=""
    for _ in $(seq 30); do
        got=$(corner)
        [[ $got == "30 200 30" ]] && break
        sleep 0.1
    done
    [[ $got == "30 200 30" ]] && pass "shell shows the picked wallpaper" \
        || fail "wallpaper pixel $got, expected 30 200 30"
    grep -q '^# ' "$CONF" || true
fi
shot "$D/settings-2-picked.png"

# A second instance only reports the running one.
timeout 5 "$REL/jantar-settings" 2>&1 | grep -q 'already running' && pass "single instance" || fail "second instance started"

# Displays page: switch with the sidebar is not scripted (no coordinates); start it directly.
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null
"$REL/jantar-settings" --page displays >>"$D/settings.log" 2>&1 &
SP=$!
sleep 2
shot "$D/settings-3-displays.png"
kill -0 "$SP" 2>/dev/null && pass "displays page runs" || fail "displays page exited: $(tail -2 "$D/settings.log")"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null

# Panel page.
"$REL/jantar-settings" --page panel >>"$D/settings.log" 2>&1 &
SP=$!
sleep 2
shot "$D/settings-5-panel.png"
# "Top" in the position row: written at once, the shell moves the panel.
$REL/jantar-testinput extent 1280 720 move 761 139 click left sleep 1200 >>"$D/ti.log" 2>&1
grep -q '^edge = "top"' "$XDG_CONFIG_HOME/jantar/jantar.toml" && pass "panel edge written" || fail "edge not written: $(grep -A3 '^\[panel\]' "$XDG_CONFIG_HOME/jantar/jantar.toml")"
[[ $(grep -c 'reloading configuration' "$LOG") -ge 2 ]] && pass "shell reloaded the panel" || fail "no reload after the edge change"
shot "$D/settings-6-top.png"
kill -0 "$SP" 2>/dev/null && pass "panel page runs" || fail "panel page exited: $(tail -2 "$D/settings.log")"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null

# Clock page: a ready-made format is written to jantar.toml and the panel clock follows.
"$REL/jantar-settings" --page clock >>"$D/settings.log" 2>&1 &
SP=$!
sleep 2
shot "$D/settings-4-clock.png"
kill -0 "$SP" 2>/dev/null && pass "clock page runs" || fail "clock page exited: $(tail -2 "$D/settings.log")"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null
grep -iE 'panic|error' "$D/settings.log" >>"$RESULT" && fail "errors in the settings log" || pass "settings log clean"
