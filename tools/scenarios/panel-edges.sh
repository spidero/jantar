#!/usr/bin/env bash
# The default panel moved to every edge while the shell runs (bottom, top, left, right):
# the bar stays at the screen edge, the launcher's logo reaches toward the middle, and a
# click on the logo opens the application menu next to it.
#
#   tools/scenarios/panel-edges.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-edges.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/base.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#3a5a7a"
TOML
    cp "$SCRATCH/base.toml" "$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 45 \
        --script "$ROOT/tools/scenarios/panel-edges.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh). The default panel: 95% long, 40 px thick, the
# logo 16 px beyond the bar on the inner side.
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# The panel's color on the screenshot at x,y (the bar), and not at the room's place.
is_bar() { python3 -c '
import struct, sys, zlib
def pixel(path, x, y):
    data = open(path, "rb").read()
    w, h, depth, ctype = struct.unpack(">IIBB", data[16:26])
    idat, i = b"", 8
    while i < len(data):
        n, = struct.unpack(">I", data[i:i+4]); t = data[i+4:i+8]
        if t == b"IDAT": idat += data[i+8:i+8+n]
        i += 12 + n
    raw = zlib.decompress(idat); bpp = 4 if ctype == 6 else 3; stride = w * bpp
    prev, rows, p = bytearray(stride), [], 0
    for _ in range(h):
        f = raw[p]; line = bytearray(raw[p+1:p+1+stride]); p += 1 + stride
        for k in range(stride):
            a = line[k-bpp] if k >= bpp else 0; b = prev[k]; c = prev[k-bpp] if k >= bpp else 0
            if f == 1: line[k] = (line[k] + a) & 255
            elif f == 2: line[k] = (line[k] + b) & 255
            elif f == 3: line[k] = (line[k] + (a + b) // 2) & 255
            elif f == 4:
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                line[k] = (line[k] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append(line); prev = line
    return tuple(rows[y][x*bpp:x*bpp+3])
r, g, b = pixel(sys.argv[1], int(sys.argv[2]), int(sys.argv[3]))
sys.exit(0 if r > 150 and g > 150 and b > 150 else 1)
' "$@"; }

$TI move 640 360 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
# edge, a point on the bar next to the screen edge, the logo (on the bar).
while read -r edge bx by lx ly; do
    { cat "$SCRATCH/base.toml"; printf '[panel]\nedge = "%s"\n' "$edge"; } >"$TOML.tmp"
    mv "$TOML.tmp" "$TOML"
    sleep 1.5
    shot "$D/edges-$edge.png"
    check "$edge: the bar is at the screen edge" 'is_bar "$D/edges-$edge.png" $bx $by'
    opened=$(grep -c "application menu opened" "$LOG")
    closed=$(grep -c "application menu closed$" "$LOG")
    $TI move "$lx" "$ly" click left sleep 800 >>"$D/ti.log" 2>&1
    shot "$D/edges-$edge-menu.png"
    check "$edge: the logo opens the menu" '[[ $(grep -c "application menu opened" "$LOG") -gt $opened ]]'
    # The logo again closes the menu (a click elsewhere could start a program from it).
    $TI move "$lx" "$ly" click left sleep 500 >>"$D/ti.log" 2>&1
    check "$edge: the logo closes the menu" '[[ $(grep -c "application menu closed$" "$LOG") -gt $closed ]]'
done <<'EDGES'
bottom 640 717 68 700
top 640 2 68 20
left 2 360 20 52
right 1277 360 1260 52
EDGES
check "shell still runs" 'kill -0 $P 2>/dev/null'
