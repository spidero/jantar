#!/usr/bin/env bash
# The application menu in headless labwc: the launcher opens it, typing searches, a
# category filters, Enter starts the selected application (a test entry that only
# touches a file), Esc closes, a click on the launcher, the wallpaper or the panel closes it; the right
# button on an application pins it to the panel, on the panel's icon unpins it.
#
#   tools/scenarios/appmenu.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-appmenu.XXXXXX")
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
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state XDG_CACHE_HOME=$SCRATCH/cache JANTAR_LOG=debug LANG=en_US.UTF-8 SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/appmenu.sh"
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

grep -q '4 applications read' "$LOG" && pass "4 applications indexed (NoDisplay skipped)" ||
    fail "index: $(grep -o '[0-9]* applications read' "$LOG")"

# One testinput run holds the virtual keyboard while the menu is open; screenshots are
# taken in between.
$TI move 600 400 key Shift_L sleep 400 move 40 700 click left sleep 900 \
    type zet sleep 900 key Return sleep 900 \
    move 40 700 click left sleep 900 move 100 270 click left sleep 900 key Escape sleep 900 \
    move 40 700 click left sleep 700 move 40 700 click left sleep 800 >"$D/ti.log" 2>&1 &
TI_PID=$!
sleep 1.4; shot "$D/appmenu-1-open.png"
sleep 0.9; shot "$D/appmenu-2-search.png"
wait "$TI_PID"
grep -q 'application menu opened' "$LOG" && pass "launcher opens the menu" || fail "menu not opened"
grep -q 'application menu: 1 shown for "zet"' "$LOG" && pass "search finds by name start" || fail "search: $(grep -o 'shown for .*' "$LOG" | tail -3 | tr '\n' ' ')"
[[ -e $SCRATCH/launched ]] && pass "Enter starts the selected application" || fail "not started"
grep -q 'launch sub-zeta.desktop' "$LOG" && pass "desktop file ID from a subdirectory" || fail "ID: $(grep -o 'launch [^ ]*' "$LOG")"
grep -q 'application menu: 3 shown for ""' "$LOG" && pass "category filters" || fail "category: $(grep -o 'shown for ""' "$LOG" | wc -l)"
n=$(grep -c 'application menu closed' "$LOG")
[[ $n -ge 3 ]] && pass "closed after launch, by Esc and by the launcher ($n)" || fail "closed $n times (want 3)"
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"

# Pin: right button on the first row (Alpha Editor), then the menu's second item.
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
$TI move 40 700 click left sleep 900 move 400 240 click right sleep 600 >"$D/ti.log" 2>&1
shot "$D/appmenu-3-item-menu.png"
$TI move 420 290 sleep 200 click left sleep 1500 >>"$D/ti.log" 2>&1
grep -qi '^apps = \["Alpha.desktop"\]' "$CONF" && pass "pinned to jantar.toml" ||
    fail "pin: $(grep -A2 'pinned' "$CONF" | tr '\n' ' ')"
shot "$D/appmenu-4-pinned.png"
# The icon right after the launcher (its place is in the log: "widget at (x, y, w, h)");
# the right button opens its menu above the panel, the second item unpins.
read -r LX LW < <(grep -o 'AppMenu from widget at ([0-9.]*, [0-9.]*, [0-9.]*' "$LOG" | tail -1 |
    sed 's/.*(\([0-9.]*\), [0-9.]*, \([0-9.]*\)/\1 \2/')
PX=$(printf '%.0f' "$(echo "$LX + $LW + 4 + 20" | bc)")
$TI move "$PX" 700 click right sleep 600 move $((PX + 18)) 680 sleep 200 click left sleep 1500 >>"$D/ti.log" 2>&1
grep -q '^apps = \[\]' "$CONF" && pass "unpinned from the panel" ||
    fail "unpin: $(grep -A2 'pinned' "$CONF" | tr '\n' ' ')"
# A new keyboard device (the first one went with its testinput run): typing works again.
$TI key Shift_L sleep 400 move 40 700 click left sleep 700 type bet sleep 500 key Escape key Escape sleep 500 >>"$D/ti.log" 2>&1
grep -q 'application menu: 1 shown for "bet"' "$LOG" && pass "keyboard works after it was unplugged" ||
    fail "keyboard after replug: $(grep -o 'keyboard [a-z ]*' "$LOG" | tail -4 | tr '\n' ' ')"
[[ -s $D/ti.log ]] && cat "$D/ti.log" >>"$RESULT"
# A click on the wallpaper (the shell's own surface: the compositor does not end the
# popup's grab there) closes the menu; a click on the panel too.
before=$(grep -c 'application menu closed (click outside)' "$LOG")
$TI move 40 700 click left sleep 800 move 900 300 click left sleep 600 \
    move 40 700 click left sleep 800 move 700 700 click left sleep 600 >>"$D/ti.log" 2>&1
n=$(($(grep -c 'application menu closed (click outside)' "$LOG") - before))
[[ $n -eq 2 ]] && pass "a click on the wallpaper or the panel closes the menu" || fail "closed by a click outside $n times (want 2)"
grep -iE 'panic' "$LOG" >>"$RESULT" && fail "panic" || pass "no panics"
