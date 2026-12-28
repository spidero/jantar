#!/usr/bin/env bash
# GTK programs follow the theme's scheme in headless labwc: `color-scheme` and, for GTK 3,
# Adwaita or Adwaita-dark; a theme someone chose stays. In a settings database of its own.
#
#   tools/scenarios/gtk-theme.sh [--no-build]
#
# Needs dbus-run-session, gsettings and the Adwaita-dark theme (gnome-themes-extra-data);
# with python3-gi it also asks GTK 3 for its colours. Results (PASS/FAIL lines) in
# target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    [[ -e /usr/share/themes/Adwaita-dark/gtk-3.0/gtk.css ]] || { echo "needs gnome-themes-extra-data" >&2; exit 1; }
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell || exit 1
    fi
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-gtk.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/state" "$SCRATCH/run"
    chmod 700 "$SCRATCH/run"
    printf 'version = 1\n[theme]\nscheme = "dark"\n[term]\nautostart = false\n' >"$SCRATCH/config/jantar/jantar.toml"
    # dconf keeps its database in XDG_CONFIG_HOME and its cache in XDG_RUNTIME_DIR.
    env -u GTK_THEME GSETTINGS_BACKEND=dconf XDG_CONFIG_HOME="$SCRATCH/config" XDG_STATE_HOME="$SCRATCH/state" \
        XDG_RUNTIME_DIR="$SCRATCH/run" JANTAR_LOG=debug \
        dbus-run-session -- "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/gtk-theme.sh"
    grep -q '^PASS finished' "$ROOT/target/run-nested/result.txt" && ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
TOML=$XDG_CONFIG_HOME/jantar/jantar.toml
S=org.gnome.desktop.interface
check() { if eval "$2"; then echo "PASS $1" >>"$RESULT"; else echo "FAIL $1" >>"$RESULT"; fi; }
is() { for _ in $(seq 20); do [[ $(gsettings get $S "$1") == "'$2'" ]] && return 0; sleep 0.2; done; return 1; }
scheme() { sed -i "s/^scheme = .*/scheme = \"$1\"/" "$TOML"; }
# "dark" or "light": the background a new GTK 3 program draws.
gtk3() {
    python3 - <<'PY' 2>/dev/null
import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk
w = Gtk.Window(); w.realize()
c = w.get_style_context().lookup_color("theme_bg_color")[1]
print("dark" if c.red + c.green + c.blue < 1.5 else "light")
PY
}
has_gi() { [[ -n $(gtk3) ]]; }

check "a dark scheme: programs prefer dark" "is color-scheme prefer-dark"
check "and GTK 3 gets its dark theme" "is gtk-theme Adwaita-dark"
if has_gi; then check "a GTK 3 program is dark" "[[ \$(gtk3) == dark ]]"; fi
scheme light
check "a light scheme: light again" "is color-scheme prefer-light && is gtk-theme Adwaita"
if has_gi; then check "a GTK 3 program is light" "[[ \$(gtk3) == light ]]"; fi
gsettings set $S gtk-theme Greybird
scheme dark
check "a theme someone chose stays" "is color-scheme prefer-dark && sleep 1 && is gtk-theme Greybird"
check "no panics" "! grep -q panicked '$LOG'"
echo "PASS finished" >>"$RESULT"
