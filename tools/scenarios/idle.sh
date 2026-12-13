#!/usr/bin/env bash
# Idle time in headless labwc, with the minute shortened to a second
# (JANTAR_IDLE_UNIT_MS=1000): the screens go off after 2 "minutes" without use and come
# back on with a pointer move; the screen locks after 4; 0 turns it off.
#
#   tools/scenarios/idle.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-idle.XXXXXX")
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
screen_off_after = 2
lock_after = 4
[screensaver]
after = 0
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-lock || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug \
        LANG=en_US.UTF-8 JANTAR_IDLE_UNIT_MS=1000
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/idle.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
count() { grep -c "$1" "$LOG"; }

wait_for() { for _ in $(seq 50); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
# Headless labwc has a seat only once the virtual pointer comes: the counting starts then.
$TI move 600 300 sleep 200 >>"$D/ti.log" 2>&1
wait_for 'idle: screensaver after' "$LOG"
sleep 2.6
check "the screens go off after 2 s idle" "[[ \$(count 'idle: screens off$') -eq 1 ]]"
$TI move 610 310 sleep 300 >>"$D/ti.log" 2>&1
check "a pointer move turns them on" "[[ \$(count 'idle: screens on') -eq 1 ]]"
# The locker is looked for among the test shell's children only: a real session may be locked too.
check "not locked yet" "! pgrep -x -P $P jantar-lock >/dev/null"
sleep 4.6
check "locked after 4 s idle" "pgrep -x -P $P jantar-lock >/dev/null && grep -q 'idle: Lock' '$LOG'"
timeout 5 "$REL/jantar-lock" >/dev/null 2>&1; second=$?
check "a second locker while locked ends with 2 (exit $second)" "[[ $second -eq 2 ]]"

# Off: the settings change applies at once (the shell would restart a killed locker, so
# the lock stays; only the screen-off count matters now).
sed -i 's/^screen_off_after = 2/screen_off_after = 0/' "$TOML"
sleep 0.5
$TI move 620 320 sleep 200 >>"$D/ti.log" 2>&1
before=$(count 'idle: screens off$')
sleep 3
check "screen_off_after = 0: the screens stay on" "[[ \$(count 'idle: screens off$') -eq $before ]]"
check "no panics" "! grep -q panicked '$LOG'"
