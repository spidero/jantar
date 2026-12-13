#!/usr/bin/env bash
# The night light in headless labwc: the shell asks for every monitor's gamma table, the
# IPC commands switch it off, on and back to the schedule, a change in jantar.toml (made by
# the "Night light" page of jantar-settings) reaches it, and nothing panics. Headless
# labwc (pixman) may have no gamma: then the shell must only say so, once.
#
#   tools/scenarios/night.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-night.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[term]
autostart = false
[wallpaper]
mode = "single"
color = "#14243a"
[night_light]
enabled = true
schedule = "always"
temperature = 3500
[panel]
length = "100%"
widgets = ["launcher", "spacer", "clock"]
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput -p jantar-settings || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state LANG=${LANG_TEST:-pl_PL.UTF-8} SCRATCH JANTAR_LOG=debug
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/night.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
msg() { "$BIN" msg "$1" 2>&1; }

sleep 2
check "the shell starts it (3500 K)" 'grep -q "night light: 3500 K" "$LOG"'
check "a monitor took it or said it cannot" 'grep -qE "night light: 3500 K on a monitor|cannot be changed|no night light" "$LOG"'
R=$(msg night-light-off)
check "off over IPC ($R)" '[[ $R == "ok: 6500 K" ]]'
R=$(msg night-light-toggle)
check "toggle turns it on ($R)" '[[ $R == "ok: 3500 K" ]]'
R=$(msg night-light-toggle)
check "toggle again turns it off ($R)" '[[ $R == "ok: 6500 K" ]]'
R=$(msg night-light-auto)
check "back to the schedule ($R)" '[[ $R == "ok: 3500 K" ]]'

# The "Night light" page: change the temperature and the schedule the way it writes them.
"$REL/jantar-settings" --page night-light >"$D/settings.log" 2>&1 &
SP=$!
$TI move 5 5 sleep 300 >>"$D/ti.log" 2>&1 # warm up the virtual pointer
sleep 2
shot "$D/night-1.png"
shot "$D/night-1.png"
check "page runs" 'kill -0 $SP 2>/dev/null'
sed -i 's/^temperature = 3500/temperature = 2500/' "$TOML"
sleep 2
check "a new temperature reaches the shell" 'grep -q "night light: 2500 K" "$LOG"'
sed -i 's/^schedule = "always"/schedule = "times"\nfrom = "00:00"\nto = "00:00"/' "$TOML"
sleep 2
check "an empty night means day" '[[ $(msg night-light-auto) == "ok: 6500 K" ]]'
shot "$D/night-2.png"
kill "$SP" 2>/dev/null
wait "$SP" 2>/dev/null || true
check "no panic" '! grep -q "panicked" "$LOG" "$D/settings.log"'
check "says gamma is missing only when switched on (3 times)" '[[ $(grep -c "cannot be changed" "$LOG") -le 3 ]]'
