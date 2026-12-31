#!/usr/bin/env bash
# The clipboard widget in headless labwc: texts copied with wl-copy go to the history
# (newest first, a text copied again moves up, blank text and the primary selection are
# not kept, at most 10 entries), and pictures (a PNG as it was copied, with its size and a
# small preview, only as many and as large as the settings say); the widget's popup lists them, a click on a row puts
# that text on the clipboard again, the × removes one, "Clear" empties the history (and closes the popup).
#
#   tools/scenarios/clipboard.sh [--no-build]
#
# Needs wl-copy and wl-paste (wl-clipboard). Results (PASS/FAIL lines) in
# target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v wl-copy >/dev/null && command -v wl-paste >/dev/null || {
        echo "wl-copy and wl-paste are needed (apt install wl-clipboard)" >&2
        exit 1
    }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-clipboard.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clipboard", "clock"]
[term]
autostart = false
TOML
    cp "$ROOT/docs/screenshots/lock.png" "$ROOT/docs/screenshots/plugins.png" "$SCRATCH/"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state SCRATCH JANTAR_LOG=debug LANG=en_US.UTF-8
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --script "$ROOT/tools/scenarios/clipboard.sh"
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
count() { grep -o 'clipboard: [0-9]* in the history' "$LOG" | tail -1 | grep -o '[0-9]*'; }
copy() { wl-copy "$@"; sleep 0.4; }
paste() { timeout 2 wl-paste --no-newline 2>/dev/null; }
popup() {
    $TI move 1197 700 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
    read -r PX PY PH < <(grep 'clipboard popup placed at' "$LOG" | tail -1 |
        sed -E 's/.*placed at (-?[0-9]+) (-?[0-9]+) .*Some\(\([0-9]+, ([0-9]+)\)\).*/\1 \2 \3/')
    PY=$((PY + 720 - PH))
}
# The middle of row `i` of the popup.
row_y() { echo $((PY + 56 + $1 * 38 + 19)); }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
copy "cargo build --release -p jantar-shell"
printf 'fn main() {\n    println!("Hello");\n}\n' | wl-copy
sleep 0.4
copy "https://github.com/spidero/jantar"
copy "Meeting moved to Thursday, 10:00"
copy "Hello from Jantar"
check "five copied texts are in the history ($(count))" "[[ \$(count) == 5 ]]"
n=$(grep -c 'clipboard: [0-9]* in the history' "$LOG")
copy "    "
copy --primary "only selected, never copied"
check "blank text and the primary selection are not kept" \
    "[[ \$(grep -c 'clipboard: [0-9]* in the history' '$LOG') == $n && \$(count) == 5 ]]"
copy "https://github.com/spidero/jantar"
check "a text copied again moves up, not in twice ($(count))" "[[ \$(count) == 5 ]]"

popup
check "a click on the widget opens its popup" "grep -q 'clipboard popup placed' '$LOG'"
$TI move $((PX + 150)) "$(row_y 1)" sleep 400 >>"$D/ti.log" 2>&1
shot "$D/clipboard-popup.png"
# Rows now: github, Hello, Meeting, fn main, cargo. A click on "Meeting" copies it.
$TI move $((PX + 150)) "$(row_y 2)" sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
got=$(paste)
check "a click on a row puts it on the clipboard ($got)" "[[ \$got == 'Meeting moved to Thursday, 10:00' ]]"
check "the history keeps five ($(count))" "[[ \$(count) == 5 ]]"

popup
$TI move $((PX + 150)) "$(row_y 0)" sleep 400 >>"$D/ti.log" 2>&1
shot "$D/clipboard-hover.png"
$TI move $((PX + 350)) "$(row_y 0)" sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
check "the × removes an entry ($(count))" "[[ \$(count) == 4 ]]"
got=$(paste)
check "removing does not change the clipboard ($got)" "[[ \$got == 'Meeting moved to Thursday, 10:00' ]]"
shot "$D/clipboard-removed.png"
$TI move 600 300 click left sleep 400 >>"$D/ti.log" 2>&1

for i in $(seq 1 12); do copy "entry $i"; done
check "at most 10 entries ($(count))" "[[ \$(count) == 10 ]]"
popup
shot "$D/clipboard-full.png"
$TI move $((PX + 320)) $((PY + 30)) sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1
check "Clear empties the history ($(count))" "[[ \$(count) == 0 ]]"
popup
shot "$D/clipboard-cleared.png"

$TI move 600 300 click left sleep 400 >>"$D/ti.log" 2>&1

# Pictures: two of them and a text between.
wl-copy -t image/png <"$SCRATCH/lock.png"
sleep 0.8
copy "a text between"
wl-copy -t image/png <"$SCRATCH/plugins.png"
sleep 0.8
check "two pictures and a text ($(count))" "[[ \$(count) == 3 ]]"
popup
$TI move $((PX + 150)) "$(row_y 2)" sleep 400 >>"$D/ti.log" 2>&1
shot "$D/clipboard-pictures.png"
$TI click left sleep 800 >>"$D/ti.log" 2>&1
timeout 2 wl-paste -t image/png >"$SCRATCH/back.png" 2>/dev/null
check "a click puts the same file on the clipboard" 'cmp -s "$SCRATCH/lock.png" "$SCRATCH/back.png"'
check "the history keeps three ($(count))" "[[ \$(count) == 3 ]]"
popup
shot "$D/clipboard-picture-first.png"
$TI move 600 300 click left sleep 400 >>"$D/ti.log" 2>&1
# Not a picture, though it says so; then pictures off: only the text is left.
printf 'nothing' | wl-copy -t image/png
sleep 0.5
check "a broken picture is not kept ($(count))" "[[ \$(count) == 3 ]]"
printf '[panel.widget.clipboard]\nimages = false\n' >>"$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 1.5
check "turned off, the pictures go ($(count))" "[[ \$(count) == 1 ]]"
wl-copy -t image/png <"$SCRATCH/lock.png"
sleep 0.8
check "and no new one is kept ($(count))" "[[ \$(count) == 1 ]]"

check "no warnings about the clipboard" "! grep -i 'warn' '$LOG' | grep -qi 'clipboard\|data.control'"
check "no panics" "! grep -q panicked '$LOG'"
