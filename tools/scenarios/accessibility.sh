#!/usr/bin/env bash
# The "Accessibility" page of jantar-settings and what the shell makes of it, in headless
# labwc: high contrast comes and goes with the look chosen before, the text grows, the
# magnifier's keys magnify, and the desktop speaks: the window and desktop in use, the
# application menu, the volume, a notification, the status on a key.
# Stand-ins for gsettings, orca, pactl and Speech Dispatcher write down what they are told:
# nothing reaches the user's own settings and nothing is heard.
#
#   tools/scenarios/accessibility.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-access.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/applications" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[theme]
scheme = "dark"
accent = "#4caf50"
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "tasklist", "volume", "clock"]
TOML
    printf '[Desktop Entry]\nType=Application\nName=Zebra\nExec=true\n' >"$SCRATCH/data/applications/zebra.desktop"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    printf '#!/bin/sh\necho "$@" >>"%s/gsettings.log"\n' "$SCRATCH" >"$SCRATCH/bin/gsettings"
    cat >"$SCRATCH/bin/orca" <<SH
#!/bin/sh
echo "start \$*" >>"$SCRATCH/orca.log"
trap 'echo end >>"$SCRATCH/orca.log"; exit' TERM
while :; do sleep 0.2; done
SH
    printf '#!/bin/sh\necho "$@" >>"%s/spawned.log"\n' "$SCRATCH" >"$SCRATCH/bin/speech-dispatcher"
    # The sound server of volume.sh.
    sed -n "/bin\/pactl\" <<'PA'/,/^PA\$/p" "$ROOT/tools/scenarios/volume.sh" | sed '1d;$d' >"$SCRATCH/bin/pactl"
    chmod +x "$SCRATCH/bin/"*
    echo "40 no" >"$SCRATCH/vol"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    # Speech Dispatcher's protocol: the texts said, one a line, with their priority.
    python3 - "$SCRATCH" <<'PY' &
import socketserver, sys
class Client(socketserver.StreamRequestHandler):
    def handle(self):
        priority, text = "", None
        for line in self.rfile:
            line = line.decode().rstrip("\r\n")
            if text is not None:
                if line == ".":
                    with open(sys.argv[1] + "/said.log", "a") as f:
                        f.write(f"{priority} {' '.join(text)}\n")
                    text = None
                    self.wfile.write(b"225-1\r\n225 OK MESSAGE QUEUED\r\n")
                else:
                    text.append(line)
                continue
            if line == "SPEAK":
                text = []
                self.wfile.write(b"230 OK RECEIVING DATA\r\n")
                continue
            if line.startswith("SET SELF PRIORITY "):
                priority = line.split()[-1]
            else:
                with open(sys.argv[1] + "/set.log", "a") as f:
                    f.write(line + "\n")
            self.wfile.write(b"200 OK\r\n")
class Server(socketserver.ThreadingUnixStreamServer):
    daemon_threads = True
Server(sys.argv[1] + "/speechd.sock", Client).serve_forever()
PY
    SPEAKER=$!
    trap 'kill $SPEAKER; rm -rf "$SCRATCH"' EXIT
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH PATH=$SCRATCH/bin:$PATH \
        SPEECHD_ADDRESS=unix_socket:$SCRATCH/speechd.sock VOL_STATE=$SCRATCH/vol VOL_EVENTS=$SCRATCH/vol-events \
        JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc JANTAR_SETTINGS_SIZE=900x640
    touch "$VOL_EVENTS"
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 60 \
        --labwc "$SCRATCH/labwc" --script "$ROOT/tools/scenarios/accessibility.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
RC=$JANTAR_LABWC_DIR/rc.xml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
ti() { "$REL/jantar-testinput" extent 1280 720 "$@" >>"$D/ti.log" 2>&1; }
click() { ti move "$1" "$2" sleep 200 click left sleep 800; }
keys() { ti key Shift_L sleep 300 "$@"; }
said() { for _ in 1 2 3 4 5 6 7 8 9 10; do grep -q "$1" "$SCRATCH/said.log" 2>/dev/null && return; sleep 0.2; done; return 1; }

"$REL/jantar-settings" --page accessibility >"$D/settings.log" 2>&1 &
SP=$!
ti move 5 5 sleep 300 # warm up the virtual pointer
sleep 2
shot "$D/access-1.png"
check "the page runs" 'kill -0 $SP 2>/dev/null'
check "nothing is said or told by looking" '[[ ! -e $SCRATCH/said.log ]] && ! grep -q "text-scaling\|high-contrast" "$SCRATCH/gsettings.log"'

