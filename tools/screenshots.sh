#!/usr/bin/env bash
# The README's and the website's screenshots, in headless labwc with a clean demo setup
# (the default look, a wallpaper from jantar-wallpapers, no personal files, a D-Bus
# session of its own so the tray and the notifications show only the demo's):
# docs/screenshots/desktop.png (the pointer on the pinned programs: they grow),
# plugins.png (the panel's right end with a command's output and the cpu plugin),
# panel.png (a close-up of the panel), terminal.png, menu.png, menu-search.png (a word typed:
# programs, an open window, files), calendar.png,
# tray-notifications.png (notifications), panel-edit.png, desktop-select.png, desktop-rename.png,
# screenshot-editor.png (Shift+Print's editor, marked up), terminal-quake.png, settings.png, appearance.png, settings-desktops.png, settings-terminal.png,
# amber.png (the file manager, two panels), amber-icons.png (icons with thumbnails), settings-autostart.png, settings-accessibility.png, settings-kiosk.png, settings-gradient.png, tiles.png, settings-plugins.png, screensaver.png, screensaver-aquarium.png
# (with the catalog's plugins from ../jantar-plugins), lock.png and network.png (the network
# popup with Wi-Fi and VPN, from a stand-in NetworkManager: tools/scenarios/fake-nm.py, a
# second run). Needs dbus-run-session, notify-send and python3-gi.
#
#   tools/screenshots.sh [--no-build] [WALLPAPER]
#
# DEMO_SCRIPT is run in the demo instead of the shots (tools/videos.sh films there), in the
# language of DEMO_LANG.
#
# WALLPAPER defaults to ../jantar-wallpapers/mountains/mountains-4.webp; JANTAR_PLUGINS
# (default ../jantar-plugins) is the plugin catalog's checkout.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
    build=1
    [[ ${1:-} == --no-build ]] && { build=0; shift; }
    WALL=$(realpath "${1:-$ROOT/../jantar-wallpapers/mountains/mountains-4.webp}") || exit 1
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-shots.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk/Projects" \
        "$SCRATCH/desk/Photos"
    touch "$SCRATCH/desk/notes.txt" "$SCRATCH/desk/Quarterly report.pdf"
    # A home folder for amber: folders, a few files of different kinds and sizes.
    H=$SCRATCH/home
    mkdir -p "$H/Documents/Invoices" "$H/Music" "$H/Pictures/Holidays" "$H/Projects/website" "$H/Downloads" \
        "$H/Videos"
    head -c 18000 /dev/zero >"$H/Documents/Budget 2027.ods"
    head -c 52000 /dev/zero >"$H/Documents/Letter.odt"
    head -c 230000 /dev/zero >"$H/Documents/Manual.pdf"
    printf 'Buy milk\n' >"$H/Documents/todo.txt"
    head -c 2400000 /dev/zero >"$H/Downloads/debian-13-live.iso"
    for i in 1 2 3 4 5 6; do head -c $((900000 + i * 77000)) /dev/zero >"$H/Pictures/Holidays/IMG_20$((40 + i)).jpg"; done
    head -c 3100000 /dev/zero >"$H/Pictures/Mountains.webp"
    (cd "$H/Documents" && zip -q "$H/Downloads/photos.zip" todo.txt)
    # What the menu's search finds, and real pictures for Amber's thumbnails.
    mkdir -p "$H/Documents/Photo album"
    mkdir -p "$H/Pictures/Photos to print"
    for f in "$(dirname "$WALL")"/*.webp; do cp "$f" "$H/Pictures/Photos to print/"; done
    touch -d '2026-12-14 18:20' "$H"/*/* "$H"/Pictures/Holidays/*
    touch -d '2026-12-18 09:41' "$H"/* "$H/Pictures/Holidays"
    # The wallpaper under a neutral path (the settings show it).
    cp "$WALL" "$SCRATCH/wallpaper.${WALL##*.}"
    WALL=$SCRATCH/wallpaper.${WALL##*.}
    # A few of this system's autostart entries for the Autostart page, not all of them.
    mkdir -p "$SCRATCH/xdg/autostart"
    for f in nm-applet blueman org.gnome.DejaDup.Monitor notify-osd polkit-mate-authentication-agent-1 \
        polkit-kde-authentication-agent-1 lxqt-policykit-agent; do
        [[ -e /etc/xdg/autostart/$f.desktop ]] && cp "/etc/xdg/autostart/$f.desktop" "$SCRATCH/xdg/autostart/"
    done
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
image = "$WALL"
[panel]
# A little more see-through than the default (0.7): the wallpaper shows under the panel.
opacity = 0.55
[panel.widget.pinned]
apps = ["jantar-amber.desktop", "gimp.desktop", "libreoffice-writer.desktop", "org.kde.kate.desktop", "jantar-term.desktop"]
[term]
autostart = false
# The Kiosk page filled in, the kiosk itself off.
[kiosk]
url = "https://example.org"
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    # The films in Polish (tools/videos.sh): the demo's folders and files too.
    if [[ ${DEMO_LANG:-} == pl* ]]; then
        (
            cd "$H" || exit
            mv Documents Dokumenty; mv Music Muzyka; mv Pictures Obrazy; mv Projects Projekty; mv Downloads Pobrane; mv Videos Wideo
            cd Dokumenty || exit
            mv Invoices Faktury; mv "Photo album" "Album ze zdjęciami"; mv "Budget 2027.ods" "Budżet 2027.ods"
            mv Letter.odt List.odt; mv Manual.pdf Instrukcja.pdf; mv todo.txt "do zrobienia.txt"
            cd ../Obrazy || exit
            mv Holidays Wakacje; mv Mountains.webp Góry.webp; mv "Photos to print" "Zdjęcia do druku"
            for f in "Zdjęcia do druku"/mountains-*; do mv "$f" "${f/mountains/góry}"; done
            mv ../Pobrane/photos.zip ../Pobrane/zdjęcia.zip
            touch -d '2026-12-14 18:20' "$H"/*/*
            touch -d '2026-12-18 09:41' "$H"/*
            cd "$SCRATCH" && mv desk Pulpit && cd Pulpit || exit
            mv Projects Projekty; mv Photos Zdjęcia; mv notes.txt notatki.txt; mv "Quarterly report.pdf" "Raport kwartalny.pdf"
        )
        {
            printf 'XDG_DESKTOP_DIR="%s/Pulpit"\n' "$SCRATCH"
            printf 'XDG_%s_DIR="$HOME/%s"\n' DOCUMENTS Dokumenty MUSIC Muzyka PICTURES Obrazy DOWNLOAD Pobrane VIDEOS Wideo
        } >"$SCRATCH/config/user-dirs.dirs"
    fi
    # The catalog's plugins (../jantar-plugins) for the tiles, with recorded answers: the
    # weather from the weather plugin's test data (curl never goes out), the wireless
    # devices from a recorded upower.
    PLUGINS=${JANTAR_PLUGINS:-$ROOT/../jantar-plugins}
    mkdir -p "$SCRATCH/bin" "$SCRATCH/data/jantar/plugins" "$SCRATCH/share/jantar"
    # The bundled plugins from this tree, not an installed Jantar's.
    cp -r "$ROOT/dist/plugins" "$SCRATCH/share/jantar/"
    if [[ -d $PLUGINS/plugins ]]; then
        for p in cpu-temp devices memory weather aquarium; do
            cp -r "$PLUGINS/plugins/$p" "$SCRATCH/data/jantar/plugins/"
            # Installed from the catalog, as the settings show it.
            sed -n 's/^version *= *\(".*"\).*/version = \1/p' "$PLUGINS/plugins/$p/plugin.toml" \
                >"$SCRATCH/data/jantar/plugins/$p/.catalog"
        done
        cat >"$SCRATCH/bin/curl" <<SH
