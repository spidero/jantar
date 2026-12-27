#!/usr/bin/env bash
# A program that keeps the computer from going idle through logind (systemd-inhibit
# --what=idle, the live image's installer), with a stand-in logind and the minute shortened
# to a second: no screensaver, no dark screens and no lock meanwhile; all of them come back
# when the program ends, without a pointer move, and a screensaver that is already shown
# still goes with the first use.
#
#   tools/scenarios/idle-inhibit.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-inhibit.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[term]
autostart = false
[screensaver]
after = 1
[power]
screen_off_after = 2
lock_after = 3
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-lock || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug \
        LANG=en_US.UTF-8 JANTAR_IDLE_UNIT_MS=1000 FAKE="$ROOT/tools/scenarios/fake-logind.py" \
        FAKE_LOG=$SCRATCH/logind.log FAKE_PID=$SCRATCH/fake.pid
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q owned "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 50 --script "$0/tools/scenarios/idle-inhibit.sh"
        kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
TI="$(dirname "$BIN")/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
count() { grep -cE "$1" "$LOG"; }
wait_for() { for _ in $(seq 50); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
logind() { kill "-$1" "$(cat "$FAKE_PID")"; }
acted='idle: (Screensaver|ScreenOff|Lock)$'

logind USR1
wait_for 'idle: held back by a program' "$LOG"
check "the program is noticed" "grep -q 'idle: held back by a program' '$LOG'"
# Headless labwc has a seat only once the virtual pointer comes: the counting starts then.
$TI move 600 300 sleep 200 >>"$D/ti.log" 2>&1
wait_for 'idle: screensaver after' "$LOG"
sleep 4
check "the idle times did pass" "[[ \$(count 'held back by a program$') -eq 4 ]]"
check "no screensaver, dark screens or lock" "[[ \$(count '$acted') -eq 0 ]] && ! pgrep -x -P $P jantar-lock >/dev/null"

# The program ends, nobody touches the computer: the time counts from now. (No lock: the
# locker would stay to the end.)
sed -i 's/^lock_after = 3/lock_after = 0/' "$TOML"
sleep 0.4
logind USR2
sleep 0.5
check "not at once when it ends" "[[ \$(count '$acted') -eq 0 ]]"
sleep 2.2
check "then the screensaver and dark screens again" \
    "[[ \$(count 'idle: Screensaver$') -eq 1 && \$(count 'idle: screens off$') -eq 1 ]]"

# It begins and ends while the screens are dark: the first use still turns them on.
logind USR1
sleep 0.3
logind USR2
sleep 0.3
$TI move 640 320 sleep 300 >>"$D/ti.log" 2>&1
check "the first use still turns the screens on" "[[ \$(count 'idle: screens on') -eq 1 ]]"
grim "$D/idle-inhibit.png"
sleep 2.4
check "and they go off again later" "[[ \$(count 'idle: screens off$') -eq 2 ]]"

# It begins under the screensaver and ends after the time of the dark screens: they are due.
$TI move 600 300 sleep 200 >>"$D/ti.log" 2>&1
sleep 1.2
logind USR1
sleep 1.4
check "held back under the screensaver" "[[ \$(count 'idle: screens off$') -eq 2 && \$(count 'ScreenOff held back') -ge 2 ]]"
logind USR2
sleep 0.4
check "and done when the program ends" "[[ \$(count 'idle: screens off$') -eq 3 ]]"
check "no panics" "! grep -q panicked '$LOG'"
