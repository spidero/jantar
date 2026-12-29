#!/usr/bin/env bash
# amber and an FTPS server (TLS asked for after connecting, as ftps:// means): gvfs's
# question about the server's self-signed certificate and its login are asked in
# amber's dialogs, the server is mounted as a folder, F5 copies from it and to it, the
# places disconnect it. Runs its own FTPS server (tools/scenarios/ftps-server.py, as
# the user, on a free port) and amber in a D-Bus session and runtime folder of its own
# (so gvfs and its folders stay out of the real session); works only in a scratch folder.
#
#   tools/scenarios/amber-ftps.sh [--no-build]
#
# Needs dbus-run-session, gio, gvfs-backends (gvfsd-ftp), gvfs-fuse, openssl and
# pyftpdlib with pyOpenSSL (python3-pyftpdlib, python3-openssl). Results (PASS/FAIL
# lines) in target/run-nested/result.txt, screenshots amber-ftps-*.png next to it; exit
# status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    for p in dbus-run-session gio openssl /usr/libexec/gvfsd-fuse /usr/libexec/gvfsd-ftp; do
        command -v "$p" >/dev/null || { echo "missing: $p" >&2; exit 1; }
    done
    python3 -c 'import pyftpdlib, OpenSSL' 2>/dev/null ||
        { echo "missing: pyftpdlib or pyOpenSSL (python3-pyftpdlib python3-openssl)" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-amber-ftps.XXXXXX")
    cleanup() {
        [[ -n ${FTP_PID:-} ]] && kill "$FTP_PID" 2>/dev/null
        local m
        for m in $(awk '{print $5}' /proc/self/mountinfo | grep "^$SCRATCH/rt/"); do
            fusermount3 -u "$m" 2>/dev/null
        done
        rm -rf "$SCRATCH"
    }
    trap cleanup EXIT
    FTP=$SCRATCH/ftp
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/home/Kopie" "$SCRATCH/rt" "$FTP/root/docs"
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
sidebar = false         # the keys below are counted without it
confirm_quit = false    # Ctrl+Q quits at once
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf 'z serwera ftps\n' >"$FTP/root/z-ftps.txt"
    printf 'na serwer\n' >"$SCRATCH/home/Kopie/do-serwera.txt"
    # The server: login ola / tajne, a certificate signed by itself.
    openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=localhost -days 2 \
        -keyout "$FTP/key.pem" -out "$FTP/cert.pem" 2>/dev/null || exit 1
    FTP_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
    python3 "$ROOT/tools/scenarios/ftps-server.py" "$FTP/root" "$FTP_PORT" ola tajne "$FTP/cert.pem" \
        "$FTP/key.pem" 2>"$FTP/server.log" &
    FTP_PID=$!
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput \
            -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        XDG_DATA_DIRS=$SCRATCH/none JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH FTP FTP_PORT \
        HOME=$SCRATCH/home JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/amber-ftps.sh"
    cp "$FTP/server.log" "$ROOT/target/run-nested/amber-ftps-server.log" 2>/dev/null
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
H=$SCRATCH/home
AL=$D/amber-ftps.log
CONF=$SCRATCH/config/jantar/jantar.toml
RT=$SCRATCH/rt
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
ftp_mounted() { [[ -d $RT/gvfs/ftps:host=127.0.0.1,port=$FTP_PORT ]]; }

: >"$AL"
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer

# amber with a D-Bus session and runtime folder of its own: gvfs starts in there.
case $WAYLAND_DISPLAY in
/*) WL=$WAYLAND_DISPLAY ;;
*) WL=$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ;;
esac
XDG_RUNTIME_DIR=$RT WAYLAND_DISPLAY=$WL XDG_DATA_DIRS=/usr/local/share:/usr/share dbus-run-session -- \
    env XDG_DATA_DIRS="$XDG_DATA_DIRS" "$REL/jantar-amber" "$H" "$H/Kopie" >>"$AL" 2>&1 &
A=$!
sleep 2
check "amber runs" 'kill -0 $A 2>/dev/null'

# Ctrl+N: the connect dialog; ftps:// goes through gvfs.
keys key ctrl+n sleep 600
keys key ctrl+u type "ftps://127.0.0.1:$FTP_PORT/" sleep 200 key Return sleep 3000
check "FTPS goes through gvfs" 'grep -q "server: connecting to ftps://127.0.0.1:$FTP_PORT/ (Gio)" "$AL"'
check "nothing mounted before the certificate is accepted" '! ftp_mounted'
shot "$D/amber-ftps-1-certificate.png"
# The certificate's question: its first answer (Yes) is the default.
keys key Return sleep 1500
shot "$D/amber-ftps-2-user.png"
keys key ctrl+u type "ola" sleep 200 key Return sleep 1000 type "tajne" sleep 300
shot "$D/amber-ftps-3-password.png"
keys key Return sleep 3500
check "it is mounted as a folder" 'ftp_mounted'
check "the panel shows it" 'grep -q "server 127.0.0.1:$FTP_PORT mounted at $RT/gvfs/ftps:host=127.0.0.1" "$AL"'
check "over TLS: the server logged the user in" 'grep -q "USER .ola. logged in" "$FTP/server.log"'
check "the server is kept" 'grep -q "^servers = \\[\"ftps://127.0.0.1:$FTP_PORT/\"\\]" "$CONF"'
shot "$D/amber-ftps-4-mounted.png"

# Its files as anywhere: .., docs, z-ftps.txt; F5 copies to Kopie.
keys key End sleep 300 key F5 sleep 600 key Return sleep 2000
check "F5 copies a file from the server" '[[ $(cat "$H/Kopie/z-ftps.txt" 2>/dev/null) == "z serwera ftps" ]]'

# And to it: in Kopie (.., do-serwera.txt, z-ftps.txt) the second line, F5 to the server.
keys key Tab sleep 300 key Home sleep 200 key Down sleep 200 key F5 sleep 600 key Return sleep 2500
check "F5 copies a file to the server" '[[ $(cat "$FTP/root/do-serwera.txt" 2>/dev/null) == "na serwer" ]]'
shot "$D/amber-ftps-5-copied.png"

# The places (the server's panel active) disconnect it: their last line.
keys key Tab sleep 300 key alt+F1 sleep 600
shot "$D/amber-ftps-6-places.png"
keys key Up sleep 200 key Return sleep 2500
check "the places disconnect it" '! ftp_mounted'

keys key ctrl+q sleep 500
grep -iE 'panic' "$AL" >>"$RESULT" && fail "panic" || pass "no panics"
kill "$A" 2>/dev/null || true