#!/bin/sh
case "\$*" in
    *geocoding-api.open-meteo.com*) exec cat "$PLUGINS/tests/weather/geocode.json" ;;
    *api.open-meteo.com*) exec cat "$PLUGINS/tests/weather/forecast.json" ;;
esac
exit 7
SH
        printf '#!/bin/sh\nexec cat "%s"\n' "$PLUGINS/tests/devices/upower-d" >"$SCRATCH/bin/upower"
        chmod +x "$SCRATCH/bin/curl" "$SCRATCH/bin/upower"
    else
        echo "no ../jantar-plugins: tiles.png and settings-plugins.png are skipped" >&2
    fi
    # The terminal's shell (every tab): a neutral prompt, no personal settings.
    printf '#!/bin/sh\ncd /tmp\nexport LC_ALL=%s\nPS1="demo@jantar:\\w\\$ " exec bash --norc --noprofile\n' "${DEMO_LANG:-en_US.UTF-8}" >"$SCRATCH/demo-shell"
    chmod +x "$SCRATCH/demo-shell"
    # amber's sidebar shows the drives and the file's owner: run it where /mnt and /media are
    # empty and this user is called demo (bubblewrap; without it amber runs as it is).
    printf 'root:x:0:0::/root:/bin/sh\ndemo:x:%s:%s::/home/demo:/bin/sh\n' "$(id -u)" "$(id -g)" \
        >"$SCRATCH/passwd"
    printf 'root:x:0:\ndemo:x:%s:\n' "$(id -g)" >"$SCRATCH/group"
    cat >"$SCRATCH/bin/demo-sandbox" <<SH
