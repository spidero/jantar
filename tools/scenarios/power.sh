#!/usr/bin/env bash
# The session buttons of the application menu, with a stand-in logind on a private bus
# given to the shell as the system bus: sleep goes at once; power off and restart ask
# first (Cancel, Esc and a click elsewhere do nothing; the button or Enter confirms);
# `msg poweroff` does not ask; `msg logout` ends labwc.
#
#   tools/scenarios/power.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-power.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[term]
autostart = false
[power]
lock_before_sleep = false
[panel]
# Clicks below assume a full-width panel and a logo inside it.
length = "100%"
[panel.widget.launcher]
size = 32
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-lock || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug \
        LANG=en_US.UTF-8 FAKE="$ROOT/tools/scenarios/fake-logind.py" FAKE_LOG=$SCRATCH/logind.log \
        FAKE_PID=$SCRATCH/fake.pid
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q owned "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 40 --script "$0/tools/scenarios/power.sh"
        kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
    R=$ROOT/target/run-nested/result.txt
    # labwc is gone after `msg logout`, so the last check is made out here.
    if grep -q 'still running after logout' "$R"; then
        echo "FAIL logout ends the session" >>"$R"
    elif grep -q 'session: LogOut' "$ROOT/target/run-nested/jantar-shell.log"; then
        echo "PASS logout ends the session" >>"$R"
    else
        echo "FAIL logout ends the session (not asked)" >>"$R"
    fi
    grep -E '^(PASS|FAIL)' "$R"
    ! grep -q '^FAIL' "$R"
    exit
fi

# Inside labwc (sourced by run-nested.sh). The menu opens above the launcher at the bottom
# left; its session buttons sit in a row at y 651 (lock, sleep, log out, restart, power
# off), the confirmation's buttons at y 485 (cancel, then the action).
D=$(dirname "$LOG")
TI=$(dirname "$BIN")/jantar-testinput
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
count() { grep -c "$1" "$FAKE_LOG"; }
menu() { $TI move 600 400 key Shift_L sleep 400 move 40 700 click left sleep 900 "$@" >>"$D/ti.log" 2>&1; }
SLEEP=66 RESTART=132 POWER=165 ROW=651 ASK=485 CANCEL=331 YES=493

$TI move 600 300 sleep 300 >>"$D/ti.log" 2>&1
menu move $SLEEP $ROW click left sleep 600
check "sleep goes at once" "[[ \$(count 'call Suspend true') -eq 1 ]]"

menu move $POWER $ROW click left sleep 600 move $YES $ASK sleep 400
shot "$D/power-ask.png"
check "power off asks first" "[[ \$(count 'call PowerOff') -eq 0 ]] && grep -q 'application menu' '$LOG'"
$TI move $CANCEL $ASK click left sleep 400 move $POWER $ROW click left sleep 400 key Escape sleep 400 \
    key Escape sleep 600 >>"$D/ti.log" 2>&1
check "Cancel and Esc do nothing" "[[ \$(count 'call PowerOff') -eq 0 ]]"
menu move $POWER $ROW click left sleep 600 move $YES $ASK click left sleep 800
check "the button powers off" "[[ \$(count 'call PowerOff true') -eq 1 ]]"

menu move $RESTART $ROW click left sleep 600 key Return sleep 800
check "Enter restarts" "[[ \$(count 'call Reboot true') -eq 1 ]]"

"$BIN" msg poweroff >/dev/null
sleep 0.8
check "msg poweroff does not ask" "[[ \$(count 'call PowerOff true') -eq 2 ]]"
check "no panics" "! grep -q panicked '$LOG'"

"$BIN" msg logout >/dev/null
sleep 4
echo "still running after logout" >>"$RESULT"
