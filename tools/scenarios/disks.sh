#!/usr/bin/env bash
# Removable disks in headless labwc, with a stand-in UDisks2 on a private bus (as the
# system bus) and a stand-in xdg-open: a disk already in is not announced, a stick
# plugged in is; a click on its notification mounts and opens it; pulling it out takes
# the notification away; "Eject" unmounts it and powers it off ("safe to remove"). The
# panel widget's popup opens, unmounts and ejects disks too.
#
#   tools/scenarios/disks.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-disks.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "disks", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '#!/bin/sh\necho "$@" >>"%s/opened"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/xdg-open"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 PATH="$SCRATCH/bin:$PATH" \
        OPENED=$SCRATCH/opened FAKE="$ROOT/tools/scenarios/fake-udisks.py" FAKE_LOG=$SCRATCH/udisks.log \
        FAKE_PID=$SCRATCH/fake.pid
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q ready "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 40 --script "$0/tools/scenarios/disks.sh"
        kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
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
wait_for() { for _ in $(seq 40); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
FP=$(cat "$FAKE_PID")

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
wait_for 'disks: UDisks2 has' "$LOG"
check "the card already in is known, not announced" \
    "grep -q 'UDisks2 has 1 removable' '$LOG' && ! grep -q 'notifications shown' '$LOG'"

kill -USR1 "$FP"
wait_for 'disks: Added' "$LOG"
sleep 0.5
check "a stick plugged in is announced" "grep -q 'disks: Added.*STICK' '$LOG' && grep -q 'notifications shown: 1' '$LOG'"
shot "$D/disk-added.png"
# A click on the note's text opens it.
$TI move 1000 45 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
wait_for 'media/test/STICK' "$OPENED"
check "a click mounts it and opens it ($(tail -1 "$OPENED" 2>/dev/null))" \
    "grep -q '^mount sdb1' '$FAKE_LOG' && grep -q '^/media/test/STICK' '$OPENED'"

kill -USR2 "$FP"
wait_for 'disks: Removed' "$LOG"
check "pulling it out is noticed" "grep -q 'disks: Removed.*STICK' '$LOG'"

kill -HUP "$FP"
sleep 0.8
n=$(grep -c 'disks: Added' "$LOG")
check "plugged in again, announced again ($n)" "[[ $n == 2 ]]"
shot "$D/disk-added-2.png"
# The buttons: "Open" then "Eject", at the bottom right of the note.
$TI move 1225 103 sleep 200 click left sleep 1000 >>"$D/ti.log" 2>&1
wait_for 'poweroff Stick' "$FAKE_LOG"
check "Eject unmounts it and powers it off" "grep -q '^unmount sdb1' '$FAKE_LOG' && grep -q '^poweroff Stick' '$FAKE_LOG'"
sleep 0.6
after=$(sed -n '/disks: .* ejected/,$p' "$LOG")
check "then says it is safe to remove, and that stays" \
    "grep -q 'disks: Removed' <<<\"\$after\" && grep -q 'notifications shown: 1' <<<\"\$after\" && ! grep -q 'notifications hidden' <<<\"\$after\""
shot "$D/disk-safe.png"

# The panel widget (the card is still in): its popup lists the disks, sorted by device
# (row 0 the card, row 1 the stick).
kill -USR1 "$FP"
sleep 1
# The popup's place from the log (relative to the panel at the bottom of the screen).
popup() {
    $TI move 1197 700 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
    read -r PX PY PH < <(grep 'disks popup placed at' "$LOG" | tail -1 |
        sed -E 's/.*placed at (-?[0-9]+) (-?[0-9]+) .*Some\(\([0-9]+, ([0-9]+)\)\).*/\1 \2 \3/')
    PY=$((PY + 720 - PH))
}
popup
check "a click on the widget opens its popup" "grep -q 'disks popup placed' '$LOG'"
shot "$D/disks-popup.png"
$TI move $((PX + 100)) $((PY + 128)) sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
check "a click on a row mounts and opens it" \
    "[[ \$(grep -c '^mount sdb1' '$FAKE_LOG') == 2 ]] && [[ \$(grep -c '^/media/test/STICK' '$OPENED') == 2 ]]"
popup
shot "$D/disks-popup-mounted.png"
$TI move $((PX + 262)) $((PY + 128)) sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
check "Unmount unmounts it" "[[ \$(grep -c '^unmount sdb1' '$FAKE_LOG') == 2 ]]"
shot "$D/disks-popup-unmounted.png"
$TI move $((PX + 328)) $((PY + 128)) sleep 200 click left sleep 1000 >>"$D/ti.log" 2>&1
check "Eject powers it off" "[[ \$(grep -c '^poweroff Stick' '$FAKE_LOG') == 2 ]]"
shot "$D/disks-popup-ejected.png"
check "no panics" "! grep -q panicked '$LOG'"