#!/usr/bin/env bash
command -v bwrap >/dev/null || exec "\$@"
args=(--proc /proc --dev-bind /dev /dev --dir /mnt --dir /media)
add() { if [[ -L \$1 ]]; then args+=(--symlink "\$(readlink "\$1")" "\$1"); else args+=(--bind "\$1" "\$1"); fi; }
for e in /*; do
    case \$e in /proc | /dev | /mnt | /media | /run) continue ;; esac
    add "\$e"
done
# /run without the servers and portals mounted in the runtime folder.
rt=/run/user/\$(id -u)
for e in /run/*; do [[ \$e == /run/user ]] || add "\$e"; done
args+=(--dir "\$rt")
for e in "\$rt"/*; do
    case \${e##*/} in jantar | gvfs | doc) continue ;; esac
    add "\$e"
done
# DEMO_HOME=1: the demo's home as /home/demo, so that no temporary path shows (the films).
[[ -z \${DEMO_HOME:-} ]] || args+=(--tmpfs /home --bind "$H" /home/demo --setenv HOME /home/demo)
exec bwrap --die-with-parent --unshare-pid "\${args[@]}" --ro-bind "$SCRATCH/passwd" /etc/passwd --ro-bind "$SCRATCH/group" /etc/group "\$@"
SH
    chmod +x "$SCRATCH/bin/demo-sandbox"
    if ((build)); then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-term \
            -p jantar-testinput -p jantar-settings -p jantar-lock -p jantar-amber || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/share:/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=${DEMO_LANG:-en_US.UTF-8} OUT=$ROOT/docs/screenshots \
        SHELL=$SCRATCH/demo-shell HOME_DEMO=$H XDG_CURRENT_DESKTOP=jantar:wlroots \
        XDG_CONFIG_DIRS=$SCRATCH/xdg PATH=$SCRATCH/bin:$PATH JANTAR_LABWC_SHIPPED=$ROOT/tools/labwc JANTAR_LABWC_DIR=$SCRATCH/labwc
    # labwc's config as the session makes it (its desktops show on the panel's switcher).
    "$ROOT/target/release/jantar-shell" labwc-config >/dev/null || exit 1
    # The demo's home folder: the menu's search looks for files in it.
    HOME=$H dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --wait 3 --timeout 150 \
        --labwc "$SCRATCH/labwc" --script "${DEMO_SCRIPT:-$ROOT/tools/screenshots.sh}"
    [[ -n ${DEMO_SCRIPT:-} ]] && exit
    # The network popup: a stand-in NetworkManager on a bus of its own, given to the shell
    # as the system bus (so no real network's name shows).
    export SHOTS_PART=network FAKE="$ROOT/tools/scenarios/fake-nm.py" FAKE_LOG=$SCRATCH/nm.log
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" --demo & fake=$!
        for _ in $(seq 30); do grep -q ready "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --wait 3 --timeout 60 \
            --labwc "$1" --script "$0/tools/screenshots.sh"
        kill $fake' "$ROOT" "$SCRATCH/labwc"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
OUT=${OUT_DIR:-$(cd "$D/../../docs/screenshots" && pwd)}

