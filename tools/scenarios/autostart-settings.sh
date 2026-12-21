#!/usr/bin/env bash
# The "Autostart" page of jantar-settings in headless labwc: it lists the entries that
# start in this session (and the ones Jantar replaces), turns one off and on again
# (a `Hidden=true` copy in the user's directory, removed again), and removes an entry
# of the user's own.
#
#   tools/scenarios/autostart-settings.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-autostart-settings.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    user=$SCRATCH/config/autostart
    system=$SCRATCH/xdg/autostart
    mkdir -p "$user" "$system" "$SCRATCH/config/jantar"
    # The desktop in the scratch folder, not the real one (its icons would take clicks).
    mkdir -p "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    entry() { printf '[Desktop Entry]\nType=Application\nName=%s\nComment=%s\nExec=true\nIcon=%s\n%b' "$2" "$3" "$4" "${5:-}" >"$1"; }
    # Sorted by name on the page: Alpha, Beta, Gamma, Tray.
    entry "$system/alpha.desktop" Alpha "A system entry" utilities-terminal
    entry "$system/beta.desktop" Beta "Off by the GNOME switch" preferences-system "X-GNOME-Autostart-enabled=false\n"
    entry "$user/gamma.desktop" Gamma "The user's own" folder
    entry "$system/kde.desktop" "KDE only" "Not listed" folder "OnlyShowIn=KDE;\n"
    printf '[Desktop Entry]\nType=Application\nName=Tray\nExec=xapp-sn-watcher\n' >"$system/tray.desktop"
    echo 'version = 1' >"$SCRATCH/config/jantar/jantar.toml"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" \
            -p jantar-shell -p jantar-settings -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_CONFIG_DIRS=$SCRATCH/xdg XDG_CURRENT_DESKTOP=jantar:wlroots
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/autostart-settings.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI=$REL/jantar-testinput
D=$(dirname "$LOG")
USER_DIR=$XDG_CONFIG_HOME/autostart
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# Click at x y on the 1280x720 output.
click() { $TI extent 1280 720 move "$1" "$2" sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1; }

"$REL/jantar-settings" --page autostart >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 2
shot "$D/autostart-1.png"
check "page runs" 'kill -0 $SP 2>/dev/null'

# Rows (the page's layout at 1280x720, tied to its spacing): Alpha, Beta, Gamma, Tray;
# switches on the right.
X_SWITCH=${X_SWITCH:-960}
ROW_Y=(${ROW_Y:-195 243 291 340})
click "$X_SWITCH" "${ROW_Y[0]}" # Alpha off
check "turning off writes Hidden=true" 'grep -q "^Hidden=true" "$USER_DIR/alpha.desktop" 2>/dev/null'
shot "$D/autostart-2-off.png"
click "$X_SWITCH" "${ROW_Y[0]}" # Alpha on again
check "turning on again removes the copy" '[[ ! -e $USER_DIR/alpha.desktop ]]'
click "$X_SWITCH" "${ROW_Y[1]}" # Beta on
check "a system entry off by the GNOME switch turns on" \
    'grep -q "^X-GNOME-Autostart-enabled=true" "$USER_DIR/beta.desktop" 2>/dev/null'
"$BIN" autostart --list >"$D/list.txt" 2>&1
check "the session would start them" 'grep -q "^start alpha.desktop" "$D/list.txt" && grep -q "^start beta.desktop" "$D/list.txt"'
X_REMOVE=${X_REMOVE:-899}
click "$X_REMOVE" "${ROW_Y[2]}" # Gamma: Remove
check "the user's own entry removed" '[[ ! -e $USER_DIR/gamma.desktop ]]'
# "Add a program…" (below the three rows left) and its first application.
before=$(ls "$USER_DIR" | wc -l)
click 615 342
shot "$D/autostart-3-list.png"
click 615 372
check "an application added from the list" '[[ $(ls "$USER_DIR" | wc -l) -gt $before ]]'
shot "$D/autostart-4-done.png"

kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
