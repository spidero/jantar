#!/usr/bin/env bash
# Qt programs in Jantar's colours: jantar-shell writes them before the session starts,
# jantar-session tells Qt where they are (only then, and not over the user's own choice),
# another scheme changes the file at once and a program started later takes it. With PyQt 5
# or 6 installed their palettes are read too; a kdeglobals of Plasma's is left alone.
#
#   tools/scenarios/qt-colors.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-qt.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH"/{config/jantar,data,state,stub,run,prefix/bin,prefix/share/jantar}
    printf 'version = 1\n[theme]\nscheme = "dark"\naccent = "#ff8c00"\n[term]\nautostart = false\n[wallpaper]\nmode = "single"\n' \
        >"$SCRATCH/config/jantar/jantar.toml"
    printf '[Colors:Window]\nBackgroundNormal=1,2,3\n' >"$SCRATCH/plasma"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    # An installed session, with a labwc that only writes down its environment.
    cp "$ROOT/dist/session/jantar-session" "$SCRATCH/prefix/bin/"
    ln -s "$ROOT/target/release/jantar-shell" "$SCRATCH/prefix/bin/"
    ln -s "$ROOT/tools/labwc" "$SCRATCH/prefix/share/jantar/labwc"
    printf '#!/bin/sh\nenv\n' >"$SCRATCH/stub/labwc"
    printf '#!/bin/sh\n' >"$SCRATCH/stub/gsettings"
    chmod +x "$SCRATCH/stub/"*
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_STATE_HOME=$SCRATCH/state \
        SCRATCH PATH=$SCRATCH/stub:$PATH
    unset QT_QPA_PLATFORMTHEME KDE_SESSION_VERSION KDE_FULL_SESSION XDG_CONFIG_DIRS QT_STYLE_OVERRIDE
    session() { env XDG_RUNTIME_DIR="$SCRATCH/run" "$@" "$SCRATCH/prefix/bin/jantar-session"; }
    session A=1 >"$SCRATCH/env-on"
    session QT_QPA_PLATFORMTHEME=qt6ct >"$SCRATCH/env-own"
    sed -i 's/^accent/qt = false\naccent/' "$SCRATCH/config/jantar/jantar.toml"
    session A=1 >"$SCRATCH/env-off"
    sed -i '/^qt = false/d' "$SCRATCH/config/jantar/jantar.toml"
    session A=1 >/dev/null
    PATH=${PATH#"$SCRATCH/stub:"} dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/qt-colors.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
QT=$XDG_STATE_HOME/jantar/qt
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }

check "the session tells Qt" 'grep -q "^QT_QPA_PLATFORMTHEME=kde" "$SCRATCH/env-on" && grep -q "^XDG_CONFIG_DIRS=$QT:/etc/xdg" "$SCRATCH/env-on"'
check "the user's own choice stays" 'grep -q "^QT_QPA_PLATFORMTHEME=qt6ct" "$SCRATCH/env-own" && ! grep -q "^XDG_CONFIG_DIRS" "$SCRATCH/env-own"'
check "turned off: nothing is told" '! grep -q "^QT_QPA_PLATFORMTHEME\|^KDE_SESSION" "$SCRATCH/env-off"'

palette() { # version
    QT_QPA_PLATFORM=wayland QT_QPA_PLATFORMTHEME=kde KDE_SESSION_VERSION=6 XDG_CONFIG_DIRS=$QT:/etc/xdg \
        timeout 10 python3 - "$1" 2>/dev/null <<'PY'
import sys
from importlib import import_module
widgets = import_module(f"PyQt{sys.argv[1]}.QtWidgets")
app = widgets.QApplication(["x"])
p = app.palette()
print(p.window().color().name(), p.highlight().color().name())
PY
}
ground() { grep -A1 -m1 '^\[Colors:Window\]$' "$QT/kdeglobals" | sed -n 's/.*=//p' | { IFS=, read -r r g b; printf '#%02x%02x%02x' "$r" "$g" "$b"; }; }
DARK=$(ground)
for v in 5 6; do
    python3 -c "import PyQt$v.QtWidgets" 2>/dev/null || { echo "no PyQt$v: skipped" >>"$RESULT"; continue; }
    check "Qt $v takes the scheme and the accent" '[[ "$(palette $v)" == "$DARK #ff8c00" ]]'
done
sed -i 's/^scheme = "dark"/scheme = "light"/' "$TOML"
sleep 1.2
check "another scheme: the file follows" '[[ $(ground) != "$DARK" ]]'
for v in 5 6; do
    python3 -c "import PyQt$v.QtWidgets" 2>/dev/null || continue
    check "a Qt $v program started now is light" '[[ "$(palette $v)" == "$(ground) #ff8c00" ]]'
done
cp "$SCRATCH/plasma" "$XDG_CONFIG_HOME/kdeglobals"
sed -i 's/^accent = .*/accent = "#4caf50"/' "$TOML"
sleep 1.2
for v in 5 6; do
    echo "with Plasma's own file, Qt $v: $(palette $v)" >>"$RESULT"
done
check "Plasma's file is untouched" 'cmp -s "$SCRATCH/plasma" "$XDG_CONFIG_HOME/kdeglobals"'
sed -i 's/^accent/qt = false\naccent/' "$TOML"
sleep 1.2
check "turned off: this session's programs keep it" '[[ -e $QT/kdeglobals ]]'
"$BIN" qt-colors
check "it goes at the next login" '[[ ! -e $QT/kdeglobals ]]'
check "no panic" '! grep -q panicked "$LOG"'