if [[ ${SHOTS_PART:-} == network ]]; then
    # The network popup over the desktop: Wi-Fi networks, a connected WireGuard VPN.
    nx=$(grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^network:' | awk -F'[:,]' '{print $2 + $4 / 2}')
    for _ in $(seq 40); do grep -q 'network shown' "$LOG" && break; sleep 0.1; done
    # The panel is 95 % wide, centred: its surface starts 32 px from the left.
    $TI move $((32 + ${nx:-1100})) 705 sleep 200 click left sleep 1500 move 700 300 sleep 600 >>"$D/ti.log" 2>&1
    if grep -q 'wifi popup opened' "$LOG"; then
        shot "$OUT/network.png"
    else
        echo "FAIL the network popup did not open" >>"$RESULT"
    fi
    return 0 2>/dev/null || exit 0
fi

# A terminal with a neutral prompt.
"$REL/jantar-term" \
    >>"$D/term.log" 2>&1 &
TERMPID=$!
sleep 1.5
$TI move 900 200 sleep 200 type 'uname -sr; echo $XDG_SESSION_DESKTOP' key Return sleep 600 >>"$D/ti.log" 2>&1
# A second tab, so the tab bar shows.
$TI key Shift_L sleep 400 key ctrl+shift+t sleep 800 type 'ls /usr/share/jantar/wallpapers' key Return sleep 600 >>"$D/ti.log" 2>&1
# The pointer on the middle pinned icon: the icons around it grow (the panel is 95 %
# wide, centred, so its surface starts 32 px from the left).
read -r px pw < <(grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^pinned:' | awk -F'[:,]' '{print $2, $4}')
if [[ -n ${pw:-} ]]; then
    x=$((32 + px + pw / 2))
    $TI move $((x - 20)) 700 sleep 200 move $((x - 8)) 701 sleep 200 move "$x" 700 sleep 600 >>"$D/ti.log" 2>&1
else
    echo "FAIL no pinned icons in the panel layout" >>"$RESULT"
fi
shot "$OUT/desktop.png"
grim -s 2 -g "0,610 520x110" "$OUT/panel.png"
$TI move 1100 300 sleep 400 >>"$D/ti.log" 2>&1
shot "$OUT/terminal.png"

# The screenshot editor (Shift+Print) over the terminal: the area around its window, an
# arrow to the output, numbered marks and the marker; Esc leaves it without saving.
"$BIN" msg screenshot-area >>"$D/msg.log" 2>&1
sleep 0.8
$TI move 252 72 sleep 300 press left sleep 200 move 600 300 sleep 200 move 1028 612 sleep 400 \
    release left sleep 500 >>"$D/ti.log" 2>&1
$TI key Shift_L sleep 400 key a sleep 300 move 760 330 sleep 200 press left sleep 200 move 680 260 \
    sleep 200 move 600 190 sleep 300 release left sleep 300 \
    key n sleep 300 move 448 155 sleep 200 click left sleep 300 move 930 172 sleep 200 click left sleep 300 \
    key m sleep 300 move 280 172 sleep 200 press left sleep 200 move 600 172 sleep 200 move 912 172 sleep 300 \
    release left sleep 300 move 820 470 sleep 700 >>"$D/ti.log" 2>&1
shot "$OUT/screenshot-editor.png"
$TI key Shift_L sleep 400 key Escape sleep 800 >>"$D/ti.log" 2>&1
# Where a panel widget is (its middle on the screen): "panel layout: name:x,y,w,h ...".
widget_x() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep "^$1:" | awk -F'[:,]' '{print 32 + $2 + int($4 / 2)}'
}

# The application menu, opened from the logo (left of the panel's edge is the wallpaper).
lx=$(widget_x launcher)
$TI move "${lx:-60}" 700 sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
if grep -q 'application menu opened' "$LOG"; then
    shot "$OUT/menu.png"
else
    echo "FAIL the application menu did not open" >>"$RESULT"
fi
$TI key Shift_L sleep 400 key Escape sleep 400 >>"$D/ti.log" 2>&1

# Its search: a word that a program, an open window and files have in their names.
PHOTOS="$HOME_DEMO/Pictures/Photos to print"
HOME=$HOME_DEMO demo-sandbox "$REL/jantar-amber" "$PHOTOS" "$HOME_DEMO" >>"$D/amber.log" 2>&1 &
AP=$!
sleep 1.5
$TI move "${lx:-60}" 700 sleep 200 click left sleep 700 key Shift_L sleep 400 type photo sleep 1500 >>"$D/ti.log" 2>&1
shot "$OUT/menu-search.png"
$TI key Shift_L sleep 400 key Escape sleep 300 key Escape sleep 300 >>"$D/ti.log" 2>&1
kill "$AP" 2>/dev/null
wait "$AP" 2>/dev/null
pkill -f -- "$PHOTOS" 2>/dev/null
sleep 0.4

# The calendar under the clock.
cx=$(widget_x clock)
$TI move "${cx:-1200}" 700 sleep 200 click left sleep 800 >>"$D/ti.log" 2>&1
shot "$OUT/calendar.png"
$TI move 1100 300 sleep 100 click left sleep 400 >>"$D/ti.log" 2>&1

# Notifications (demo ones, on this run's own D-Bus session).
notify-send -a Firefox -i firefox "Download finished" "jantar-0.5.0.tar.gz (2.4 MB) was saved to Downloads."
sleep 0.3
notify-send -a Updates -i system-software-update "Updates available" "12 packages can be updated."
sleep 1
shot "$OUT/tray-notifications.png"

# The panel's edit mode.
"$BIN" msg edit-panel >>"$D/msg.log" 2>&1
sleep 0.8
shot "$OUT/panel-edit.png"
"$BIN" msg edit-panel >>"$D/msg.log" 2>&1
sleep 0.5

# Desktop icons: the terminal window closed, a selection rectangle over the
# two folders (shot while held), then renaming notes.txt in place.
kill "$TERMPID" 2>/dev/null
sleep 0.5
# Computer (0,0), Trash (0,1), Photos (0,2), Projects (0,3), notes.txt (0,4), Quarterly report.pdf (0,5).
$TI move 160 220 press left sleep 100 move 130 260 sleep 50 move 40 380 sleep 1600 release left sleep 300 \
    >>"$D/ti.log" 2>&1 &
SEL=$!
sleep 1.2
shot "$OUT/desktop-select.png"
wait "$SEL"
$TI move 56 438 click right sleep 600 move 96 482 sleep 200 click left sleep 600 \
    key Shift_L sleep 300 type 'Shopping list' sleep 1500 key Escape sleep 300 >>"$D/ti.log" 2>&1 &
REN=$!
sleep 2.8
shot "$OUT/desktop-rename.png"
wait "$REN"

# The drop-down terminal: its tabs and "+" along its lower edge.
"$REL/jantar-term" --toggle >>"$D/term.log" 2>&1 &
sleep 1.5
$TI type 'ls /usr/share/jantar/wallpapers' key Return sleep 400 key ctrl+shift+t sleep 800 \
    type 'uname -sr' key Return sleep 400 key ctrl+shift+t sleep 800 type 'echo $XDG_SESSION_DESKTOP' \
    key Return sleep 600 >>"$D/ti.log" 2>&1
shot "$OUT/terminal-quake.png"
"$REL/jantar-term" --toggle >>"$D/term.log" 2>&1
sleep 0.6

# amber: the home folder on the left, the pictures on the right.
HOME=$HOME_DEMO demo-sandbox "$REL/jantar-amber" "$HOME_DEMO" "$HOME_DEMO/Pictures/Holidays" >>"$D/amber.log" 2>&1 &
AP=$!
sleep 2
$TI key Shift_L sleep 400 key Down sleep 200 key Down sleep 200 key Insert sleep 200 key Insert sleep 400 \
    >>"$D/ti.log" 2>&1
shot "$OUT/amber.png"
# amber must be gone before the next shots (the sandbox's processes end with it; the
# demo folder in its arguments finds a straggler, never another amber).
kill "$AP" 2>/dev/null
wait "$AP" 2>/dev/null
pkill -f -- "$HOME_DEMO/Pictures/Holidays" 2>/dev/null
sleep 0.5
# Icons with thumbnails (Alt+I).
HOME=$HOME_DEMO demo-sandbox "$REL/jantar-amber" "$PHOTOS" "$HOME_DEMO" >>"$D/amber.log" 2>&1 &
AP=$!
sleep 2
$TI key Shift_L sleep 400 key alt+i sleep 2500 key Right sleep 400 >>"$D/ti.log" 2>&1
shot "$OUT/amber-icons.png"
kill "$AP" 2>/dev/null
wait "$AP" 2>/dev/null
pkill -f -- "$PHOTOS" 2>/dev/null
sleep 0.5

# Settings pages.
for page in wallpaper appearance desktops terminal autostart accessibility kiosk; do
    "$REL/jantar-settings" --page "$page" >>"$D/settings.log" 2>&1 &
    SP=$!
    sleep 2.5
    case $page in
        wallpaper) name=settings ;;
        appearance) name=appearance ;;
        *) name=settings-$page ;;
    esac
    shot "$OUT/$name.png"
    kill "$SP" 2>/dev/null
    wait "$SP" 2>/dev/null
    sleep 0.5
