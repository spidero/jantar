#!/usr/bin/env bash
# amber's servers: Commands > Connect to a server… lists what the system has for
# servers (ssh, sshfs, gvfs); an SFTP address is mounted with sshfs: an unknown host
# key is shown and asked about, then the panel shows the server's folder, where F5
# copies as anywhere else, within the server the server copies and deletes (over the
# shared ssh connection); a server can open in a new window; the places (Alt+F1) list
# the server and disconnect it. A
# wrong address is said so. A WebDAV address goes through gvfs, its login asked in
# amber's dialogs. Servers connected to are kept in [amber] servers and offered
# again. Runs its own sshd (as the user, on a free port, with keys of its own), a
# small WebDAV server, and amber in a D-Bus session and runtime folder of its own (so
# gvfs and its folders stay out of the real session); works only in a scratch folder.
#
#   tools/scenarios/amber-servers.sh [--no-build]
#
# Needs sshd, ssh, sshfs, fusermount3, dbus-run-session, gio, gvfs-backends and
# gvfs-fuse. Results (PASS/FAIL lines) in
# target/run-nested/result.txt, screenshots amber-servers-*.png next to it; exit
# status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    for p in /usr/sbin/sshd ssh sshfs fusermount3 ssh-keygen dbus-run-session gio /usr/libexec/gvfsd-fuse \
        /usr/libexec/gvfsd-dav; do
        command -v "$p" >/dev/null || { echo "missing: $p" >&2; exit 1; }
    done
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-servers.XXXXXX")
    SSHD=$SCRATCH/sshd
    cleanup() {
        [[ -f $SSHD/sshd.pid ]] && kill "$(cat "$SSHD/sshd.pid")" 2>/dev/null
        [[ -n ${DAV_PID:-} ]] && kill "$DAV_PID" 2>/dev/null
        local m
        for m in $(awk '{print $5}' /proc/self/mountinfo | grep "^$SCRATCH/rt/"); do
            fusermount3 -u "$m" 2>/dev/null
        done
        rm -rf "$SCRATCH"
    }
    trap cleanup EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Kopie" "$SSHD/srv/docs" "$SSHD/srv/archiwum" "$SCRATCH/rt" "$SCRATCH/dav/docs"
    chmod 700 "$SCRATCH/rt"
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
[amber]
sidebar = false         # the clicks below are measured without it
confirm_quit = false    # Ctrl+Q quits at once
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
    # The WebDAV server: login ola / tajne.
    printf 'z serwera dav\n' >"$SCRATCH/dav/z-dav.txt"
    DAV_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
    python3 "$ROOT/tools/scenarios/webdav-server.py" "$SCRATCH/dav" "$DAV_PORT" ola tajne 2>"$SCRATCH/dav.log" &
    DAV_PID=$!
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/none JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH SSHD DAV_PORT \
        HOME=$SCRATCH/home JANTAR_SSH_CONFIG=$SSHD/ssh_config \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 120 --labwc "$SCRATCH/labwc" \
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
CONF=$SCRATCH/config/jantar/jantar.toml
RT=$SCRATCH/rt
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
# Commands (the third menu), its third line: Connect to a server…
connect() { keys key F9 sleep 200 key Right key Right sleep 200 key Down key Down sleep 200 \
    key Return sleep 600; }
mounted() { grep -q " - fuse.sshfs test-server:" /proc/self/mountinfo; }
dav_mounted() { [[ -d $RT/gvfs/dav:host=127.0.0.1,port=$DAV_PORT,ssl=false ]]; }

: >"$AL"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

