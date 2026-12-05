#!/usr/bin/env bash
# Install Jantar as a login session (GDM, SDDM and other display managers).
#
#   tools/install.sh              build (as you) and install to /usr/local (asks for sudo)
#   tools/install.sh --no-build   install the existing release build
#   tools/install.sh --uninstall  remove everything installed here
#
# Installs:
#   /usr/local/bin/jantar-shell, jantar-settings, jantar-session
#   /usr/local/share/jantar/labwc/        (rc.xml, menu.xml, autostart)
#   /usr/share/wayland-sessions/jantar.desktop
#     (in /usr/share: every display manager looks there, not all look in /usr/local)
# Requires labwc (apt install labwc).
set -euo pipefail

command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PREFIX=/usr/local
SESSIONS=/usr/share/wayland-sessions
BUILD=1
UNINSTALL=0
for arg in "$@"; do
    case "$arg" in
        --no-build) BUILD=0 ;;
        --uninstall) UNINSTALL=1 ;;
        -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done
[[ $EUID -eq 0 ]] && { echo "run as your user; the script calls sudo only for copying" >&2; exit 1; }

if [[ $UNINSTALL -eq 1 ]]; then
    sudo rm -fv "$PREFIX/bin/jantar-shell" "$PREFIX/bin/jantar-settings" "$PREFIX/bin/jantar-session" "$PREFIX/share/applications/jantar-settings.desktop" "$SESSIONS/jantar.desktop"
    sudo rm -rfv "$PREFIX/share/jantar"
    exit 0
fi

command -v labwc >/dev/null || { echo "labwc is not installed (sudo apt install labwc)" >&2; exit 1; }
if [[ $BUILD -eq 1 ]]; then
    cargo build --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-settings
fi
BIN="$ROOT/target/release/jantar-shell"
for b in "$BIN" "$ROOT/target/release/jantar-settings"; do
    [[ -x $b ]] || { echo "missing $b (run without --no-build)" >&2; exit 1; }
done

sudo install -Dm755 "$BIN" "$PREFIX/bin/jantar-shell"
sudo install -Dm755 "$ROOT/target/release/jantar-settings" "$PREFIX/bin/jantar-settings"
sudo install -Dm644 "$ROOT/dist/jantar-settings.desktop" "$PREFIX/share/applications/jantar-settings.desktop"
sudo install -Dm755 "$ROOT/dist/session/jantar-session" "$PREFIX/bin/jantar-session"
sudo install -Dm644 -t "$PREFIX/share/jantar/labwc" \
    "$ROOT/dist/labwc/rc.xml" "$ROOT/dist/labwc/menu.xml" "$ROOT/dist/labwc/autostart"
sudo install -Dm644 "$ROOT/dist/session/jantar.desktop" "$SESSIONS/jantar.desktop"

echo
echo "Installed. Log out and choose \"Jantar\" in the session menu of the login screen."
echo "jantar-shell log: ~/.local/state/jantar/jantar-shell.log"