done

# The gradient wallpaper with its editor; the photo comes back for the rest (the config reloads live).
sed -i 's/^mode = "single"/mode = "gradient"/' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 1.5
"$REL/jantar-settings" --page wallpaper >>"$D/settings.log" 2>&1 &
SP=$!
sleep 2.5
shot "$OUT/settings-gradient.png"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null
sed -i 's/^mode = "gradient"/mode = "single"/' "$XDG_CONFIG_HOME/jantar/jantar.toml"
sleep 1.5

# Plugins: a command's output ("up …") and the bundled cpu plugin; the config reloads live.
sed -i '/^opacity = 0.55$/a widgets = ["launcher", "pinned", "tasklist", "spacer", "desktops", "uptime", "cpu", "tray", "volume", "network", "battery", "clock"]' \
    "$XDG_CONFIG_HOME/jantar/jantar.toml"
cat >>"$XDG_CONFIG_HOME/jantar/jantar.toml" <<'TOML'
[plugins.uptime]
command = "uptime -p | sed 's/^up //; s/ hours\\?/h/; s/ minutes\\?/m/; s/,//; s/^/up /'"
interval = 60
[plugins.cpu]
interval = 1
TOML
sleep 3
grim -s 2 -g "640,610 640x110" "$OUT/plugins.png"

