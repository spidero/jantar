#!/usr/bin/env bash
# The time server on the "Date and time" page: dist/time/time-server on trees that look like
# Ubuntu, Fedora and a system with systemd-timesyncd, then the page itself in headless labwc,
# with stand-ins for pkexec, systemctl, chronyc and chronyd. Nothing of this computer's is
# changed. The page's zone and "time from the internet" are this computer's own (read only):
# the field shows only where the latter is on.
#
#   tools/scenarios/time-server.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-time.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH"/{config/jantar,data,state,desk,bin} "$SCRATCH"/ubuntu/etc/chrony/{sources.d,conf.d} \
        "$SCRATCH/fedora/etc" "$SCRATCH/timesyncd/usr/lib/systemd" "$SCRATCH/other/etc"
    printf 'version = 1\n[term]\nautostart = false\n' >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf 'sourcedir /run/chrony-dhcp\nsourcedir /etc/chrony/sources.d\nmakestep 1 3\n' >"$SCRATCH/ubuntu/etc/chrony/chrony.conf"
    printf 'pool 1.ntp.ubuntu.com iburst\npool 2.ntp.ubuntu.com iburst\npool 3.ntp.ubuntu.com iburst\n' \
        >"$SCRATCH/ubuntu/etc/chrony/sources.d/ubuntu-ntp-pools.sources"
    printf '# server commented.org\npool 2.fedora.pool.ntp.org iburst\nsourcedir /run/chrony-dhcp\n' >"$SCRATCH/fedora/etc/chrony.conf"
    : >"$SCRATCH/timesyncd/usr/lib/systemd/systemd-timesyncd"
    # The units in $ACTIVE run; what is done to them is written down.
    cat >"$SCRATCH/bin/systemctl" <<SH
#!/bin/sh
if [ "\$1" = is-active ]; then case " \$ACTIVE " in *" \$3 "*) exit 0 ;; *) exit 3 ;; esac; fi
echo "systemctl \$*" >>"$SCRATCH/done.log"
SH
    cat >"$SCRATCH/bin/chronyc" <<SH
#!/bin/sh
[ "\$1" = reload ] && { echo "chronyc \$*" >>"$SCRATCH/done.log"; exit; }
echo '^,*,1.ntp.ubuntu.com,2,8,377,52,0.0,0.0,0.02'
[ -e "$SCRATCH/answers" ] && echo '^,+,ntp.example.org,1,6,17,5,0.0,0.0,0.01' || echo '^,?,ntp.example.org,0,6,0,-,0.0,0.0,0.0'
SH
    printf '#!/bin/sh\n' >"$SCRATCH/bin/chronyd"
    cat >"$SCRATCH/bin/pkexec" <<SH
