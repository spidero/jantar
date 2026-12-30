#!/usr/bin/env bash
# The "Program sets" page of jantar-settings in headless labwc, with stand-ins for pkexec,
# dpkg-query and jantar-term: install a set (the bar follows the log), close the window half
# way and open it again, a set that fails, removing one in a terminal, a system without sets.
#
#   tools/scenarios/sets.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-sets.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH"/{config/jantar,data,state,desk,bin,sets-state}
    printf 'version = 1\n[wallpaper]\nmode = "single"\ncolor = "#14243a"\n[term]\nautostart = false\n' \
        >"$SCRATCH/config/jantar/jantar.toml"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    echo dev >"$SCRATCH/installed"
    # The installer's log and lock, as the real one keeps them; "games" cannot be installed.
    cat >"$SCRATCH/bin/pkexec" <<'SH'
#!/bin/bash
echo "$*" >>"$SCRATCH/pkexec.log"
set=${!#} S=$SCRATCH/sets-state
exec 9>"$S/lock"; flock 9; exec >"$S/log" 2>&1
echo "Get:1 http://deb.debian.org/debian trixie InRelease"
sleep 0.5
echo "== jantar-metapackage-$set"
for p in 20 60 100; do echo "dlstatus:$p:$p.0000:Retrieving file"; sleep 0.8; done
for p in 20 50; do echo "pmstatus:gimp:$p.0000:Unpacking gimp"; sleep 0.8; done
if [[ $set == games ]]; then
    echo "jantar-metapackage-installer: games needs 7000 MB of free space, there is 900 MB"
    echo "jantar-metapackage-installer: not installed: games"
    echo "== failed: games"
    exit 1
fi
sleep "${SLOW:-0.5}"
echo "$set" >>"$SCRATCH/installed"
echo "== done"
SH
    printf '#!/bin/sh\nsed "s/.*/jantar-metapackage-& installed/" "$SCRATCH/installed"\n' >"$SCRATCH/bin/dpkg-query"
    printf '#!/bin/sh\necho "$*" >>"$SCRATCH/term.log"\n' >"$SCRATCH/bin/jantar-term"
    printf '#!/bin/sh\n' >"$SCRATCH/bin/jantar-metapackage-installer"
    chmod +x "$SCRATCH/bin/"*
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH \
        JANTAR_SETS_DIR=$ROOT/dist/sets JANTAR_SETS_STATE=$SCRATCH/sets-state
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 50 --script "$ROOT/tools/scenarios/sets.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
click() { ti move "$1" "$2" sleep 200 click left sleep 300; }
page() {
    "$REL/jantar-settings" --page sets >>"$D/settings.log" 2>&1 &
    SP=$!
    sleep 1.8
}
close() {
    kill "$SP" 2>/dev/null
    wait "$SP" 2>/dev/null || true
}
: >"$D/settings.log"
ti move 5 5 sleep 300 # warm up the virtual pointer
page
shot "$D/sets-1.png"
check "nothing runs by looking" '[[ ! -e $SCRATCH/pkexec.log ]]'

# Places at 1280x720, tied to the page's spacing.
click 917 262 # the office set
sleep 1.6
shot "$D/sets-2-progress.png"
check "asked for the office set" 'grep -q "/jantar-metapackage-installer install --log office$" "$SCRATCH/pkexec.log"'
close
check "closing the window does not stop it" '! flock -n -s "$SCRATCH/sets-state/lock" true'
page
shot "$D/sets-3-again.png"
sleep 3.8
shot "$D/sets-4-done.png"
check "it is installed" 'grep -qx office "$SCRATCH/installed"'

click 917 452
sleep 5.5
shot "$D/sets-5-failed.png"
check "one that fails is not installed" 'grep -q "log games" "$SCRATCH/pkexec.log" && ! grep -qx games "$SCRATCH/installed"'
click 934 321 # remove the office set
check "removing goes to a terminal" 'grep -q "sudo jantar-metapackage-installer remove office;" "$SCRATCH/term.log"'
check "the window still runs" 'kill -0 $SP 2>/dev/null && ! grep -q panicked "$D/settings.log"'
close

JANTAR_SETS_DIR=$SCRATCH/none page
shot "$D/sets-6-none.png"
check "without the sets nothing breaks" 'kill -0 $SP 2>/dev/null && ! grep -q panicked "$D/settings.log"'
close
