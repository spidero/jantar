#!/usr/bin/env bash
# The login and password of the remote desktop, on the "Plugins" page of jantar-settings in
# headless labwc: one typed, one too short, one made up. wayvnc is not needed.
#
#   tools/scenarios/remote-login.sh [--no-build]
#
# Needs ssh-keygen. Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1
# on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-remote-login.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/sys/jantar/plugins"
    cp -r "$ROOT/dist/remote" "$SCRATCH/sys/jantar/plugins/remote"
    ln -s /usr/share/icons "$SCRATCH/sys/icons"
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[term]\nautostart = false\n' \
        >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" \
            -p jantar-shell -p jantar-settings -p jantar-remote -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data \
        XDG_DATA_DIRS=$SCRATCH/sys XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} \
        JANTAR_PLUGIN_CATALOG=file://$SCRATCH/none SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/remote-login.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI=$REL/jantar-testinput
D=$(dirname "$LOG")
VNC=$XDG_CONFIG_HOME/wayvnc
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
ti() { $TI "$@" >>"$D/ti.log" 2>&1; }
click() { ti extent 1280 720 move "$1" "$2" sleep 200 click left sleep 700; }
keys() { ti key Shift_L sleep 400 "$@" sleep 400; }

# Between the window and the program: note the arguments, which other users can read.
mkdir -p "$SCRATCH/bin"
printf '#!/bin/sh\necho "$@" >>"%s/arguments"\nexec "%s/jantar-remote" "$@"\n' "$SCRATCH" "$REL" \
    >"$SCRATCH/bin/jantar-remote"
chmod +x "$SCRATCH/bin/jantar-remote"
PATH=$SCRATCH/bin:$PATH "$REL/jantar-settings" --page plugins >"$D/settings.log" 2>&1 &
SP=$!
ti move 5 5 sleep 300 # warm up the virtual pointer
sleep 2
shot "$D/remote-login-0.png"

# Places at 1280x720, tied to the page's spacing.
click 935 330 # Settings
shot "$D/remote-login-1.png"
value() { sed -n "s/^$1=//p" "$VNC/config" 2>/dev/null; }
check "nothing is written by looking" '[[ ! -e $VNC ]]'

click 865 544 # the password
keys type "short"
click 946 583 # Save: off
shot "$D/remote-login-2-short.png"
check "a short password is not saved" '[[ ! -e $VNC ]]'
keys key End
click 865 544
keys type "-but-now-long"
click 946 583 # Save
sleep 4 # the key takes a while
shot "$D/remote-login-3-saved.png"
check "the password is saved" '[[ $(value password) == short-but-now-long ]]'
check "the login is the user's" '[[ $(value username) == "$(id -un)" ]]'
check "there is a key" '[[ -s $(value rsa_private_key_file) ]]'
check "only the user reads them" '[[ $(stat -c %a "$VNC" "$VNC"/config "$VNC"/rsa_key.pem | xargs) == "700 600 600" ]]'

click 865 503 # the login
keys key End type "2"
click 852 583 # Make one up and save
sleep 1
shot "$D/remote-login-4-made-up.png"
check "one made up replaces it" '[[ $(value password) != short* && $(value password | wc -m) -ge 20 ]]'
check "with the login typed" '[[ $(value username) == "$(id -un)2" ]]'
check "no password in arguments" '[[ $(sort -u "$SCRATCH/arguments" | xargs) == "login state" ]]'
check "none in jantar.toml and logs" '! grep -qF -e "$(value password)" -e short-but "$XDG_CONFIG_HOME/jantar/jantar.toml" "$D/settings.log" "$LOG"'
check "the window still runs" 'kill -0 $SP 2>/dev/null'
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
