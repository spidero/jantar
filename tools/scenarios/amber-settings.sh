#!/usr/bin/env bash
# The "Amber" settings page and amber following [amber] of jantar.toml while it is open:
# hidden files and sorting, no question before the Trash, one panel, and the tabs of the
# last session opened again; a server amber connected to forgotten. Works only in a scratch folder.
#
#   tools/scenarios/amber-settings.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt, screenshots amber-settings-*.png
# next to it; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-settings.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Dokumenty" "$SCRATCH/home/Obrazy" "$SCRATCH/home/Muzyka"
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
confirm_quit = false
servers = ["sftp://ola@nas/srv", "smb://nas/foto"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    H=$SCRATCH/home
    printf 'Lista zakupów\n' >"$H/notatki.txt"
    head -c 48000 /dev/zero >"$H/raport-2026.pdf"
    head -c 2400000 /dev/zero >"$H/zdjecie-gory.jpg"
    head -c 980 /dev/zero >"$H/skrypt.sh"
    printf '[x]\n' >"$H/.ukryty"
    for f in budzet.ods umowa.odt; do head -c 23000 /dev/zero >"$H/Dokumenty/$f"; done
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH HOME=$SCRATCH/home \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-settings.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# Replace the file the way the settings do (a new file renamed over the old one).
amber_toml() {
    { sed '/^\[amber\]/,$d' "$TOML"; printf '[amber]\nsidebar = false\nconfirm_quit = false\n%s\n' "$1"; } >"$TOML.new" && mv "$TOML.new" "$TOML"
}

: >"$D/amber-settings.log"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

# The settings page.
"$REL/jantar-settings" --page amber >"$D/settings.log" 2>&1 &
S=$!
sleep 2.5
shot "$D/amber-settings-1-page.png"

# A click on "show hidden files" writes it at once.
$TI move 483 176 sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
check "settings write hidden = true" 'grep -q "^hidden = true" "$TOML"'
# The archive programs, further down: 7z found or not, the packages to install.
$TI move 700 400 sleep 200 scroll 10 sleep 600 >>"$D/ti.log" 2>&1
shot "$D/amber-settings-7-archivers.png"
# The servers amber connected to, at the end: the first one forgotten.
$TI move 700 400 sleep 200 scroll 10 sleep 600 >>"$D/ti.log" 2>&1
shot "$D/amber-settings-8-servers.png"
$TI move 945 514 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
check "Forget takes a server out of [amber] servers" 'grep -q "^servers = \\[\"smb://nas/foto\"\\]" "$TOML"'
$TI move 700 400 sleep 200 scroll -30 sleep 600 >>"$D/ti.log" 2>&1
# The button leads to the default applications.
$TI move 566 552 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
shot "$D/amber-settings-2-defaults.png"
kill $S 2>/dev/null
wait $S 2>/dev/null

# amber started without folders and nothing remembered: the hidden file shows.
(cd "$H" && exec "$REL/jantar-amber") >>"$D/amber-settings.log" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'
shot "$D/amber-settings-3-hidden.png"

# Changes of the file while it is open: no hidden files, sorted by size.
amber_toml $'hidden = false\nsort = "size"'
sleep 1
check "amber follows the file" 'grep -q "sort: Size" "$D/amber-settings.log"'
shot "$D/amber-settings-4-size.png"

# No question before the Trash: F8 moves the file at once.
amber_toml 'confirm_trash = false'
sleep 0.8
keys type notatki sleep 300 key F8 sleep 800
check "to the Trash without asking" '[[ ! -e $H/notatki.txt && -f $XDG_DATA_HOME/Trash/files/notatki.txt ]]'

# One panel, then the defaults again.
amber_toml 'single = true'
sleep 0.8
shot "$D/amber-settings-5-single.png"
amber_toml ''
sleep 0.8

# Tabs remembered: a second tab on Dokumenty on the left, then Ctrl+Q.
keys key ctrl+t sleep 300 type Dok sleep 300 key Return sleep 500 key ctrl+q sleep 500
sleep 1
check "amber closed with Ctrl+Q" '! kill -0 $A 2>/dev/null'
STATE=$XDG_STATE_HOME/jantar/amber-tabs
check "tabs saved" 'grep -qx "L $H" "$STATE" && grep -qx "L\* $H/Dokumenty" "$STATE" && grep -qx "R\* $H" "$STATE"'
cp "$STATE" "$D/amber-tabs.txt" 2>/dev/null

(cd / && exec "$REL/jantar-amber") >>"$D/amber-settings.log" 2>&1 &
A=$!
sleep 2
shot "$D/amber-settings-6-restored.png"
keys key ctrl+q sleep 300
sleep 0.5

# Not remembered: the file goes away when amber closes.
amber_toml 'remember = false'
(cd "$H" && exec "$REL/jantar-amber") >>"$D/amber-settings.log" 2>&1 &
A=$!
sleep 1.5
keys key ctrl+q sleep 300
sleep 0.8
check "nothing kept with remember = false" '[[ ! -e $STATE ]]'
check "no warnings" '! grep -q " WARN " "$D/amber-settings.log"'
