#!/usr/bin/env bash
# The on-screen keyboard in headless labwc: its button comes onto the panel from the
# "Accessibility" page, shows and hides wvkbd, a letter clicked reaches the window, new
# colours restart it, and it ends with the shell. Without the program: a notification.
#
#   tools/scenarios/screen-keyboard.sh [--no-build]
#
# wvkbd-mobintl comes from PATH, or from the folder in WVKBD (an unpacked package).
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    PATH=${WVKBD:+$WVKBD:}$PATH
    command -v wvkbd-mobintl >/dev/null || { echo "needs wvkbd-mobintl (package wvkbd)"; exit 2; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-osk.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[theme]
scheme = "dark"
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "tasklist", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '#!/bin/sh\n' >"$SCRATCH/bin/gsettings"
    chmod +x "$SCRATCH/bin/"*
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings -p jantar-term || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH JANTAR_SETTINGS_SIZE=900x500
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 50 \
        --script "$ROOT/tools/scenarios/screen-keyboard.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
SHELL_PID=$(pgrep -n -x jantar-shell)
kb() { pgrep -P "$SHELL_PID" -x wvkbd-mobintl; }

"$REL/jantar-settings" --page accessibility >"$D/settings.log" 2>&1 &
SP=$!
ti move 640 300 sleep 300 # warm up the virtual pointer
sleep 2
ti scroll 6 sleep 600
shot "$D/osk-1-page.png"
kill "$SP"; wait "$SP" 2>/dev/null

sed -i 's/"spacer", "clock"/"spacer", "screen-keyboard", "clock"/' "$TOML"
sleep 1.2
check "nothing runs before the first click" '[[ -z $(kb) ]]'
"$REL/jantar-term" --standalone -e sh -c "cat >'$SCRATCH/typed'" >"$D/term.log" 2>&1 &
WP=$!
sleep 1.5
shot "$D/osk-2-button.png"
ti move 1197 700 sleep 200 click left sleep 1200
shot "$D/osk-3-shown.png"
FIRST=$(kb)
check "a click on the button starts wvkbd" '[[ -n $FIRST ]]'
# Two moves: wvkbd learns where the pointer is from a move over it, not from its coming.
key() { ti move "$(($1 + 9))" "$2" sleep 50 move "$1" "$2" sleep 150 click left sleep 250; }
key 127 562 # a
key 384 608 # x
key 256 654 # Cmp
key 127 562 # a: its accented letters
shot "$D/osk-3-accents.png"
key 1215 436 # ą
key 1184 654 # Enter
check "what is clicked is typed in the window" '[[ $(cat "$SCRATCH/typed") == axą ]]'
echo "typed: $(cat "$SCRATCH/typed")" >>"$RESULT"
grim -t ppm "$SCRATCH/shown.ppm"
check "the command hides it" '"$BIN" msg screen-keyboard-toggle | grep -q "keyboard hidden"'
sleep 0.6
grim -t ppm "$SCRATCH/hidden.ppm"
shot "$D/osk-4-hidden.png"
check "again: hidden, still there" '[[ $(kb) == "$FIRST" && $(cmp -l "$SCRATCH/shown.ppm" "$SCRATCH/hidden.ppm" | wc -l) -gt 50000 ]]'
"$BIN" msg screen-keyboard-toggle >/dev/null; sleep 0.6
sed -i 's/^scheme = "dark"/scheme = "light"/' "$TOML"
sleep 1.8
shot "$D/osk-5-light.png"
check "new colours: started again, shown" '[[ -n $(kb) && $(kb) != "$FIRST" ]] && grep -c "started wvkbd" "$LOG" | grep -q 2'
echo "memory of wvkbd: $(awk '/^Pss:/{print $2}' "/proc/$(kb)/smaps_rollup") KiB" >>"$RESULT"
kill "$WP"; wait "$WP" 2>/dev/null
kill -9 "$(kb)"; sleep 0.4
check "killed: the next click starts it" '"$BIN" msg screen-keyboard-toggle | grep -q shown && sleep 0.5 && [[ -n $(kb) ]]'
kill -9 "$(kb)"; sleep 0.3
printf '#!/bin/sh\necho unknown option >&2\nexit 1\n' >"$SCRATCH/bin/wvkbd-mobintl"; chmod +x "$SCRATCH/bin/wvkbd-mobintl"
"$BIN" msg screen-keyboard-toggle >/dev/null; sleep 1.4
shot "$D/osk-6-failed.png"
check "one that ends at once: a notification" 'grep -q "wvkbd ended right after its start" "$LOG" && grep -q "unknown option" "$LOG"'
check "no panic" '! grep -q "panicked" "$LOG" "$D/settings.log"'