# High contrast: over the scheme chosen before, which comes back.
click 393 129
shot "$D/access-2-contrast.png"
check "high contrast is written beside the scheme" 'grep -q "^high_contrast = true" "$TOML" && grep -q "^scheme = \"dark\"" "$TOML"'
check "GTK gets it" 'grep -q "a11y.interface high-contrast true" "$SCRATCH/gsettings.log"'
check "thicker window borders" 'grep -q "^border.width: 3" "$JANTAR_LABWC_DIR/themerc-override"'
click 393 129
check "off: the file is as before" '! grep -q "high_contrast" "$TOML" && grep -q "^accent = \"#4caf50\"" "$TOML"'
check "GTK is told too" 'grep -q "a11y.interface high-contrast false" "$SCRATCH/gsettings.log"'

# Larger text (the file edited, as the page would).
printf '\n[accessibility]\ntext_scale = 150\n' >>"$TOML"
sleep 1.5
check "GTK's text grows" 'grep -q "text-scaling-factor 1.50" "$SCRATCH/gsettings.log"'
kill "$SP"; wait "$SP" 2>/dev/null
"$REL/jantar-settings" --page accessibility >>"$D/settings.log" 2>&1 &
SP=$!
sleep 2
ti move 40 700 sleep 200 click left sleep 1000
shot "$D/access-3-text-150.png"
keys key Escape sleep 300
sed -i 's/^text_scale = .*/text_scale = 100/' "$TOML"
sleep 1
check "GTK's own size comes back" 'grep -q "reset .*text-scaling-factor" "$SCRATCH/gsettings.log"'

# The magnifier.
check "its keys reach labwc" 'grep -q "ToggleMagnify" "$RC" && grep -q "key=\"W-m\"" "$RC"'
ti move 640 300 sleep 300
grim -t ppm "$SCRATCH/plain.ppm"
keys key super+m sleep 500
shot "$D/access-4-magnifier.png"
grim -t ppm "$SCRATCH/large.ppm"
check "Super+M magnifies" '[[ $(cmp -l "$SCRATCH/plain.ppm" "$SCRATCH/large.ppm" | wc -l) -gt 20000 ]]'
keys key super+m sleep 500
grim -t ppm "$SCRATCH/again.ppm"
check "and again: as before" '[[ $(cmp -l "$SCRATCH/plain.ppm" "$SCRATCH/again.ppm" | wc -l) -lt 3000 ]]'

# Speech, by its key.
keys key super+alt+s sleep 500
check "the key turns speech on" 'grep -q "^speech = true" "$TOML" && said "^TEXT Mowa"'
ti move 5 5 sleep 200
"$REL/jantar-testinput" window target >/dev/null 2>&1 &
WP=$!
sleep 1.5
check "a new window is said" 'said "^TEXT drop target"'
kill "$WP"; wait "$WP" 2>/dev/null
check "and the one after it" 'said "^TEXT .*ustawienia"'
keys key ctrl+F2 sleep 800
check "another desktop is said" 'said "^TEXT Pulpit 2"'
keys key ctrl+F1 sleep 800
ti move 40 700 sleep 200 click left sleep 800
keys type zeb sleep 500
check "the menu says the program chosen" 'said "^TEXT .*Zebra"'
shot "$D/access-5-menu.png"
keys key Escape sleep 300
"$BIN" msg volume-up >/dev/null
check "the volume is said" 'said "^TEXT .*45"'
notify-send "Poczta" "tajny list" 2>>"$D/ti.log"
check "a notification is said to its end" 'said "^MESSAGE .*Poczta.*tajny list"'
check "its text is in no log and no arguments" '! grep -rq "tajny list" "$LOG" "$SCRATCH/spawned.log" 2>/dev/null'
keys key super+alt+w sleep 500
check "the status says the time and the window" 'said "^TEXT [0-9][0-9]:[0-9][0-9]\. .*ustawienia"'
check "in the user's language" 'grep -q "SET SELF LANGUAGE pl" "$SCRATCH/set.log"'

# Orca.
sed -i 's/^speech = true/speech = true\nscreen_reader = true/' "$TOML"
sleep 1.2
check "Orca starts" 'grep -q "start --replace" "$SCRATCH/orca.log"'
sed -i 's/^screen_reader = true/screen_reader = false/' "$TOML"
sleep 1.2
check "and ends" 'grep -q "^end" "$SCRATCH/orca.log"'
keys key super+alt+s sleep 500
LINES=$(wc -l <"$SCRATCH/said.log")
"$BIN" msg volume-up >/dev/null
sleep 0.6
check "nothing is said twice in a row" '[[ -z $(uniq -d "$SCRATCH/said.log") ]]'
check "speech off: silence" 'grep -q "^speech = false" "$TOML" && [[ $(wc -l <"$SCRATCH/said.log") == "$LINES" ]]'
cp "$SCRATCH/said.log" "$D/said.log"
kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
check "no panic" '! grep -q "panicked" "$LOG" "$D/settings.log"'
