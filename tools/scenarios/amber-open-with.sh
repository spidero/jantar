#!/usr/bin/env bash
# amber's "Open with…" (Shift+Enter, the File menu, the context menu): the programs that
# open the file's type, the default first; another one picked and made the default
# (mimeapps.list); a typed command (%f), also made the default through a hidden desktop
# file of its own; the properties naming the program. Dummy programs and desktop files
# only, in a scratch home: no real program is started.
#
#   tools/scenarios/amber-open-with.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-with-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-with.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Obrazy" "$SCRATCH/sys" "$SCRATCH/bin"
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
sidebar = false         # the clicks below are measured without it
confirm_quit = false    # Ctrl+Q quits at once
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '[Default Applications]\nimage/png=view.desktop;\n' >"$SCRATCH/config/mimeapps.list"
    # Only the system's icons and file types: its programs stay out of the list.
    for d in icons mime pixmaps; do
        [[ -e /usr/share/$d ]] && ln -s "/usr/share/$d" "$SCRATCH/sys/$d"
    done
    # Dummy programs: they only write down how they were started.
    for p in fake-view fake-paint fake-edit mytool xdg-open; do
        printf '#!/bin/sh\necho "%s $*" >>"%s/ran.log"\n' "$p" "$SCRATCH" >"$SCRATCH/bin/$p"
        chmod +x "$SCRATCH/bin/$p"
    done
    app() {
        printf '[Desktop Entry]\nType=Application\nName=%s\nIcon=%s\nExec=%s\nMimeType=%s\n' \
            "$2" "$3" "$4" "$5" >"$SCRATCH/data/applications/$1.desktop"
    }
    app view "Podgląd obrazów" image-x-generic "fake-view %f" "image/png;image/jpeg;"
    app paint "Malarz" applications-graphics "fake-paint --new %U" "image/*;"
    app edit "Notatnik" accessories-text-editor "fake-edit %F" "text/plain;"
    H=$SCRATCH/home
    printf 'P' >"$H/zdjęcie.png"
    printf 'Lista\n' >"$H/notatki.txt"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/sys JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        HOME=$SCRATCH/home PATH=$SCRATCH/bin:$PATH \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-open-with.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
RAN=$SCRATCH/ran.log
LIST=$SCRATCH/config/mimeapps.list
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# Escape from the start of the panel, then the quick search to `name`.
to() { keys key Escape sleep 100 key Home sleep 100 type "$1" sleep 300 key Escape sleep 200; }
ran() { grep -qxF "$1" "$RAN" 2>/dev/null; }

: >"$D/amber-with.log"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Obrazy" >>"$D/amber-with.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# The list: the programs for image/png, the default first.
to zdj
keys key shift+Return sleep 600
shot "$D/amber-with-1-list.png"
keys key Return sleep 600
check "Enter opens with the default" 'ran "fake-view $H/zdjęcie.png"'

# Another one, made the default.
keys key shift+Return sleep 500 key Down sleep 200 key ctrl+space sleep 300
shot "$D/amber-with-2-always.png"
keys key Return sleep 600
check "the picked program gets a file:// link" 'ran "fake-paint --new file://$H/zdj%C4%99cie.png"'
check "it becomes the default" 'grep -qx "image/png=paint.desktop;" "$LIST"'

# Typing searches all programs.
keys key shift+Return sleep 500 type "notat" sleep 400
shot "$D/amber-with-3-search.png"
keys key Escape sleep 300

# A typed command: the file where %f is.
keys key shift+Return sleep 500 type "mytool -x %f --end" sleep 400
shot "$D/amber-with-4-command.png"
keys key Return sleep 600
check "a typed command runs with the file" 'ran "mytool -x $H/zdjęcie.png --end"'
check "a typed command once is no default" 'grep -qx "image/png=paint.desktop;" "$LIST"'

# A typed command made the default: a hidden desktop file of its own.
keys key shift+Return sleep 500 type "mytool" sleep 200 key ctrl+space sleep 200 key Return sleep 600
check "the file goes at the end without %f" 'ran "mytool $H/zdjęcie.png"'
check "the typed command becomes the default" 'grep -qx "image/png=amber-mytool.desktop;" "$LIST"'
check "its desktop file is hidden and takes %f" \
    'grep -qx "Exec=mytool %f" "$SCRATCH/data/applications/amber-mytool.desktop" &&
     grep -qx "NoDisplay=true" "$SCRATCH/data/applications/amber-mytool.desktop"'

# The properties name the program; "Change program…" opens the list.
keys key alt+Return sleep 600
shot "$D/amber-with-5-properties.png"
keys key Left sleep 200 key Return sleep 500
shot "$D/amber-with-6-change.png"
keys key Escape sleep 300

# A text file: its editor listed, Shift+Enter in the File menu and the context menu.
to notat
keys key F9 sleep 400
shot "$D/amber-with-7-menu.png"
keys key Escape sleep 300
keys key shift+Return sleep 500 key Return sleep 600
check "a text file opens in the text editor" 'ran "fake-edit $H/notatki.txt"'

keys key ctrl+q sleep 500
sleep 0.5
check "amber closed" '! kill -0 $A 2>/dev/null'
check "xdg-open never used" '! grep -q "^xdg-open" "$RAN" 2>/dev/null'
check "no warnings" '! grep -q "WARN" "$D/amber-with.log"'
