#!/usr/bin/env bash
# amber's servers: Commands > Connect to a server… lists what the system has for
# servers (ssh, sshfs, gvfs); an SFTP address is mounted with sshfs: an unknown host
# key is shown and asked about, then the panel shows the server's folder, where F5
# copies as anywhere else; the places (Alt+F1) list the server and disconnect it. A
# wrong address is said so. Runs its own sshd (as the user, on a free port, with keys
# of its own) and works only in a scratch folder.
#
#   tools/scenarios/amber-servers.sh [--no-build]
#
# Needs sshd, ssh, sshfs and fusermount3. Results (PASS/FAIL lines) in
# target/run-nested/result.txt, screenshots amber-servers-*.png next to it; exit
# status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    for p in /usr/sbin/sshd ssh sshfs fusermount3 ssh-keygen; do
        command -v "$p" >/dev/null || { echo "missing: $p" >&2; exit 1; }
    done
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-servers.XXXXXX")
    SSHD=$SCRATCH/sshd
    cleanup() {
        [[ -f $SSHD/sshd.pid ]] && kill "$(cat "$SSHD/sshd.pid")" 2>/dev/null
        local m
        for m in $(awk '$0 ~ /fuse.sshfs/ {print $5}' /proc/self/mountinfo | grep "/jantar/servers/test-server"); do
            fusermount3 -u "$m" 2>/dev/null
        done
        rm -rf "$SCRATCH"
    }
    trap cleanup EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Kopie" "$SSHD/srv/docs"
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
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    # The server: sshd as the user on a free port, key login only.
    PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
    ssh-keygen -q -t ed25519 -N '' -f "$SSHD/hostkey"
    ssh-keygen -q -t ed25519 -N '' -f "$SSHD/client"
    cp "$SSHD/client.pub" "$SSHD/authorized_keys"
    cat >"$SSHD/sshd_config" <<EOF
Port $PORT
ListenAddress 127.0.0.1
HostKey $SSHD/hostkey
AuthorizedKeysFile $SSHD/authorized_keys
PidFile $SSHD/sshd.pid
UsePAM no
PasswordAuthentication no
KbdInteractiveAuthentication no
StrictModes no
Subsystem sftp internal-sftp
EOF
    /usr/sbin/sshd -f "$SSHD/sshd_config" -E "$SSHD/sshd.log" || exit 1
    # amber's ssh and sshfs read this one (ssh takes ~ from the user database).
    cat >"$SSHD/ssh_config" <<EOF
Host test-server
  HostName 127.0.0.1
  Port $PORT
  IdentityFile $SSHD/client
  IdentitiesOnly yes
  UserKnownHostsFile $SSHD/known_hosts
EOF
    printf 'raport z serwera\n' >"$SSHD/srv/raport.txt"
    printf 'notatka\n' >"$SSHD/srv/docs/notatka.txt"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/none JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH SSHD \
        HOME=$SCRATCH/home JANTAR_SSH_CONFIG=$SSHD/ssh_config \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-servers.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
AL=$D/amber-servers.log
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# Commands (the third menu), its third line: Connect to a server…
connect() { keys key F9 sleep 200 key Right key Right sleep 200 key Down key Down sleep 200 \
    key Return sleep 600; }
mounted() { grep -q " - fuse.sshfs test-server:" /proc/self/mountinfo; }

: >"$AL"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

"$REL/jantar-amber" "$H" "$H/Kopie" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# A wrong address: said so.
connect
keys type "nie-adres" sleep 200 key Return sleep 600
check "a wrong address is not connected to" '! grep -q "server: connecting" "$AL"'
shot "$D/amber-servers-1-bad.png"
keys key Return sleep 300

# The dialog lists what the system has; the address of the test server.
connect
shot "$D/amber-servers-2-dialog.png"
keys key ctrl+u type "sftp://test-server$SSHD/srv" sleep 200 key Return sleep 2500
check "connecting with sshfs" 'grep -q "server: connecting to sftp://test-server/.* (Sshfs)" "$AL"'
check "nothing mounted before the key is accepted" '! mounted'
check "the unknown key's fingerprint is shown" 'grep -q "unknown host key ED25519 SHA256:" "$AL"'
shot "$D/amber-servers-3-hostkey.png"
keys key Return sleep 3000
check "the key is accepted and kept" 'grep -q "^\[127.0.0.1\]:" "$SSHD/known_hosts"'
check "the server is mounted" 'mounted'
check "and said so" 'grep -q "server test-server mounted at .*/jantar/servers/test-server" "$AL"'
shot "$D/amber-servers-4-mounted.png"

# Its files as anywhere: the panel lists .., docs, raport.txt; F5 copies to Kopie.
keys key End sleep 300 key F5 sleep 600 key Return sleep 1500
check "F5 copies a file from the server" '[[ $(cat "$H/Kopie/raport.txt" 2>/dev/null) == "raport z serwera" ]]'

# Alt+F1: the server is listed; its last line disconnects it.
keys key alt+F1 sleep 600
shot "$D/amber-servers-5-places.png"
keys key Up sleep 200 key Return sleep 1500
check "the places disconnect it" '! mounted'
check "the panel leaves it" 'grep -q "server test-server disconnected" "$AL"'
check "amber still runs" 'kill -0 $A 2>/dev/null'

# Again: the key is known, no question.
connect
keys key ctrl+u type "sftp://test-server$SSHD/srv/docs" sleep 200 key Return sleep 3000
check "a known server connects without asking" 'mounted'
shot "$D/amber-servers-6-again.png"
keys key alt+F1 sleep 600 key Up sleep 200 key Return sleep 1500
check "and disconnects" '! mounted'

keys key F10 sleep 500
grep -iE 'panic' "$AL" >>"$RESULT" && fail "panic" || pass "no panics"
kill "$A" 2>/dev/null || true
