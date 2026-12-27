#!/usr/bin/env bash
# The "Jantar Kiosk" session (jantar-kiosk) in headless labwc, from a prefix like the installed
# one: refused without a program; the program covers the screen, shortcuts do not close it or
# start anything, it is started again when it ends, and nothing is left after the session. Then
# a page in a browser, started again when a visitor has left.
#
#   tools/scenarios/kiosk.sh [--no-build]
#
# Needs foot, grim and xkbcli (libxkbcommon-tools). Results (PASS/FAIL lines) in
# target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
OUT=$ROOT/target/run-nested
RESULT=$OUT/result.txt
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-kiosk.XXXXXX")
SESSION=
cleanup() {
    [[ -n $SESSION ]] && kill "$SESSION" 2>/dev/null
    rm -rf "$SCRATCH"
}
trap cleanup EXIT
if [[ ${1:-} != --no-build ]]; then
    cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
fi
mkdir -p "$OUT" "$SCRATCH"/{bin,share/jantar,config/jantar/labwc,state,run}
chmod 700 "$SCRATCH/run"
: >"$RESULT"
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }

cp "$ROOT/target/release/jantar-shell" "$ROOT"/dist/session/jantar-{session,kiosk} "$SCRATCH/bin/"
cp -r "$ROOT/dist/labwc" "$ROOT/dist/labwc-kiosk" "$SCRATCH/share/jantar/"
# A configuration of the normal session: the kiosk must not take it.
cp "$ROOT"/dist/labwc/* "$SCRATCH/config/jantar/labwc/"
cat >"$SCRATCH/program" <<SH
#!/bin/sh
echo "\$XKB_DEFAULT_OPTIONS" >"$SCRATCH/options"
echo started >>"$SCRATCH/starts"
# It draws its own title bar, as browsers do: a right click there asks labwc for its window menu.
# No echo and no text cursor: the pictures would show the keys, which do reach the program.
exec foot -o csd.preferred=client sh -c 'stty -echo; printf "\\033[?25l"; sleep 1; stty size >"$SCRATCH/size"; exec sleep 1000'
SH
chmod +x "$SCRATCH/program"

unset WAYLAND_DISPLAY JANTAR_LABWC_CONFIG JANTAR_LABWC_SHIPPED JANTAR_LABWC_DIR
export PATH="$SCRATCH/bin:$PATH" XDG_RUNTIME_DIR=$SCRATCH/run XDG_CONFIG_HOME=$SCRATCH/config \
    XDG_STATE_HOME=$SCRATCH/state WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
starts() { wc -l <"$SCRATCH/starts" 2>/dev/null || echo 0; }

timeout 10 jantar-kiosk >"$OUT/kiosk-empty.log" 2>&1
code=$?
check "no session without a program" '[[ $code == 1 ]] && grep -q "url and command are empty" "$OUT/kiosk-empty.log"'

printf '[kiosk]\ncommand = "%s/program"\n' "$SCRATCH" >"$TOML"
timeout 10 jantar-kiosk >"$OUT/kiosk-off.log" 2>&1
code=$?
check "no session while the kiosk is off" '[[ $code == 1 ]] && grep -q "the kiosk is off" "$OUT/kiosk-off.log"'

printf '[kiosk]\nenabled = true\ncommand = "%s/program"\n' "$SCRATCH" >"$TOML"
jantar-kiosk >"$OUT/labwc.log" 2>&1 &
SESSION=$!
sleep 3
export WAYLAND_DISPLAY=wayland-0
TI="$ROOT/target/release/jantar-testinput extent 1280 720"
check "the program runs" '[[ $(starts) == 1 ]] && pgrep -f "^sleep 1000" >/dev/null'
check "it covers the screen" '[[ $(cut -d" " -f2 "$SCRATCH/size") -gt 150 ]]'
check "no shell and no other programs" '! pgrep -f "^jantar-shell$" >/dev/null'
# Without the option the keys are there: a missing xkbcli must not pass.
console_keys() { xkbcli compile-keymap --layout pl --options "$1" | grep -A3 "key <FK" | grep -c Switch_VT; }
check "no console keys on the keyboard" \
    '[[ $(console_keys "") == 12 && $(console_keys "$(cat "$SCRATCH/options")") == 0 ]]'
# The pointer is in the pictures: at the same place in both.
$TI move 600 300 sleep 200 click left sleep 500 >"$OUT/ti.log" 2>&1
grim "$OUT/kiosk-1.png"
$TI key alt+F4 sleep 400 key super+Return sleep 400 \
    key alt+F2 sleep 400 key F12 sleep 400 move 600 300 sleep 200 click right sleep 800 >>"$OUT/ti.log" 2>&1
grim "$OUT/kiosk-2.png"
check "shortcuts and clicks change nothing" '[[ $(starts) == 1 ]] && cmp -s "$OUT/kiosk-1.png" "$OUT/kiosk-2.png"'

# The second click is where labwc's own menu has Minimize; here it closes an empty menu.
$TI move 600 10 sleep 200 click right sleep 500 move 640 27 sleep 200 click left sleep 500 \
    move 600 300 sleep 300 >>"$OUT/ti.log" 2>&1
grim "$OUT/kiosk-3.png"
check "the window menu does nothing" '[[ $(starts) == 1 ]] && cmp -s "$OUT/kiosk-1.png" "$OUT/kiosk-3.png"'
# The program's own minimize button leaves an empty screen: a click there brings it back.
$TI move 1215 13 sleep 200 click left sleep 500 move 600 300 sleep 300 >>"$OUT/ti.log" 2>&1
grim "$OUT/kiosk-4.png"
$TI click left sleep 500 >>"$OUT/ti.log" 2>&1
grim "$OUT/kiosk-5.png"
check "a minimized program comes back with a click" \
    '! cmp -s "$OUT/kiosk-1.png" "$OUT/kiosk-4.png" && cmp -s "$OUT/kiosk-1.png" "$OUT/kiosk-5.png"'

pkill -f "^sleep 1000"
sleep 3
check "started again when it ends" '[[ $(starts) == 2 ]] && pgrep -f "^sleep 1000" >/dev/null'

# The compositor dies and the login manager starts the session again at once, on the same socket.
pkill -9 -P "$SESSION" 2>/dev/null
kill -9 "$SESSION"
wait "$SESSION" 2>/dev/null
rm -f "$SCRATCH"/run/wayland-*
jantar-kiosk >"$OUT/labwc-2.log" 2>&1 &
SESSION=$!
sleep 6
check "one program after a crash and a new session" \
    '[[ $(pgrep -fc "^jantar-shell kiosk") == 1 && $(pgrep -fc "^sleep 1000") == 1 ]]'

kill "$SESSION"
wait "$SESSION" 2>/dev/null
SESSION=
sleep 3
check "nothing left after the session" '! pgrep -f "^jantar-shell kiosk" >/dev/null && ! pgrep -f "^sleep 1000" >/dev/null'

# A page in a browser (a stand-in that writes down its arguments), started again after 4
# "minutes" (seconds here) without use, but only when somebody was there.
cat >"$SCRATCH/bin/firefox" <<SH
#!/bin/sh
echo "\$*" >>"$SCRATCH/pages"
exec foot sh -c 'exec sleep 1000'
SH
chmod +x "$SCRATCH/bin/firefox"
pages() { wc -l <"$SCRATCH/pages" 2>/dev/null || echo 0; }
cp "$SCRATCH/bin/firefox" "$SCRATCH/bin/google-chrome"
cp "$SCRATCH/bin/firefox" "$SCRATCH/bin/google-chrome-stable"
printf '[kiosk]\nenabled = true\nurl = "example.org"\nbrowser = "google-chrome"\n' >"$TOML"
check "a browser by its other name" 'jantar-shell kiosk --check >/dev/null 2>&1'

printf '[kiosk]\nenabled = true\nurl = "example.org/start"\nbrowser = "firefox"\ncommand = "false"\nrestart_after = 4\n' >"$TOML"
rm -f "$SCRATCH"/run/wayland-*
JANTAR_IDLE_UNIT_MS=1000 jantar-kiosk >"$OUT/labwc-3.log" 2>&1 &
SESSION=$!
sleep 7.5
check "a page in a private window" '[[ $(cat "$SCRATCH/pages") == "--kiosk --private-window https://example.org/start" ]]'
check "untouched it stays" '[[ $(pages) == 1 ]]'
$TI move 300 300 sleep 200 click left sleep 1500 move 320 300 sleep 100 >>"$OUT/ti.log" 2>&1
sleep 2
check "in use it stays" '[[ $(pages) == 1 ]]'
sleep 5
check "started again when the visitor left" '[[ $(pages) == 2 && $(pgrep -fc "^sleep 1000") == 1 ]]'
sleep 6
check "and only once" '[[ $(pages) == 2 ]]'
# From another computer through SSH: nothing of the session in the environment.
env -u WAYLAND_DISPLAY jantar-shell kiosk --off >"$OUT/kiosk-off.log" 2>&1
sleep 2
check "turned off from outside: the session ends" '! kill -0 "$SESSION" 2>/dev/null && grep -q "session was ended" "$OUT/kiosk-off.log"'
timeout 10 jantar-kiosk >"$OUT/kiosk-off.log" 2>&1
check "and does not start again" 'grep -q "the kiosk is off" "$OUT/kiosk-off.log"'
wait "$SESSION" 2>/dev/null
SESSION=
check "nothing left of it" '! pgrep -f "^jantar-shell kiosk" >/dev/null && ! pgrep -f "^sleep 1000" >/dev/null'
cp "$SCRATCH/state/jantar/jantar-kiosk.log" "$OUT/kiosk-idle.log"

cat "$RESULT"
! grep -q '^FAIL' "$RESULT"
