#!/usr/bin/env bash
# The application menu's search: a calculation shows its result and Enter copies it, open
# windows are found by title and switched to (also a minimized one and one on another
# desktop), an application still comes before them, files of the home folder come last.
#
#   tools/scenarios/menu-search.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-menu-search.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications/sub" "$SCRATCH/state" "$SCRATCH/cache" "$SCRATCH/desk"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[panel]\nlength = "100%%"\n[panel.widget.launcher]\nsize = 32\n[panel.widget.pinned]\napps = []\n' >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    # Only our applications: no system directories.
    printf '[Desktop Entry]\nType=Application\nName=Zeta Launch Test\nGenericName=Test program\nExec=touch %s/launched\nCategories=Utility;\n' \
        "$SCRATCH" >"$SCRATCH/data/applications/sub/zeta.desktop"
    for n in Alpha Beta Gamma; do
        printf '[Desktop Entry]\nType=Application\nName=%s Editor\nExec=true\nCategories=Development;\n' "$n" \
            >"$SCRATCH/data/applications/$n.desktop"
    done
    printf '[Desktop Entry]\nType=Application\nName=Hidden\nExec=true\nNoDisplay=true\n' >"$SCRATCH/data/applications/hidden.desktop"
    # Our own home folder, and an xdg-open that only writes down what it got.
    mkdir -p "$SCRATCH/home/Dokumenty/Umowy" "$SCRATCH/home/.ukryte" "$SCRATCH/bin"
    touch "$SCRATCH/home/Dokumenty/Umowy/Umowa najmu 2026.pdf" "$SCRATCH/home/Dokumenty/Umowa o pracę.odt" \
        "$SCRATCH/home/Dokumenty/stara umowa.txt" "$SCRATCH/home/.ukryte/umowa.txt" "$SCRATCH/home/umowa.desktop"
    printf '#!/bin/sh\nprintf "%%s\\n" "$1" >>"%s/opened"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/xdg-open"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=en_US.UTF-8 SCRATCH \
        HOME=$SCRATCH/home PATH=$SCRATCH/bin:$PATH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 80 \
        --script "$ROOT/tools/scenarios/menu-search.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")

pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
shown() { grep -o 'application menu: [0-9]* shown' "$LOG" | tail -1 | grep -o '[0-9]*'; }


foot --app-id alpha --title "Raport roczny" sh -c 'sleep 80' >/dev/null 2>&1 &
sleep 0.6
foot --app-id zeta --title "Notatki Zeta" sh -c 'sleep 80' >/dev/null 2>&1 &
sleep 1.2
active() { grep 'windows: ' "$LOG" | tail -1 | grep -q "$1\]A"; }
search() { $TI move 40 700 key Shift_L sleep 400 click left sleep 700 type "$1" sleep 700 "${@:2}" >>"$D/ti.log" 2>&1; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }

# --- Calculator ---
search "(12+3)*7" sleep 700 & P=$!
sleep 2.4; shot "$D/menu-search-1-sum.png"; wait $P
$TI key Shift_L sleep 400 key Return sleep 500 >>"$D/ti.log" 2>&1
check "a calculation does not look for files" '! grep -q "file search" "$LOG"'
check "Enter copies the result" '[[ $(timeout 3 wl-paste -n) == 105 ]]'

# --- Windows ---
check "the newer window is active" 'active "Notatki Zeta"'
search raport key Return sleep 600
check "Enter switches to the window found" 'active "Raport roczny"'
# "Zeta Launch Test" and the window "Notatki Zeta": the application is first.
search zeta sleep 700 & P=$!
sleep 2.4; shot "$D/menu-search-2-window.png"; wait $P
check "an application and a window are found" 'grep -q "application menu: 2 shown for \"zeta\"" "$LOG"'
$TI key Shift_L sleep 400 key Down sleep 200 key Return sleep 600 >>"$D/ti.log" 2>&1
check "the second line is the window" 'active "Notatki Zeta" && [[ ! -e $SCRATCH/launched ]]'
search zeta key Return sleep 700
check "Enter alone starts the application" '[[ -e $SCRATCH/launched ]]'

# On another desktop (Ctrl+F2): switching goes there.
$TI key Shift_L sleep 400 key ctrl+F2 sleep 700 >>"$D/ti.log" 2>&1
search raport key Return sleep 900
shot "$D/menu-search-3-desktop.png"
check "a window of another desktop is switched to" 'active "Raport roczny"'

# --- Files ---
search umow sleep 900 & P=$!
sleep 2.8; shot "$D/menu-search-4-files.png"; wait $P
check "files and a folder are found, no hidden ones, no .desktop" 'grep -q "file search: 4 shown for \"umow\"" "$LOG"'
$TI key Shift_L sleep 400 key Escape sleep 200 key Escape sleep 400 >>"$D/ti.log" 2>&1
search "najmu 2026" sleep 500 key Return sleep 700
check "Enter opens the file" 'grep -qx "$SCRATCH/home/Dokumenty/Umowy/Umowa najmu 2026.pdf" "$SCRATCH/opened"'
printf 'files = false\n' >"$SCRATCH/files"
sed -i "/^size = 32/r $SCRATCH/files" "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 0.8
search stara sleep 900
check "turned off it finds no files" '! grep -q "file search: .*stara" "$LOG"'
check "no panics" '! grep -qi panicked "$LOG"'
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
kill %1 %2 2>/dev/null
