#!/usr/bin/env bash
# Run jantar-shell inside a nested labwc for testing.
#
#   tools/run-nested.sh [options] [-- shell args]
#
# Options:
#   --release        build and run the release binary
#   --no-build       skip cargo build
#   --headless       no window (for automated checks); requires --shot or --measure
#   --outputs N      number of outputs (headless only; nested window mode supports 1)
#   --shot [FILE]    take a screenshot with grim after startup (default target/run-nested/shot.png)
#   --measure SECS   measure idle RSS/PSS/CPU of jantar-shell over SECS seconds
#   --foot           also start a foot terminal (window mode)
#   --wait SECS      delay before screenshot/measure/script (default 2)
#   --timeout SECS   time allowed for the script, beyond --wait and --measure (default 30)
#   --labwc DIR      labwc's configuration directory (default tools/labwc), e.g. one written by
#                    `jantar-shell labwc-config` with JANTAR_LABWC_DIR set
#   --script FILE    after the delay, source FILE inside labwc (bash). It can use
#                    `shot FILE` (grim screenshot), $P (jantar-shell pid), $LOG and $RESULT;
#                    e.g. edit jantar.toml under $XDG_CONFIG_HOME and take screenshots.
#
# Without --shot/--measure in window mode labwc runs until closed (Super+Q or closing the window).
set -euo pipefail

command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT="$ROOT/target/run-nested"
PROFILE=debug
BUILD=1
HEADLESS=0
OUTPUTS=1
SHOT=""
MEASURE=0
FOOT=0
WAIT=2
EXTRA=30
SCRIPT=""
LABWC_DIR="$ROOT/tools/labwc"
SHELL_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --release) PROFILE=release ;;
        --no-build) BUILD=0 ;;
        --headless) HEADLESS=1 ;;
        --outputs) OUTPUTS=$2; shift ;;
        --shot)
            if [[ ${2:-} != "" && ${2:0:2} != "--" ]]; then SHOT=$2; shift; else SHOT="$OUT/shot.png"; fi ;;
        --measure) MEASURE=$2; shift ;;
        --foot) FOOT=1 ;;
        --wait) WAIT=$2; shift ;;
        --timeout) EXTRA=$2; shift ;;
        --script) SCRIPT=$(realpath "$2"); shift ;;
        --labwc) LABWC_DIR=$(realpath "$2"); shift ;;
        --) shift; SHELL_ARGS=("$@"); break ;;
        -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

command -v labwc >/dev/null || { echo "labwc not installed" >&2; exit 1; }
if [[ $HEADLESS -eq 1 && -z $SHOT && $MEASURE -eq 0 && -z $SCRIPT ]]; then
    echo "--headless needs --shot, --measure or --script" >&2; exit 2
fi
if [[ $HEADLESS -eq 0 && $OUTPUTS -ne 1 ]]; then
    echo "multiple outputs work only with --headless (nested wlroots ignores WLR_WAYLAND_OUTPUTS)" >&2; exit 2
fi
if [[ $HEADLESS -eq 0 && -z ${WAYLAND_DISPLAY:-} ]]; then
    echo "window mode needs a running Wayland session (WAYLAND_DISPLAY)" >&2; exit 1
fi

mkdir -p "$OUT"
if [[ $BUILD -eq 1 ]]; then
    if [[ $PROFILE == release ]]; then cargo build --release -p jantar-shell; else cargo build -p jantar-shell; fi
fi
BIN="$ROOT/target/$PROFILE/jantar-shell"
[[ -x $BIN ]] || { echo "missing $BIN" >&2; exit 1; }

