#!/usr/bin/env bash
# Install Jantar as a login session (GDM, SDDM and other display managers).
#
#   tools/install.sh              build (as you) and install to /usr/local (asks for sudo)
#   tools/install.sh --no-build   install the existing release build
#   tools/install.sh --uninstall  remove everything installed here
#
# Installs the files listed in dist/layout.txt and dist/layout-amber.txt, not the remote desktop plugin
# (dist/layout-remote.txt, a choice of its own), under /usr/local (the session file in
# /usr/share/wayland-sessions). Requires labwc (apt install labwc); the plugin catalog
# needs curl and gpgv. Packages: tools/package.sh.
set -euo pipefail

command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PREFIX=/usr/local
BUILD=1
UNINSTALL=0
for arg in "$@"; do
    case "$arg" in
        --no-build) BUILD=0 ;;
        --uninstall) UNINSTALL=1 ;;
        -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done
[[ $EUID -eq 0 ]] && { echo "run as your user; the script calls sudo only for copying" >&2; exit 1; }

# <mode> <source> <destination>, comments and blank lines skipped.
# Both packages' files: jantar and jantar-amber (the file manager).
layout() { grep -hv '^\s*\(#\|$\)' "$ROOT/dist/layout.txt" "$ROOT/dist/layout-amber.txt"; }
dest() { [[ $1 == /* ]] && echo "$1" || echo "$PREFIX/$1"; }

if [[ $UNINSTALL -eq 1 ]]; then
    layout | while read -r _ _ to; do sudo rm -fv "$(dest "$to")"; done
    sudo rm -rfv "$PREFIX/share/jantar"
    exit 0
fi

command -v labwc >/dev/null || { echo "labwc is not installed (sudo apt install labwc)" >&2; exit 1; }
if [[ $BUILD -eq 1 ]]; then
    cargo build --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-settings -p jantar-term -p jantar-lock -p jantar-amber
fi
layout | while read -r mode from _; do
    [[ -e $ROOT/$from ]] || { echo "missing $ROOT/$from (run without --no-build)" >&2; exit 1; }
done
layout | while read -r mode from to; do
    sudo install -Dm"$mode" "$ROOT/$from" "$(dest "$to")"
done

# What the packages recommend, which an install from source does not bring.
missing=()
[[ -e /usr/share/xdg-desktop-portal/portals/wlr.portal ]] ||
    missing+=("xdg-desktop-portal-wlr (screenshots and screen sharing: Flameshot, ksnip, browsers)")
agent=0
for p in /usr/lib/*/libexec/polkit-*-agent-1 /usr/libexec/polkit-*-agent-1 /usr/lib/polkit-gnome/*agent-1 \
    /usr/lib/policykit-1-gnome/*agent-1; do
    [[ -x $p ]] && agent=1
done
command -v lxqt-policykit-agent >/dev/null && agent=1
[[ $agent -eq 1 ]] || missing+=("a polkit agent, e.g. mate-polkit (programs asking for the administrator password)")
if [[ ${#missing[@]} -gt 0 ]]; then
    echo
    echo "Recommended, not installed:"
    printf '  - %s\n' "${missing[@]}"
fi

echo
echo "Installed. Log out and choose \"Jantar\" in the session menu of the login screen."
echo "jantar-shell log: ~/.local/state/jantar/jantar-shell.log"
