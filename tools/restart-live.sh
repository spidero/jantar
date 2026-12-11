#!/bin/sh
# Rebuild jantar-shell and swap it into the running Jantar session (no logout).
#
#   tools/restart-live.sh             build release from this checkout and run it
#   tools/restart-live.sh --debug     same, with JANTAR_LOG=debug
#   tools/restart-live.sh --installed go back to the installed jantar-shell (package or install.sh)
#
# The running shell is stopped with `msg quit` (a clean exit, so the session's
# autostart loop does not restart it). The new one is detached from this terminal;
# its output goes to $XDG_STATE_HOME/jantar/jantar-shell.dev.log. It is not restarted
# after a crash: run this script again.
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
state=${XDG_STATE_HOME:-$HOME/.local/state}/jantar
log=$state/jantar-shell.dev.log
mkdir -p "$state"

[ -n "${WAYLAND_DISPLAY:-}" ] || { echo "WAYLAND_DISPLAY is not set: run inside the session" >&2; exit 1; }

bin=$ROOT/target/release/jantar-shell
loglevel=${JANTAR_LOG:-info}
installed=0
case "${1:-}" in
    --installed)
        installed=1
        # The package's copy (/usr/bin) or install.sh's (/usr/local/bin).
        for b in /usr/bin/jantar-shell /usr/local/bin/jantar-shell; do
            [ -x "$b" ] && { bin=$b; break; }
        done
        [ "$bin" != "$ROOT/target/release/jantar-shell" ] || { echo "jantar-shell is not installed" >&2; exit 1; }
        ;;
    --debug) loglevel=debug ;;
    "") ;;
    *) sed -n '2,10p' "$0" >&2; exit 2 ;;
esac

if [ $installed -eq 0 ]; then
    # A failed build leaves the running shell alone.
    cargo build --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell
fi

# Stop the running instance of this display (if any) and wait for it to go away.
if "$bin" msg quit >/dev/null 2>&1; then
    i=0
    while "$bin" msg version >/dev/null 2>&1 && [ $i -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
fi

echo "--- $bin started $(date '+%F %T') (JANTAR_LOG=$loglevel)" >>"$log"
JANTAR_LOG=$loglevel setsid "$bin" >>"$log" 2>&1 </dev/null &
pid=$!

sleep 0.5
if kill -0 "$pid" 2>/dev/null; then
    echo "running: pid $pid, $("$bin" msg version 2>/dev/null || echo 'no answer yet')"
    echo "log: $log"
else
    echo "jantar-shell exited at start; last lines of $log:" >&2
    tail -n 20 "$log" >&2
    exit 1
fi