#!/bin/sh
echo "\$*" >>"$SCRATCH/pkexec.log"
[ -e "$SCRATCH/refuse" ] && exit 126
exec "\$@"
SH
    printf '#!/bin/sh\necho FallbackNTPServers=0.debian.pool.ntp.org 1.debian.pool.ntp.org\necho ServerName=0.debian.pool.ntp.org\n' >"$SCRATCH/bin/timedatectl"
    chmod +x "$SCRATCH/bin/"*
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi

    # The script by itself.
    RESULT=$SCRATCH/script-result
    TS=$ROOT/dist/time/time-server
    on() { tree=$1; shift; PATH=$SCRATCH/bin:$PATH JANTAR_TIME_ROOT=$SCRATCH/$tree "$TS" "$@"; }
    cp "$SCRATCH/fedora/etc/chrony.conf" "$SCRATCH/fedora.before"
    export ACTIVE="chronyd.service"
    check "Fedora: the system's server" '[[ $(on fedora show) == *"server="$'"'\n'"'"system=2.fedora.pool.ntp.org"* ]]'
    check "Fedora: set twice, one line" 'on fedora set a.example.org && on fedora set b.example.org && [[ $(grep -c "^server " "$SCRATCH/fedora/etc/chrony.conf") == 1 ]]'
    check "Fedora: read back" '[[ $(on fedora show) == *"server=b.example.org"* ]]'
    check "Fedora: the service is restarted" 'grep -q "systemctl restart chronyd.service" "$SCRATCH/done.log"'
    check "Fedora: reset gives the file back" 'on fedora reset && cmp "$SCRATCH/fedora/etc/chrony.conf" "$SCRATCH/fedora.before"'
    ACTIVE="systemd-timesyncd.service"
    check "timesyncd: set and read back" 'on timesyncd set 2001:db8::1 && [[ $(on timesyncd show) == *"server=2001:db8::1"*"system=0.debian"* ]]'
    check "timesyncd: this server first, then the system's" '[[ $(grep "^NTP=" "$SCRATCH/timesyncd/etc/systemd/timesyncd.conf.d/jantar.conf" | xargs) == "NTP= NTP=2001:db8::1 0.debian.pool.ntp.org 1.debian.pool.ntp.org" ]]'
    check "timesyncd: reset" 'on timesyncd reset && [[ ! -e $SCRATCH/timesyncd/etc/systemd/timesyncd.conf.d/jantar.conf ]]'
    ACTIVE=
    check "bad names are refused" '! on ubuntu set "a b" 2>/dev/null && ! on ubuntu set "-x" 2>/dev/null && ! on ubuntu set "a
server b" 2>/dev/null && ! on ubuntu set "" 2>/dev/null && [[ ! -e $SCRATCH/ubuntu/etc/chrony/sources.d/jantar.sources ]]'
    check "an unknown service is left alone" '[[ $(on other show) == "service=" ]] && ! on other set a.org 2>/dev/null'
    unset RESULT

    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH \
        ACTIVE=chronyd.service JANTAR_TIME_ROOT=$SCRATCH/ubuntu JANTAR_TIME_SERVER=$TS
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 45 --script "$ROOT/tools/scenarios/time-server.sh"
    cat "$SCRATCH/script-result" | tee -a "$ROOT/target/run-nested/result.txt"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
OWN=$SCRATCH/ubuntu/etc/chrony/sources.d/jantar.sources
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
click() { ti move "$1" "$2" sleep 200 click left sleep 700; }
keys() { ti key Shift_L sleep 300 "$@" sleep 500; }
"$REL/jantar-settings" --page clock >"$D/settings.log" 2>&1 &
SP=$!
ti move 5 5 sleep 300 # warm up the virtual pointer
sleep 2
shot "$D/time-1.png"
check "nothing is asked by looking" '[[ ! -e $SCRATCH/pkexec.log ]]'

# Places at 1280x720, tied to the page's spacing.
click 767 228 # the field
keys type "zly serwer" key Return
shot "$D/time-2-bad.png"
check "a bad name asks for no password" '[[ ! -e $SCRATCH/pkexec.log ]]'
keys key ctrl+a type "ntp.example.org"
touch "$SCRATCH/refuse"
click 918 228 # Set
check "the administrator is asked" 'grep -q "time-server set ntp.example.org" "$SCRATCH/pkexec.log"'
check "refused: nothing is written" '[[ ! -e $OWN ]]'
rm "$SCRATCH/refuse"
click 918 228
check "the server is written" 'grep -q "^server ntp.example.org iburst prefer" "$OWN"'
check "chrony reads it at once" 'grep -q "chronyc reload sources" "$SCRATCH/done.log"'
shot "$D/time-3-set.png"
touch "$SCRATCH/answers"
sleep 10.5
shot "$D/time-4-answers.png"
click 720 264 # Back to the default
check "the default again" '[[ ! -e $OWN ]] && grep -q "time-server reset" "$SCRATCH/pkexec.log"'
shot "$D/time-5-default.png"
check "the window still runs" 'kill -0 $SP 2>/dev/null && ! grep -q panicked "$D/settings.log"'
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
