#!/usr/bin/env bash
# jantar-lock in headless labwc: the session locks (lock surface drawn), a wrong password
# is refused and said so, the right one unlocks and the locker ends with 0.
#
#   tools/scenarios/lock.sh [--no-build]
#
# Needs the PAM service jantar-lock-test, which accepts only the test password (the
# debug build of jantar-lock takes the service from JANTAR_LOCK_PAM_SERVICE):
#   /etc/pam.d/jantar-lock-test:
#     auth    required pam_exec.so expose_authtok quiet /usr/local/lib/jantar-lock-test
#     account required pam_permit.so
#   /usr/local/lib/jantar-lock-test (755):
#     #!/bin/sh
#     read -r pw; [ "$pw" = "jantar-test-pass" ]
# Remove both after testing.
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    [[ -f /etc/pam.d/jantar-lock-test ]] || { echo "needs /etc/pam.d/jantar-lock-test (see the header)" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-lock.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[term]
autostart = false
[panel]
# Clicks below assume a full-width panel and a logo inside it.
length = "100%"
[panel.widget.launcher]
size = 32
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-lock || exit 1
        cargo build -q --manifest-path "$ROOT/Cargo.toml" -p jantar-lock || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug \
        LANG=en_US.UTF-8 LOCK_BIN=$ROOT/target/debug/jantar-lock
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/lock.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
LLOG=$D/lock.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
wait_for() { for _ in $(seq 50); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }

$TI move 600 300 sleep 300 >>"$D/ti.log" 2>&1
JANTAR_LOCK_PAM_SERVICE=jantar-lock-test "$LOCK_BIN" >"$LLOG" 2>&1 &
lock_pid=$!
wait_for 'session locked' "$LLOG"
sleep 0.8
check "the session locks" "grep -q 'session locked' '$LLOG'"
shot "$D/lock.png"

$TI key Shift_L sleep 400 type wrongpass sleep 300 >>"$D/ti.log" 2>&1
shot "$D/lock-typed.png"
$TI key Shift_L sleep 400 key Return sleep 300 >>"$D/ti.log" 2>&1
wait_for 'authentication failed' "$LLOG"
sleep 0.5
check "a wrong password is refused" "grep -q 'authentication failed' '$LLOG' && kill -0 $lock_pid"
shot "$D/lock-wrong.png"

# Held Backspace repeats: ten letters go before the right password (else it is wrong).
$TI key Shift_L sleep 400 type abcdefghij sleep 200 down BackSpace sleep 1500 up BackSpace sleep 200 \
    type jantar-test-pass sleep 200 key Return sleep 300 >>"$D/ti.log" 2>&1
wait_for 'unlocked' "$LLOG"
for _ in $(seq 30); do kill -0 $lock_pid 2>/dev/null || break; sleep 0.1; done
wait $lock_pid; status=$?
check "held Backspace clears the field; the right password unlocks (exit $status)" "grep -q unlocked '$LLOG' && [[ $status -eq 0 ]]"
shot "$D/lock-after.png"
check "no panics" "! grep -q panicked '$LLOG'"

# Through the shell: `msg lock` starts the locker once; a killed locker is started again
# (the session stays locked). The release locker uses the real PAM service; the test ends
# with it locked.
# The application menu's lock button.
$TI move 600 400 key Shift_L sleep 400 move 40 700 click left sleep 900 move 33 651 click left sleep 1200 >>"$D/ti.log" 2>&1
check "the menu's lock button locks" "pgrep -x jantar-lock >/dev/null"
"$BIN" msg lock >>"$D/ti.log" 2>&1
"$BIN" msg lock >>"$D/ti.log" 2>&1
sleep 1
first=$(pgrep -x jantar-lock)
check "msg lock while locked starts no second locker" "[[ \$(pgrep -x jantar-lock | wc -l) -eq 1 ]]"
kill -9 "$first"
sleep 1
second=$(pgrep -x jantar-lock)
check "a killed locker is started again" "[[ -n '$second' && '$second' != '$first' ]] && grep -q 'ended while locked' '$LOG'"
kill -9 "$second" 2>/dev/null
