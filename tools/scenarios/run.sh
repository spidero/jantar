#!/usr/bin/env bash
# The run dialog (Alt+F2, `jantar-shell msg run`) in headless labwc: typing finds an
# installed application and Enter starts it; a typed command starts as typed; Esc closes.
#
#   tools/scenarios/run.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-run.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/bin"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    # An application that leaves a mark when started.
    printf '#!/bin/sh\ntouch "%s/notes-ran"\n' "$SCRATCH" >"$SCRATCH/bin/test-notes"
    chmod +x "$SCRATCH/bin/test-notes"
    printf '[Desktop Entry]\nType=Application\nName=Notatnik testowy\nGenericName=Edytor tekstu\nExec=%s/bin/test-notes\nIcon=accessories-text-editor\n' \
        "$SCRATCH" >"$SCRATCH/data/applications/test-notes.desktop"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    # Only the test's application (nothing real starts), with the system's icons.
    mkdir -p "$SCRATCH/sys" && ln -s /usr/share/icons "$SCRATCH/sys/icons"
    mkdir -p "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/sys \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    # labwc starts with the generated configuration (Alt+F2 included).
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 --labwc "$SCRATCH/labwc" \
        --script "$ROOT/tools/scenarios/run.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# Typing and Enter in one call: the virtual keyboard goes away with it.
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
msg() { "$BIN" msg "$@" >>"$D/ti.log" 2>&1; }

$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
check "run command answers" '"$BIN" msg run | grep -q ok'
sleep 0.8
shot "$D/run-1-empty.png"
check "dialog opens" 'grep -q "run dialog opened" "$LOG"'

# An application found by its name; the screenshot while it is listed.
keys type notat sleep 1500 key Return sleep 600 &
K=$!
sleep 1.6
shot "$D/run-2-app.png"
wait $K
sleep 0.5
check "application starts" '[[ -e $SCRATCH/notes-ran ]]'
check "dialog closes after start" '[[ $(grep -c "run dialog closed" "$LOG") -ge 1 ]]'

# A command with its arguments, the dialog opened by Alt+F2 (a new virtual keyboard
# takes the focus away, so the keys open it in the same call).
check "Alt+F2 reaches labwc" 'grep -q "key=\"A-F2\"" "$JANTAR_LABWC_DIR/rc.xml"'
keys key alt+F2 sleep 600 type "touch $SCRATCH/cmd-ran" sleep 1500 key Return sleep 600 &
K=$!
sleep 1.6
shot "$D/run-3-command.png"
wait $K
sleep 0.5
check "typed command runs" '[[ -e $SCRATCH/cmd-ran ]]'

# Esc closes; a second "run" toggles it off.
msg run
sleep 0.6
keys key Escape sleep 300
check "escape closes" '[[ $(grep -c "run dialog closed" "$LOG") -ge 3 ]]'
msg run
sleep 0.4
msg run
sleep 0.4
check "run again closes" '[[ $(grep -c "run dialog closed" "$LOG") -ge 4 ]]'
check "shell still runs" 'kill -0 $P 2>/dev/null'