# The inner script runs inside labwc (gets labwc's WAYLAND_DISPLAY).
INNER="$OUT/inner.sh"
RESULT="$OUT/result.txt"
LOG="$OUT/jantar-shell.log"
rm -f "$RESULT"
AUTO_EXIT=0
[[ -n $SHOT || $MEASURE -gt 0 || -n $SCRIPT ]] && AUTO_EXIT=1
{
    echo '#!/usr/bin/env bash'
    printf 'BIN=%q; LOG=%q; RESULT=%q; SHOT=%q; MEASURE=%q; WAIT=%q; FOOT=%q; AUTO_EXIT=%q; SCRIPT=%q\n' \
        "$BIN" "$LOG" "$RESULT" "$SHOT" "$MEASURE" "$WAIT" "$FOOT" "$AUTO_EXIT" "$SCRIPT"
    printf 'ARGS=('
    [[ ${#SHELL_ARGS[@]} -gt 0 ]] && printf '%q ' "${SHELL_ARGS[@]}"
    printf ')\n'
    cat <<'IN'
[[ $FOOT -eq 1 ]] && foot >/dev/null 2>&1 &
"$BIN" "${ARGS[@]}" >"$LOG" 2>&1 &
P=$!
alive() { kill -0 "$P" 2>/dev/null; }
ticks() { awk '{print $14+$15}' "/proc/$P/stat"; }
shot() { grim "$1" && echo "screenshot: $1" >>"$RESULT"; }
sleep "$WAIT"
if [[ -n $SHOT ]]; then shot "$SHOT"; fi
if [[ -n $SCRIPT ]]; then
    # shellcheck disable=SC1090
    source "$SCRIPT" || echo "script failed: $SCRIPT" >>"$RESULT"
fi
if [[ $MEASURE -gt 0 ]]; then
    if alive; then
        t1=$(ticks); sleep "$MEASURE"
        if alive; then
            t2=$(ticks)
            rss=$(awk '/VmRSS/{print $2}' "/proc/$P/status")
            pss=$(awk '/^Pss:/{s+=$2} END{print s}' "/proc/$P/smaps_rollup")
            thr=$(ls "/proc/$P/task" | wc -l)
            hz=$(getconf CLK_TCK)
            echo "rss_kb=$rss pss_kb=$pss threads=$thr idle_cpu_ms=$(( (t2-t1)*1000/hz )) over_s=$MEASURE" >>"$RESULT"
        else
            echo "jantar-shell exited during measurement" >>"$RESULT"
        fi
    else
        echo "jantar-shell not running (exited before measurement)" >>"$RESULT"
    fi
fi
if [[ $AUTO_EXIT -eq 1 ]]; then
    alive && kill "$P"
    labwc --exit
fi
IN
} >"$INNER"
chmod +x "$INNER"

# Inside the Jantar session the shell would write the session's own labwc configuration
# (and the test's settings would land there): only into a directory of the test's own.
[[ -z ${JANTAR_LABWC_DIR:-} ]] && unset JANTAR_LABWC_SHIPPED

# The shell tells GTK its theme, cursor and text size with gsettings: not to the session
# this runs in. A scenario that reads them back sets "dconf" and its own D-Bus session.
export GSETTINGS_BACKEND=${GSETTINGS_BACKEND:-memory}

ENVV=()
if [[ $HEADLESS -eq 1 ]]; then
    # The scenarios click at fixed places in a settings window of the old size.
    ENVV=(WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS="$OUTPUTS" WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
        JANTAR_SETTINGS_SIZE="${JANTAR_SETTINGS_SIZE:-720x620}")
fi
TIMEOUT=()
[[ $AUTO_EXIT -eq 1 ]] && TIMEOUT=(timeout $((${WAIT%.*} + 1 + MEASURE + EXTRA)))

set +e
env "${ENVV[@]+"${ENVV[@]}"}" "${TIMEOUT[@]+"${TIMEOUT[@]}"}" \
    labwc -C "$LABWC_DIR" -s "$INNER" >"$OUT/labwc.log" 2>&1
code=$?
set -e
[[ -f $RESULT ]] && cat "$RESULT"
echo "jantar-shell log: $LOG"
[[ $code -eq 124 ]] && { echo "labwc timed out" >&2; exit 1; }
exit 0
