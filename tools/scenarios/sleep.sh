#!/usr/bin/env bash
# Locking before sleep, with a stand-in logind on a private bus given to the shell as the
# system bus: the shell holds a "delay" inhibitor, locks the screen when sleep is
# announced, then lets sleep go on (the inhibitor closed) and takes a new one after
# waking. With lock_before_sleep = false nothing locks.
#
#   tools/scenarios/sleep.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-sleep.XXXXXX")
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
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 40 --script "$0/tools/scenarios/sleep.sh"
        kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
wait_for() { for _ in $(seq 80); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
count() { grep -c "$1" "$FAKE_LOG"; }

wait_for 'inhibit sleep delay' "$FAKE_LOG"
check "the shell holds a delay inhibitor" "grep -q 'inhibit sleep delay' '$FAKE_LOG'"

# Off in the settings: sleep goes on, nothing locks.
kill -HUP "$(cat "$FAKE_PID")"
wait_for 'woke up' "$FAKE_LOG"
check "lock_before_sleep = false: no lock" "! pgrep -x jantar-lock >/dev/null"
check "the inhibitor is released at once ($(grep 'released after' "$FAKE_LOG"))" "grep -q 'released after [0-9]\{1,3\} ms' '$FAKE_LOG'"
sleep 0.5
check "a new inhibitor after waking" "[[ \$(count 'inhibit sleep delay') -eq 2 ]]"

# On: locked before the inhibitor goes.
sed -i 's/^lock_before_sleep = false/lock_before_sleep = true/' "$TOML"
sleep 0.5
kill -HUP "$(cat "$FAKE_PID")"
for _ in $(seq 30); do pgrep -x jantar-lock >/dev/null && break; sleep 0.1; done
check "lock_before_sleep = true: locked before sleep" "pgrep -x jantar-lock >/dev/null && [[ \$(count 'released after') -eq 1 ]]"
for _ in $(seq 80); do [[ $(count 'woke up') -eq 2 ]] && break; sleep 0.1; done
check "then sleep goes on ($(grep 'released after' "$FAKE_LOG" | tail -1))" "[[ \$(count 'released after') -eq 2 ]]"
check "no panics" "! grep -q panicked '$LOG'"
