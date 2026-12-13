#!/usr/bin/env bash
# The "Default applications" and "Date and time" pages of jantar-settings in headless labwc:
# the default browser comes from the system's mimeapps.list, choosing another one writes
# the user's ~/.config/mimeapps.list (only the types it opens), other lines stay; the date
# and time page shows the system's zone (read only: nothing is changed on this computer).
#
#   tools/scenarios/default-apps.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-defaults.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/sys/applications" "$SCRATCH/etc"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    app() {
        printf '[Desktop Entry]\nType=Application\nName=%s\nExec=true %%U\nMimeType=%s\n' "$2" "$3" \
            >"$SCRATCH/sys/applications/$1.desktop"
    }
    app amberfox "Amberfox" "x-scheme-handler/http;x-scheme-handler/https;text/html;"
    app ladybrowse "Ladybrowse" "x-scheme-handler/http;text/html;"
    app inkpost "Inkpost" "x-scheme-handler/mailto;"
    app notepad "Notepad" "text/plain;"
    app tunes "Tunes" "audio/mpeg;audio/flac;"
    app movies "Movies" "video/mp4;video/webm;"
    app pictures "Pictures" "image/png;image/jpeg;"
    app papers "Papers" "application/pdf;"
    printf '[Default Applications]\nx-scheme-handler/http=amberfox.desktop;\ntext/plain=notepad.desktop\n' \
        >"$SCRATCH/etc/mimeapps.list"
    printf '[Added Associations]\ntext/plain=notepad.desktop;\n' >"$SCRATCH/config/mimeapps.list"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/sys \
        XDG_CONFIG_DIRS=$SCRATCH/etc XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-en_US.UTF-8} SCRATCH \
        JANTAR_LOG=debug
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/default-apps.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
LIST=$SCRATCH/config/mimeapps.list

"$REL/jantar-settings" --page default-apps >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 2.5
shot "$D/defaults-1.png"
check "page runs" 'kill -0 $SP 2>/dev/null'

# The browser list: choose Ladybrowse.
$TI move 816 143 sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
shot "$D/defaults-list.png"
read -r ly < <(python3 -I - "$D/defaults-list.png" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
# The open list: rows below the box; the second entry's middle.
rows = [y for y in range(160, 260) if sum(sum(im.getpixel((x, y))) < 300 for x in range(665, 760)) > 3]
groups = []
for y in rows:
    if groups and y - groups[-1][-1] <= 2:
        groups[-1].append(y)
    else:
        groups.append([y])
print(sum(groups[1]) // len(groups[1]) if len(groups) > 1 else 0)
PY
)
check "the list shows both browsers (second at y $ly)" "[[ ${ly:-0} -gt 160 ]]"
$TI move 760 "${ly:-200}" sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
shot "$D/defaults-2.png"
check "the choice is written to mimeapps.list" "grep -qx 'x-scheme-handler/http=ladybrowse.desktop;' '$LIST' && grep -qx 'text/html=ladybrowse.desktop;' '$LIST'"
check "only the types it opens (not https)" "! grep -q '^x-scheme-handler/https=' '$LIST'"
check "other lines stay" "grep -q '^\[Added Associations\]' '$LIST' && grep -qx 'text/plain=notepad.desktop;' '$LIST'"
cp "$LIST" "$D/mimeapps.list"

# The date and time page: the system's zone (read only).
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
"$REL/jantar-settings" --page clock >"$D/settings-clock.log" 2>&1 &
SP=$!
sleep 2.5
shot "$D/datetime.png"
check "the clock page runs" 'kill -0 $SP 2>/dev/null'
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
check "no panic" '! grep -q "panicked" "$LOG" "$D/settings.log" "$D/settings-clock.log"'
