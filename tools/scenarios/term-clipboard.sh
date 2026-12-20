#!/usr/bin/env bash
# Copy and paste in jantar-term, in headless labwc: the right-click menu (copy greyed out
# without a selection, keys shown), select all + copy from the menu, Ctrl+Insert, the
# question before pasting several lines (Escape pastes nothing, "Paste" runs them) and
# "Terminal settings…" starting jantar-settings (a dummy in PATH).
#
#   tools/scenarios/term-clipboard.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-term-clip.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/bin" "$SCRATCH/desk"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
columns = 90
rows = 20
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    # "Terminal settings…" runs this instead of the real program.
    printf '#!/bin/sh\necho "$@" >"%s/settings-args"\n' "$SCRATCH" >"$SCRATCH/bin/jantar-settings"
    chmod +x "$SCRATCH/bin/jantar-settings"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-term || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/term-clipboard.sh"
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
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }

PS1='$ ' "$REL/jantar-term" --standalone -e sh >"$D/term.log" 2>&1 &
TP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 1.5
keys move 640 300 sleep 200 click left sleep 300 type "cd $SCRATCH; echo alfa beta; echo gamma" key Return sleep 600

# The menu without a selection: "Copy" greyed out.
$TI move 640 300 sleep 200 click right sleep 800 >>"$D/ti.log" 2>&1
shot "$D/term-menu-1.png"
check "the terminal runs" 'kill -0 $TP 2>/dev/null'
keys key Escape sleep 400

# Select all, then copy from the menu (Down goes to the first enabled line: Copy).
keys key ctrl+shift+a sleep 400
$TI move 640 300 sleep 200 click right sleep 800 >>"$D/ti.log" 2>&1
shot "$D/term-menu-2-selected.png"
keys key Down sleep 200 key Return sleep 600
check "copy from the menu" 'wl-paste -n 2>/dev/null | grep -q "alfa beta"'

# Ctrl+Insert copies too.
printf 'x' | wl-copy
keys key ctrl+Insert sleep 600
check "Ctrl+Insert copies" 'wl-paste -n 2>/dev/null | grep -q gamma'

# Several lines: asked first; Escape pastes nothing.
printf 'touch p1\ntouch p2\n' | wl-copy
keys key ctrl+shift+v sleep 800
shot "$D/term-paste-question.png"
keys key Escape sleep 600
check "Escape pastes nothing" '[[ ! -e $SCRATCH/p1 ]]'
# "Paste" (the first enabled line) runs both.
keys key ctrl+shift+v sleep 800 key Down sleep 200 key Return sleep 800
check "confirmed paste runs the lines" '[[ -e $SCRATCH/p1 && -e $SCRATCH/p2 ]]'
# One line is pasted at once.
printf 'touch p3' | wl-copy
keys key ctrl+shift+v sleep 600 key Return sleep 600
check "one line pasted without a question" '[[ -e $SCRATCH/p3 ]]'

# "Terminal settings…": the last line (Up from nothing wraps to it).
$TI move 640 300 sleep 200 click right sleep 800 >>"$D/ti.log" 2>&1
keys key Up sleep 200 key Return sleep 1000
check "settings start on the terminal page" 'grep -q "^--page terminal$" "$SCRATCH/settings-args" 2>/dev/null'
shot "$D/term-after.png"

kill "$TP" 2>/dev/null
wait "$TP" 2>/dev/null || true