# Tiles on the desktop: the catalog's plugins (when they were copied in), then the Plugins page.
if [[ -d $XDG_DATA_HOME/jantar/plugins/weather ]]; then
    cat >>"$XDG_CONFIG_HOME/jantar/jantar.toml" <<'TOML'
[plugins.weather]
city = "Cisna"
[[desktop.tiles]]
plugin = "weather"
x = 1030
y = 16
[[desktop.tiles]]
plugin = "cpu"
x = 1030
y = 172
[[desktop.tiles]]
plugin = "memory"
x = 1030
y = 328
[[desktop.tiles]]
plugin = "devices"
x = 790
y = 16
[[desktop.tiles]]
plugin = "cpu-temp"
x = 790
y = 172
size = "small"
TOML
    sleep 4
    shot "$OUT/tiles.png"
    "$REL/jantar-settings" --page plugins >>"$D/settings.log" 2>&1 &
    SP=$!
    sleep 2.5
    shot "$OUT/settings-plugins.png"
    kill "$SP" 2>/dev/null
    wait "$SP" 2>/dev/null
    # The screensaver with its default panels (the clock, the weather) and a calendar.
    cat >>"$XDG_CONFIG_HOME/jantar/jantar.toml" <<'TOML'
[[screensaver.panels]]
panel = "clock"
x = 0.5
y = 0.45
size = "large"
[[screensaver.panels]]
panel = "weather"
x = 0.14
y = 0.84
size = "medium"
[[screensaver.panels]]
panel = "calendar"
x = 0.86
y = 0.24
size = "small"
TOML
    sleep 2
    "$BIN" msg screensaver >>"$D/ti.log" 2>&1
    sleep 2
    shot "$OUT/screensaver.png"
    $TI move 640 300 sleep 300 move 650 310 sleep 300 >>"$D/ti.log" 2>&1
    sleep 1
    # The same with an animation from the catalog.
    if [[ -d $XDG_DATA_HOME/jantar/plugins/aquarium ]]; then
        sed -i '0,/^\[\[screensaver.panels\]\]/s//[screensaver]\nanimation = "aquarium"\n&/' \
            "$XDG_CONFIG_HOME/jantar/jantar.toml"
        sleep 2
        "$BIN" msg screensaver >>"$D/ti.log" 2>&1
        sleep 8
        shot "$OUT/screensaver-aquarium.png"
        $TI move 640 300 sleep 300 move 650 310 sleep 300 >>"$D/ti.log" 2>&1
        sleep 1
    fi
fi

# The screen lock, last (it stays locked).
USER=demo LOGNAME=demo "$REL/jantar-lock" >>"$D/lock.log" 2>&1 &
sleep 2
shot "$OUT/lock.png"
echo "PASS screenshots in $OUT" >>"$RESULT"
