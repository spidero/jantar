#!/usr/bin/env bash
# Sticky notes (the `notes` plugin of jantar-plugins, a plugin with `multiple = true`) in
# headless labwc: a click lets you write on a note, the text is saved in the plugin's data
# folder, the tile menu changes its color and adds another note with its own id, and a
# removed note's text is kept for bringing back.
#
#   tools/scenarios/notes.sh [--no-build]
#
# The plugin comes from JANTAR_PLUGINS (default ../jantar-plugins).
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    PLUGINS=${JANTAR_PLUGINS:-$ROOT/../jantar-plugins}
    if [[ ! -f $PLUGINS/plugins/notes/plugin.lua ]]; then
        echo "notes.sh: no notes plugin in $PLUGINS (set JANTAR_PLUGINS)" >&2
        exit 1
    fi
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-notes.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data/jantar/plugins" "$SCRATCH/state" "$SCRATCH/desk"
    cp -r "$PLUGINS/plugins/notes" "$SCRATCH/data/jantar/plugins/"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#2b3a4a"
[panel]
widgets = ["launcher", "spacer", "clock"]
[term]
autostart = false
[[desktop.tiles]]
plugin = "notes"
id = "a1"
x = 600
y = 100
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 50 \
        --script "$ROOT/tools/scenarios/notes.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
CONF=$XDG_CONFIG_HOME/jantar/jantar.toml
DATA=$XDG_DATA_HOME/jantar/plugin-data/notes
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
# Menu rows (default font 14 px): 4 px padding, 28 px each; $1 = the menu's top, $2 = row.
row() { echo $(($1 + 4 + 28 * $2 + 14)); }
# The tile menu of a note: title, 4 other colors, "Size", small, medium, large,
# "Add another", "Remove from the desktop", plugin settings.

$TI move 300 500 sleep 1000 >>"$D/ti.log" 2>&1
check "the note is shown" "grep -q 'desktop: 1 tiles' '$LOG' && grep -q 'plugin notes loaded' '$LOG'"
shot "$D/notes-empty.png"

# The medium tile is 230 x 140 at (600, 100). A click, then writing; the keyboard lives
# only as long as one jantar-testinput call, so all the typing is in one.
$TI key Shift_L sleep 400 move 715 170 sleep 200 click left sleep 400 \
    type "Buy milk" key Return type "Call Anna at 5" sleep 2500 key Escape sleep 600 \
    >>"$D/ti.log" 2>&1 &
TYPING=$!
sleep 3.5
shot "$D/notes-editing.png"
wait "$TYPING"
sleep 0.5
check "the text is saved in the note's file" "[[ \$(cat '$DATA/a1.txt' 2>/dev/null) == \$'Buy milk\nCall Anna at 5' ]]"
check "a click starts writing on the note" "grep -q 'tiles: editing tile 0' '$LOG'"

# Color: pink (the second color after yellow).
$TI move 715 170 sleep 200 click right sleep 400 move 755 "$(row 170 1)" sleep 200 click left sleep 800 \
    >>"$D/ti.log" 2>&1
check "the menu changes the color" "grep -q '^a1 pink' '$DATA/colors.txt'"

# "Add another": a second note with an id of its own, beside the first one.
$TI move 715 170 sleep 200 click right sleep 400 move 755 "$(row 170 9)" sleep 200 click left sleep 1200 \
    >>"$D/ti.log" 2>&1
check "another note is added" "[[ \$(grep -c 'plugin = \"notes\"' '$CONF') == 2 ]]"
check "the new note has its own id" "[[ \$(grep -c '^id = ' '$CONF') == 2 ]] && ! grep -q 'id = \"a1\"' <(grep '^id' '$CONF' | tail -1)"
check "the plugin is not reloaded for a new note" "[[ \$(grep -c 'plugin notes loaded' '$LOG') == 1 ]]"
# The new note stands at (624, 124): write on its uncovered lower right corner.
$TI key Shift_L sleep 400 move 820 250 sleep 200 click left sleep 400 type "Second note" sleep 300 key Escape sleep 600 \
    >>"$D/ti.log" 2>&1
check "the second note has its own file" "grep -qx 'Second note' '$DATA'/*.txt && [[ \$(ls '$DATA'/*.txt | wc -l) == 3 ]]"
shot "$D/notes.png"

# Remove the first note through its menu: its file goes, its text is kept once.
# (It lies under the new one; its top left corner is still visible.)
$TI move 610 110 sleep 200 click right sleep 400 move 650 "$(row 110 10)" sleep 200 click left sleep 1000 \
    >>"$D/ti.log" 2>&1
check "the removed note's tile is gone" "! grep -q 'id = \"a1\"' '$CONF'"
check "its file is gone" "[[ ! -e '$DATA/a1.txt' ]]"
check "its text is kept for bringing back" "grep -q 'Call Anna' '$DATA/removed.txt'"
check "no panics" "! grep -q panicked '$LOG'"
