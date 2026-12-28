#!/usr/bin/env bash
# The desktop copy: `jantar-settings --export` and `--import` between two "computers" (two sets
# of XDG directories), then the "Desktop copy" page in headless labwc with a stand-in for the
# file chooser: save, look into the file, cancel, restore, the plugin works in the running shell.
#
#   tools/scenarios/backup.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
# Needs python3-gi.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-backup.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    for h in a b; do
        mkdir -p "$SCRATCH/$h"/{.config/jantar,.local/share/jantar/plugins,.local/share/applications,.local/state,desk}
        printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH/$h" >"$SCRATCH/$h/.config/user-dirs.dirs"
    done
    mkdir -p "$SCRATCH/out" "$SCRATCH/bin" "$SCRATCH/a/Pictures" "$SCRATCH/a/.local/share/jantar/plugins/hello" \
        "$SCRATCH/a/.local/share/jantar/plugin-data/hello"
    cat >"$SCRATCH/a/.config/jantar/jantar.toml" <<TOML
version = 1 # my desktop
[wallpaper]
mode = "single"
image = "~/Pictures/wall.png"
[panel]
size = 60
[term]
autostart = false
[plugins.hello]
password = "tajne-haslo"
TOML
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[term]\nautostart = false\n' \
        >"$SCRATCH/b/.config/jantar/jantar.toml"
    cp "$ROOT/docs/screenshots/panel.png" "$SCRATCH/a/Pictures/wall.png" 2>/dev/null ||
        cp "$(ls "$ROOT"/docs/screenshots/*.png | head -1)" "$SCRATCH/a/Pictures/wall.png"
    printf 'jantar.log("hello from the copy")\n' >"$SCRATCH/a/.local/share/jantar/plugins/hello/plugin.lua"
    echo note >"$SCRATCH/a/.local/share/jantar/plugin-data/hello/main"
    printf '[Desktop Entry]\nType=Application\nName=Zebra\nExec=zebra\n' >"$SCRATCH/a/.local/share/applications/zebra.desktop"
    printf '#!/bin/sh\nexit 0\n' >"$SCRATCH/bin/gsettings"
    chmod +x "$SCRATCH/bin/gsettings"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export HOME=$SCRATCH/b XDG_CONFIG_HOME=$SCRATCH/b/.config XDG_DATA_HOME=$SCRATCH/b/.local/share XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/b/.local/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 45 --script "$ROOT/tools/scenarios/backup.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
HERE=${BASH_SOURCE[0]%/*}
A=$SCRATCH/a B=$SCRATCH/b
TOML=$B/.config/jantar/jantar.toml
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
click() { ti move "$1" "$2" sleep 200 click left sleep 900; }
on() { # on a|b ARGS: jantar-settings on that computer
    local h=$SCRATCH/$1
    shift
    HOME=$h XDG_CONFIG_HOME=$h/.config XDG_DATA_HOME=$h/.local/share XDG_STATE_HOME=$h/.local/state "$REL/jantar-settings" "$@"
}

# The command line: from a to b.
on a --export "$SCRATCH/out" >"$D/export.txt" 2>&1
COPY=$(head -1 "$D/export.txt")
check "a copy is written ($(basename "$COPY"))" '[[ -s $COPY && $(stat -c %a "$COPY") == 600 ]]'
tar tzf "$COPY" >"$D/list.txt" 2>&1
check "settings, plugin, its data, the picture, programs" \
    '[[ $(grep -cE "^(jantar.toml|programs.toml|plugins/hello/plugin.lua|plugin-data/hello/main|wallpapers/Pictures/wall.png)$" "$D/list.txt") == 5 ]]'
check "no password in it" '! tar xzOf "$COPY" | grep -aq tajne-haslo && grep -q "plugins.hello.password" "$D/export.txt"'
check "a file that is not a copy is refused" '! on b --import "$A/Pictures/wall.png" 2>/dev/null && grep -q 14243a "$TOML"'

# The page.
GIO_USE_VFS=local python3 "$HERE/fake-portal.py" "$D/portal.log" "$SCRATCH/out" "$COPY" "$COPY" >"$D/portal.err" 2>&1 &
PORTAL=$!
on b --page backup >"$D/settings.log" 2>&1 &
SP=$!
ti move 5 5 sleep 300 # warm up the virtual pointer
sleep 2
shot "$D/backup-1.png"
# Places at 1280x720, tied to the page's spacing.
click 540 250
sleep 1
shot "$D/backup-2-saved.png"
check "the page saves a copy too" '[[ $(ls "$SCRATCH/out" | wc -l) == 2 ]]'
click 690 250
sleep 1
shot "$D/backup-3-asking.png"
check "only the copies are offered" 'grep -q "tar.gz" "$D/portal.log"'
check "looking changes nothing" 'grep -q 14243a "$TOML" && [[ ! -e $B/Pictures ]]'
click 600 480
shot "$D/backup-4-cancelled.png"
click 690 250
sleep 1
click 510 480
sleep 1.5
shot "$D/backup-5-restored.png"
check "the settings are here" 'grep -q "my desktop" "$TOML" && grep -q "size = 60" "$TOML"'
check "the picture, the plugin and its data" \
    'cmp -s "$A/Pictures/wall.png" "$B/Pictures/wall.png" && [[ -f $B/.local/share/jantar/plugins/hello/plugin.lua && $(cat "$B/.local/share/jantar/plugin-data/hello/main") == note ]]'
BEFORE=$(ls "$B"/.local/state/jantar/before-restore-*.tar.gz 2>/dev/null | head -1)
check "the shell shows the picture" '! grep -q "cannot show" "$LOG"'
check "what was before is kept" 'tar xzOf "$BEFORE" jantar.toml | grep -q 14243a'
check "nothing is left behind" '! ls -A "$B/.local/share/jantar" | grep -q restore'
check "the window still runs" 'kill -0 $SP 2>/dev/null && ! grep -q panicked "$D/settings.log"'
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
on b --import "$BEFORE" >"$D/import.txt" 2>&1
check "and can be brought back" 'grep -q 14243a "$TOML" && ! grep -q "my desktop" "$TOML"'
check "the shell runs" '"$BIN" msg version >/dev/null 2>&1'
kill "$PORTAL" 2>/dev/null || true
