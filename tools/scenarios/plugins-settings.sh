#!/usr/bin/env bash
# The "Plugins" page of jantar-settings in headless labwc: a system plugin (battery) and
# a local catalog (file://, signed with a throwaway key) with cpu and memory. The page
# installs one from the catalog, puts it on the panel and the desktop, shows its
# settings form, and removes it again.
#
#   tools/scenarios/plugins-settings.sh [--no-build]
#
# The memory plugin is taken from ../jantar-plugins, or the checkout in JANTAR_PLUGINS. Needs gpg, gpgv and
# python3. Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a
# failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-plugins-settings.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/src/plugins" "$SCRATCH/sys/jantar/plugins" "$SCRATCH/gnupg"
    chmod 700 "$SCRATCH/gnupg"
    cp -r "$ROOT/dist/plugins/battery" "$SCRATCH/sys/jantar/plugins/"
    ln -s /usr/share/icons "$SCRATCH/sys/icons"
    cp -r "$ROOT/dist/plugins/cpu" "$SCRATCH/src/plugins/"
    MEMORY=${JANTAR_PLUGINS:-$ROOT/../jantar-plugins}/plugins/memory
    [[ -d $MEMORY ]] || { echo "needs the memory plugin: JANTAR_PLUGINS=<checkout of jantar-plugins>"; exit 2; }
    cp -r "$MEMORY" "$SCRATCH/src/plugins/"
    # A plugin for amber (columns), put in the user's plugins halfway through.
    mkdir -p "$SCRATCH/amber-plugin"
    cat >"$SCRATCH/amber-plugin/plugin.toml" <<'PT'
version = "1.0.0"
title = { en = "Image information", pl = "Informacje o obrazach" }
places = ["amber"]
match = ["image/*"]
preview = true
[[columns]]
id = "size"
title = { en = "Dimensions", pl = "Wymiary" }
[[columns]]
id = "taken"
title = { en = "Taken", pl = "Zrobione" }
PT
    printf 'return { column = function() return "1×1" end }\n' >"$SCRATCH/amber-plugin/plugin.lua"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    export GNUPGHOME=$SCRATCH/gnupg
    gpg --batch --quiet --passphrase '' --quick-gen-key "Jantar catalog test <test@invalid>" ed25519 sign never \
        2>/dev/null || exit 1
    KEY=$(gpg --with-colons --list-secret-keys | awk -F: '/^fpr/{print $10; exit}')
    gpg --batch --export "$KEY" >"$SCRATCH/test.gpg"
    python3 "$ROOT/tools/plugin-index.py" "$SCRATCH/src" "$SCRATCH/site" --key "$KEY" >/dev/null || exit 1
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" \
            -p jantar-shell -p jantar-settings -p jantar-testinput || exit 1
    fi
    # Plugins only from the scratch data dirs; icons from the system.
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data \
        XDG_DATA_DIRS=$SCRATCH/sys XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} \
        JANTAR_PLUGIN_CATALOG=file://$SCRATCH/site JANTAR_PLUGIN_KEYRING=$SCRATCH/test.gpg SCRATCH
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 90 \
        --script "$ROOT/tools/scenarios/plugins-settings.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI=$REL/jantar-testinput
D=$(dirname "$LOG")
PLUGINS=$XDG_DATA_HOME/jantar/plugins
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# Click at x y on the 1280x720 output.
keys() { $TI key Shift_L sleep 400 "$@" >>"$D/ti.log" 2>&1; }
click() { $TI extent 1280 720 move "$1" "$2" sleep 200 click left sleep 1000 >>"$D/ti.log" 2>&1; }

"$REL/jantar-settings" --page plugins >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 2
shot "$D/plugins-1.png"
check "page runs" 'kill -0 $SP 2>/dev/null'

# Layout of the page at 1280x720 (tied to its spacing): the filter, Installed (battery),
# then the catalog: cpu, memory.
click 937 614 # cpu: Install
sleep 1
check "install from the page" '[[ -f $PLUGINS/cpu/plugin.lua && -f $PLUGINS/cpu/.catalog ]]'
check "the shell is told" 'grep -q "ipc: Plugins" "$LOG"'
shot "$D/plugins-2-installed.png"

# The cpu row (second): its switches and buttons.
click 530 503 # On the panel
check "on the panel" 'grep -q "^widgets = .*\"cpu\", \"clock\"" "$TOML"'
click 656 503 # On the desktop
check "on the desktop" 'grep -A1 "^\[\[desktop.tiles\]\]" "$TOML" | grep -q "plugin = \"cpu\""'
sleep 2
check "the shell runs it" 'grep -q "plugin cpu loaded" "$LOG"'
click 879 426 # Settings
shot "$D/plugins-3-settings.png"
check "a new tile stands at the right edge" 'grep -A2 "plugin = \"cpu\"" "$TOML" | grep -q "^x = 10000"'

# The form: "Refresh every (seconds)" (1-60), then "Chart on the panel".
click 865 539
keys key End type 5 sleep 600
check "a number is written" 'grep -q "^interval = 25" "$TOML"'
keys key End type 0 sleep 600
check "a number out of range is not" 'grep -q "^interval = 25" "$TOML"'
shot "$D/plugins-4-bad-number.png"
click 959 579 # the chart switch
check "a switch is written" 'grep -q "^graph = true" "$TOML"'
click 579 611 # Restore defaults
check "defaults remove [plugins.cpu]" '! grep -q "^\[plugins.cpu\]" "$TOML"'
click 950 426 # Remove
sleep 1
check "remove deletes the plugin" '[[ ! -e $PLUGINS/cpu ]]'
check "and takes it off the panel and desktop" '! grep -q "cpu" "$TOML"'
shot "$D/plugins-5-removed.png"

# A plugin for amber: its columns as switches, the Amber filter, the Amber page.
mkdir -p "$PLUGINS" && cp -r "$SCRATCH/amber-plugin" "$PLUGINS/image-info"
click 942 80 # Refresh
sleep 1
click 702 189 # the Amber filter
shot "$D/plugins-6-amber.png"
click 531 348 # Column in amber: Dimensions
check "a column switch writes [amber] columns" 'grep -q "^columns = \[\"image-info.size\"\]" "$TOML"'
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
"$REL/jantar-settings" --page amber >"$D/settings-amber.log" 2>&1 &
SP=$!
sleep 2
shot "$D/plugins-7-amber-page.png"
check "the Amber page runs" 'kill -0 $SP 2>/dev/null'
# The plugins' columns are at the bottom of the page.
$TI move 700 400 sleep 200 scroll 10 sleep 600 >>"$D/ti.log" 2>&1
shot "$D/plugins-7b-amber-page-columns.png"
click 483 347 # Taken — Image information
check "the Amber page adds a column after the others" 'grep -q "^columns = \[\"image-info.size\", \"image-info.taken\"\]" "$TOML"'
click 483 316 # Dimensions — Image information
check "and hides one" 'grep -q "^columns = \[\"image-info.taken\"\]" "$TOML"'
shot "$D/plugins-8-amber-page-ticked.png"
rm -rf "$PLUGINS/image-info"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true

kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