# amber with a D-Bus session and runtime folder of its own: gvfs starts in there.
case $WAYLAND_DISPLAY in
/*) WL=$WAYLAND_DISPLAY ;;
*) WL=$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ;;
esac
# gvfs (started by the bus) finds its backends in the system's data folders; amber keeps
# the scenario's.
XDG_RUNTIME_DIR=$RT WAYLAND_DISPLAY=$WL XDG_DATA_DIRS=/usr/local/share:/usr/share dbus-run-session -- \
    env XDG_DATA_DIRS="$XDG_DATA_DIRS" "$REL/jantar-amber" "$H" "$H/Kopie" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# A wrong address: said so.
connect
keys type "nie-adres" sleep 200 key Return sleep 600
check "a wrong address is not connected to" '! grep -q "server: connecting" "$AL"'
shot "$D/amber-servers-1-bad.png"
keys key Return sleep 300

# The dialog lists what the system has; the address of the test server. Ctrl+N opens it
# (as in Total Commander) and the server goes to the active panel, the other stays here.
keys key ctrl+n sleep 600
shot "$D/amber-servers-2-dialog.png"
keys key ctrl+u type "sftp://test-server$SSHD/srv" sleep 200 key Return sleep 2500
check "connecting with sshfs" 'grep -q "server: connecting to sftp://test-server/.* (Sshfs)" "$AL"'
check "nothing mounted before the key is accepted" '! mounted'
check "the unknown key's fingerprint is shown" 'grep -q "unknown host key ED25519 SHA256:" "$AL"'
shot "$D/amber-servers-3-hostkey.png"
keys key Return sleep 3000
check "the key is accepted and kept" 'grep -q "^\[127.0.0.1\]:" "$SSHD/known_hosts"'
check "the server is mounted" 'mounted'
check "and said so" 'grep -q "server test-server mounted at $RT/jantar/servers/test-server" "$AL"'
check "the server is kept" 'grep -q "^servers = \\[\"sftp://test-server$SSHD/srv\"\\]" "$CONF"'
shot "$D/amber-servers-4-mounted.png"

# Its files as anywhere: the panel lists .., docs, raport.txt; F5 copies to Kopie.
keys key End sleep 300 key F5 sleep 600 key Return sleep 1500
check "F5 copies a file from the server" '[[ $(cat "$H/Kopie/raport.txt" 2>/dev/null) == "raport z serwera" ]]'

# Within the server the server copies: the right panel on its archiwum (Ctrl+L; docs
# stays unread for later), F5 runs cp there through the shared connection; F8 deletes
# there (a server has no Trash).
MP=$(grep -o "mounted at [^ ]*" "$AL" | head -1 | cut -d' ' -f3)
check "the connection is shared" '[[ -S $RT/jantar/ssh/$(ls "$RT/jantar/ssh" | head -1) ]]'
keys key Tab sleep 200 key ctrl+g sleep 300 key ctrl+a type "$MP/archiwum" sleep 200 key Return sleep 1500
keys key Tab sleep 200 key End sleep 300 key F5 sleep 600 key Return sleep 2000
check "a copy within the server is made there" 'grep -q "on the server test-server: .cp. .-a. .--." "$AL"'
check "the copy is on the server" '[[ $(cat "$SSHD/srv/archiwum/raport.txt" 2>/dev/null) == "raport z serwera" ]]'
shot "$D/amber-servers-4c-copied-there.png"
keys key Tab sleep 200 key End sleep 300 key F8 sleep 600
shot "$D/amber-servers-4d-delete-ask.png"
keys key Return sleep 2000
check "F8 on the server deletes there" 'grep -q "on the server test-server: .rm. .-rf." "$AL" && [[ ! -e $SSHD/srv/archiwum/raport.txt ]]'
shot "$D/amber-servers-4e-deleted.png"
# The right panel back home, the left one active on raport.txt again.
keys key ctrl+g sleep 300 key ctrl+a type "$H/Kopie" sleep 200 key Return sleep 800 key Tab sleep 200 key End

# The server goes away (sshd and its sessions stopped): entering a folder says the
# connection is gone; with the server back, "Connect again" mounts it anew.
descendants() { local c; for c in $(pgrep -P "$1"); do echo "$c"; descendants "$c"; done; }
L=$(cat "$SSHD/sshd.pid")
kill "$L" $(descendants "$L") 2>/dev/null
sleep 0.5
# (a folder not read yet: sshfs keeps listings it read for a while)
keys key Up sleep 200 key Return sleep 1500
check "a gone connection is said so" 'grep -q "server sftp://test-server: connection gone" "$AL"'
shot "$D/amber-servers-4b-gone.png"
/usr/sbin/sshd -f "$SSHD/sshd_config" -E "$SSHD/sshd.log"
sleep 0.5
keys key Return sleep 3000
check "connect again mounts it anew" '[[ $(grep -c "server test-server mounted at" "$AL") == 2 ]] && mounted'

# Alt+F1: the server is listed; its last line disconnects it.
keys key alt+F1 sleep 600
shot "$D/amber-servers-5-places.png"
keys key Up sleep 200 key Return sleep 1500
check "the places disconnect it" '! mounted'
check "the panel leaves it" 'grep -q "server sftp://test-server disconnected" "$AL"'
check "amber still runs" 'kill -0 $A 2>/dev/null'

# Again: the key is known, no question.
connect
keys key ctrl+u type "sftp://test-server$SSHD/srv/docs" sleep 200 key Return sleep 3000
check "a known server connects without asking" 'mounted'
shot "$D/amber-servers-6-again.png"
keys key alt+F1 sleep 600 key Up sleep 200 key Return sleep 1500
check "and disconnects" '! mounted'
check "the newest server comes first" \
    'grep -q "^servers = \\[\"sftp://test-server$SSHD/srv/docs\", \"sftp://test-server$SSHD/srv\"\\]" "$CONF"'

# The dialog offers them: Down picks the older one into the line.
connect
keys key Down sleep 300
shot "$D/amber-servers-7-recent.png"
keys key Return sleep 3000
check "a server picked from the list connects" 'grep -q "server: connecting to sftp://test-server$SSHD/srv (Sshfs)" "$AL" && mounted'
keys key alt+F1 sleep 600 key Up sleep 200 key Return sleep 1500

# Without a folder in the address: mounted from the server's root, shown in the home
# folder there; ".." goes on up the server (not out to this computer).
HOMEDIR=$(getent passwd "$(id -un)" | cut -d: -f6)
connect
keys key ctrl+u type "sftp://test-server" sleep 200 key Return sleep 3000
check "no folder: the home folder" 'grep -q "server test-server: home folder $HOMEDIR$" "$AL"'
keys key Home sleep 200 key Return sleep 1200
check ".. goes up on the server" 'grep -q "panel 0: reading $RT/jantar/servers/test-server_$(dirname "$HOMEDIR")$" "$AL"'
shot "$D/amber-servers-7b-home-up.png"
keys key alt+F1 sleep 600 key Up sleep 200 key Return sleep 1500

# WebDAV through gvfs: the login asked in amber's dialogs (the password as dots).
connect
keys key ctrl+u type "dav://127.0.0.1:$DAV_PORT/" sleep 200 key Return sleep 2500
check "WebDAV goes through gvfs" 'grep -q "server: connecting to dav://127.0.0.1:$DAV_PORT/ (Gio)" "$AL"'
shot "$D/amber-servers-8-user.png"
keys key ctrl+u type "ola" sleep 200 key Return sleep 1000 type "tajne" sleep 300
shot "$D/amber-servers-9-password.png"
keys key Return sleep 3000
check "it is mounted as a folder" 'dav_mounted'
check "the panel shows it" 'grep -q "server 127.0.0.1:$DAV_PORT mounted at $RT/gvfs/dav:host=127.0.0.1" "$AL"'
shot "$D/amber-servers-10-dav.png"
keys key End sleep 300 key F5 sleep 600 key Return sleep 1500
check "F5 copies from WebDAV" '[[ $(cat "$H/Kopie/z-dav.txt" 2>/dev/null) == "z serwera dav" ]]'
keys key alt+F1 sleep 600
shot "$D/amber-servers-11-places.png"
keys key Up sleep 200 key Return sleep 2000
check "the places disconnect it" '! dav_mounted'

# "Open in a new window" (the box under the line): another amber with both panels on
# the server, sharing the connection; its folders are not kept for the next start.
connect
keys key ctrl+u type "sftp://test-server$SSHD/srv" sleep 300
shot "$D/amber-servers-12-window-ask.png"
$TI move 364 496 sleep 200 click left sleep 400 >>"$D/ti.log" 2>&1
keys key Return sleep 3500
check "the server opens in a new window" 'grep -q "new window: $RT/jantar/servers/test-server" "$AL"'
W=$(pgrep -f -- "jantar-amber --no-remember $RT/jantar/servers/")
check "a second amber shows it" '[[ -n $W ]]'
shot "$D/amber-servers-13-window.png"
[[ -n $W ]] && kill $W 2>/dev/null
sleep 0.5
check "the first amber still runs" 'kill -0 $A 2>/dev/null'

# "sftp://host/": the server's root, which has no ".." (the first line is a folder
# there, not the way out to this computer).
connect
keys key ctrl+u type "sftp://test-server/" sleep 200 key Return sleep 3000
check "a slash alone: the root" 'grep -q "server test-server mounted at $RT/jantar/servers/test-server_$" "$AL"'
keys key Home sleep 200 key Return sleep 1200
check "the root has no .." \
    '[[ $(grep "panel 0: reading" "$AL" | tail -1) == *"reading $RT/jantar/servers/test-server_/"?* ]]'
shot "$D/amber-servers-7c-root.png"
keys key alt+F1 sleep 600 key Up sleep 200 key Return sleep 1500

keys key ctrl+q sleep 500
grep -iE 'panic' "$AL" >>"$RESULT" && fail "panic" || pass "no panics"
kill "$A" 2>/dev/null || true
