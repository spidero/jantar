#!/usr/bin/env bash
# The login screen (jantar-lock greeter) in headless labwc against a stand-in for greetd
# (fake-greetd.py): the users, a wrong password, a second question, the session's choice kept
# for the next time, restart and power off (a stand-in systemctl), a login that is started.
#
#   tools/scenarios/greeter.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-greeter.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/greeter" "$SCRATCH/bin" "$SCRATCH/data/wayland-sessions"
    printf 'version = 1\n[term]\nautostart = false\n' >"$SCRATCH/config/jantar/jantar.toml"
    cat >"$SCRATCH/passwd" <<'P'
root:x:0:0:root:/root:/bin/bash
ala:x:1000:1000:Ala Nowak,,,:/home/ala:/bin/bash
ola:x:1001:1001::/home/ola:/bin/bash
guest:x:1002:1002:Guest:/home/guest:/bin/bash
P
    session() {
        printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s\nDesktopNames=%s\n' "$2" "$3" "$4" \
            >"$SCRATCH/data/wayland-sessions/$1.desktop"
    }
    session jantar Jantar jantar-session "jantar;wlroots"
    session another "Another desktop" "another-session --wayland" Another
    printf '#!/bin/sh\necho "$@" >>"%s/systemctl.log"\n' "$SCRATCH" >"$SCRATCH/bin/systemctl"
    chmod +x "$SCRATCH/bin/systemctl"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-lock || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug \
        LANG=en_US.UTF-8 SCRATCH ROOT
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/greeter.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
GLOG=$D/greeter.log
IPC=$D/greetd.log
SOCK=$SCRATCH/greetd.sock
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
wait_for() { for _ in $(seq 50); do grep -q -- "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
input() { $TI "$@" >>"$D/ti.log" 2>&1; }
greeter() {
    env LANG="${1:-en_US.UTF-8}" PATH="$SCRATCH/bin:$PATH" XDG_STATE_HOME="$SCRATCH/greeter" GREETD_SOCK="$SOCK" \
        XDG_DATA_DIRS="$SCRATCH/data" JANTAR_GREETER_PASSWD="$SCRATCH/passwd" \
        "$REL/jantar-lock" greeter >"$GLOG" 2>&1 &
    pid=$!
    wait_for 'session locked' "$GLOG"
    sleep 0.8
}
ended() { for _ in $(seq 30); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done; ! kill -0 "$pid" 2>/dev/null; }

rm -f "$IPC" "$D"/greeter*.png
python3 "$ROOT/tools/scenarios/fake-greetd.py" "$SOCK" "$IPC" 2>"$D/greetd.err" &
greetd=$!
sleep 0.5

greeter
check "three users, not root" "grep -q 'login screen: 3 users' '$GLOG'"
shot "$D/greeter.png"
input key Shift_L sleep 300 type wrongpass sleep 200 key Return sleep 900
check "a wrong password is refused and given up" "grep -q cancel_session '$IPC' && kill -0 $pid"
shot "$D/greeter-wrong.png"

# The next user, who has a second question; the session by Tab and Enter.
input key Shift_L sleep 300 key Down sleep 200 key Tab sleep 200 key Return sleep 300
shot "$D/greeter-session.png"
input key Shift_L sleep 300 type jantar-test-pass sleep 200 key Return sleep 900 type 123 sleep 300
shot "$D/greeter-code.png"
input key Shift_L sleep 300 key Return sleep 500
wait_for start_session "$IPC"
check "a password and a code start the chosen session" \
    "grep start_session '$IPC' | grep -q '\"another-session\", \"--wayland\"' && grep start_session '$IPC' | grep -q 'XDG_CURRENT_DESKTOP=Another'"
ended; wait "$pid"; status=$?
check "the login screen ends after a login (exit $status)" "[[ $status -eq 0 ]]"

# The next time: the same user and session; a click on the arrow, the buttons at the bottom.
greeter pl_PL.UTF-8
shot "$D/greeter-again.png"
input move 600 300 sleep 200 move 638 480 sleep 200 key Tab sleep 100 key Tab sleep 100 key Return sleep 500
check "restart by keys" "grep -qx reboot '$SCRATCH/systemctl.log'"
input move 600 600 sleep 200 move 690 675 sleep 200 click left sleep 500
check "power off by a click" "grep -qx poweroff '$SCRATCH/systemctl.log'"
# From ola to guest, who has no password.
input move 700 400 sleep 200 move 802 368 sleep 200 click left sleep 400 key Return sleep 800
wait_for '"guest"' "$IPC"
check "the arrow chooses the next user; no password needed where PAM asks for none" "grep -q '\"guest\"' '$IPC' && ended"
check "the session of ola was not guest's" "tail -1 '$IPC' | grep -q jantar-session"

# Another user's name typed, then greetd gone: a message, not "wrong password".
greeter
input key Shift_L sleep 300 key Down sleep 200 type someone sleep 300
shot "$D/greeter-other.png"
kill "$greetd"; wait "$greetd" 2>/dev/null
input key Shift_L sleep 300 key Return sleep 300 type x sleep 200 key Return sleep 900
shot "$D/greeter-broken.png"
check "a greetd that is gone is said so" "grep -q 'ERROR.*login:' '$GLOG' && kill -0 $pid"
check "no passwords in the log, no panics" "! grep -qE 'jantar-test-pass|wrongpass|panicked' '$GLOG'"
kill -9 "$pid"
