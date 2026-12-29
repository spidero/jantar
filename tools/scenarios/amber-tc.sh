#!/usr/bin/env bash
# amber's things known from Total Commander: the icon view with thumbnails (Alt+I), the keys
# (F2 reads again, Shift+F6 renames, F10 the menu), the search form (size, regular
# expressions), renaming many with find and replace, two files compared, encodings and hex
# in the viewer, own shortcuts ([amber.keys] and the window that changes them). Works only
# in a scratch folder.
#
#   tools/scenarios/amber-tc.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-tc-*.png next
# to it; exit status 1 on a failure.
set -uo pipefail
if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-tc.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/cache" "$SCRATCH/home/Obrazy/Album" "$SCRATCH/home/Teksty"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#3a5a7a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
[amber]
sidebar = false
confirm_quit = false    # Ctrl+Q quits at once
[amber.keys]
compare_files = "Ctrl+Shift+C"
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    H=$SCRATCH/home
    python3 -I - "$H/Obrazy" <<'PY'
import struct, sys, zlib
def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
for n in range(30):
    w, h = (480, 300) if n % 3 else (300, 480)
    a, b, c = 40 + n * 7 % 200, 90 + n * 31 % 150, 60 + n * 53 % 180
    rows = b"".join(b"\0" + b"".join(
        bytes(((a + x // 4) % 256, (b + y // 3) % 256, c)) for x in range(w)) for y in range(h))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) \
        + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    open(f"{sys.argv[1]}/IMG_{n:02} widok z gory.png", "wb").write(png)
PY
    printf 'not a picture' >"$H/Obrazy/zepsuty.jpg"
    printf 'Za\xbf\xf3\xb3\xe6 g\xea\x9cl\xb9 ja\x9f\xf1\r\n' >"$H/Teksty/windows.txt"
    seq -f 'wiersz %g' 1 60 >"$H/Teksty/a1.txt"
    sed -e 's/^wiersz 20$/inny dwudziesty/' -e '/^wiersz 40$/d' "$H/Teksty/a1.txt" >"$H/Teksty/a2.txt"
    head -c 50000 /dev/zero >"$H/Teksty/duzy.bin"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        HOME=$SCRATCH/home JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-tc.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
CONF=$SCRATCH/config/jantar/jantar.toml
AL=$D/amber-tc.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
last() { grep "$1" "$AL" | tail -1; }

: >"$AL"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
"$REL/jantar-amber" "$H/Obrazy" "$H/Teksty" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# --- Icons and thumbnails ---
keys key alt+i sleep 1500
shot "$D/amber-tc-1-icons.png"
made() { find "$SCRATCH/cache/thumbnails" -name '*.png' | wc -l; }
FIRST=$(made)
check "thumbnails of what is shown, not of all" '((FIRST >= 4 && FIRST < 30))'
check "thumbnails are the user's own" '[[ -z $(find "$SCRATCH/cache/thumbnails" -type f ! -perm 600) ]]'
keys key End sleep 1500
shot "$D/amber-tc-2-icons-end.png"
check "more after scrolling" '(($(made) > FIRST))'
# "..", Album, IMG_00: two to the right of the first one. F2 only reads the folders again.
keys key Home key Right key Right key F2 sleep 300 key shift+F6 sleep 300 key ctrl+u \
    type "pierwszy.png" key Return sleep 600
check "Right moves, Shift+F6 renames" '[[ -f $H/Obrazy/pierwszy.png && ! -e "$H/Obrazy/IMG_00 widok z gory.png" ]]'

# --- F10 is the menu ---
keys key F10 sleep 300 key Left key Left sleep 300
shot "$D/amber-tc-3-menu.png"
keys key Escape sleep 200
check "F10 does not quit" 'kill -0 $A 2>/dev/null'

# --- Renaming many: "widok z gory" becomes "Tatry", in capitals ---
keys key ctrl+a key ctrl+m sleep 300 key Tab type " widok z (g)ory" key Tab type "-Tatry-\$1" \
    key Tab key space key Tab key Right key Right sleep 300
shot "$D/amber-tc-4-rename.png"
keys key Return sleep 900
check "find, replace and capitals" '[[ -f $H/Obrazy/IMG_07-TATRY-G.PNG && -d $H/Obrazy/ALBUM ]]'

# --- The search form ---
keys key Tab key alt+F7 sleep 300 key Tab key Tab type "x" sleep 300
shot "$D/amber-tc-5-search-wrong.png"
keys key Return sleep 300 key BackSpace type "40 kB" key Return sleep 900
check "larger than 40 kB: one file" 'last "search:.* found" | grep -q "search: 1 found"'
shot "$D/amber-tc-6-found.png"
keys key BackSpace sleep 300 key alt+F7 sleep 300 key ctrl+u type "^a[12]\\.txt\$" key Tab key Tab key ctrl+u \
    key Tab key Tab type "1d" key Tab key Tab key space key Return sleep 900
check "a regular expression, since yesterday" 'last "search:.* found" | grep -q "search: 2 found"'
keys key BackSpace sleep 300

# --- Two files compared, with a shortcut of our own ---
keys key Home key Down key Insert key Insert sleep 200 key ctrl+shift+c sleep 900
check "compared" 'grep -q "compared: 2 differences" "$AL"'
shot "$D/amber-tc-7-compare.png"
keys key n sleep 200
shot "$D/amber-tc-8-compare-next.png"
keys key Escape sleep 200

# --- The viewer: a Windows text, then hex ---
keys key End key F3 sleep 400
shot "$D/amber-tc-9-cp1250.png"
keys key s sleep 200 key a sleep 200 key 3 sleep 300
check "encodings and hex" 'grep -q "viewer: Text(Some(Cp852))" "$AL" && last "viewer:" | grep -q "Hex, None"'
shot "$D/amber-tc-10-hex.png"
keys key Escape sleep 200

# --- Changing shortcuts: the second command (Open with) gets F2, which was Reload's ---
keys key F10 sleep 200 key Left key Down key Return sleep 400 key Down key Return sleep 200
shot "$D/amber-tc-11-shortcuts.png"
keys key F2 sleep 500
shot "$D/amber-tc-12-shortcut-set.png"
check "kept in the settings" 'grep -q "^open_with = \"F2\"" "$CONF"'
keys key BackSpace sleep 400 key Escape sleep 200
check "the usual one again" '! grep -q "^open_with" "$CONF"'

keys key ctrl+q sleep 600
check "Ctrl+Q quits" '! kill -0 $A 2>/dev/null'
check "the icon view is remembered" 'grep -q "^icons L" "$XDG_STATE_HOME/jantar/amber-tabs"'
check "no panic" '! grep -qi "panicked" "$AL"'
