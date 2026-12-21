#!/usr/bin/env bash
# jantar-displays in headless labwc with two outputs: list, test, apply a new layout
# (position, scale, rotation, mode, one output off and on again), checked with wlr-randr.
#
#   tools/scenarios/displays.sh
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    # Monitor positions, scale and switching outputs off come from wlr-randr.
    if ! command -v wlr-randr >/dev/null; then
        echo "displays.sh: needs wlr-randr (apt install wlr-randr)" >&2
        exit 1
    fi
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    cargo build -q --manifest-path "$ROOT/Cargo.toml" -p jantar-displays --example displays || exit 1
    "$ROOT/tools/run-nested.sh" --release --headless --outputs 2 --script "$ROOT/tools/scenarios/displays.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
DISPLAYS=$(dirname "$BIN")/../debug/examples/displays

check() { # check WHAT COMMAND...: PASS when the command succeeds
    local what=$1; shift
    if "$@" >/dev/null 2>&1; then echo "PASS $what" >>"$RESULT"; else echo "FAIL $what" >>"$RESULT"; fi
}
# randr OUTPUT FIELD: Position / Scale / Transform / Enabled / current mode of an output.
randr() {
    wlr-randr | awk -v o="$1" -v f="$2" '
        /^[^ ]/ { cur = $1 }
        cur == o && f == "Mode" && /current/ { print $1; exit }
        cur == o && $1 == f":" { print $2; exit }'
}

$DISPLAYS >"$RESULT.list" 2>&1
check "two outputs listed" test "$(grep -c '^HEADLESS-' "$RESULT.list")" -eq 2
cat "$RESULT.list" >>"$RESULT"

check "test of a valid layout succeeds" sh -c "'$DISPLAYS' test HEADLESS-2 x=1280 y=0 scale=1.5 | grep -qx Succeeded"
check "test changes nothing" test "$(randr HEADLESS-2 Scale)" = "1.000000"

$DISPLAYS apply HEADLESS-2 x=1280 y=0 scale=1.5 >>"$RESULT" 2>&1
check "apply: position" test "$(randr HEADLESS-2 Position)" = "1280,0"
check "apply: scale" test "$(randr HEADLESS-2 Scale)" = "1.500000"

$DISPLAYS apply HEADLESS-1 rotate=90 mode=1024x768 >>"$RESULT" 2>&1
check "apply: rotation" test "$(randr HEADLESS-1 Transform)" = "90"
check "apply: custom mode" test "$(randr HEADLESS-1 Mode)" = "1024x768"
wlr-randr >>"$RESULT"

$DISPLAYS apply HEADLESS-1 off >>"$RESULT" 2>&1
check "apply: output off" test "$(randr HEADLESS-1 Enabled)" = "no"
$DISPLAYS apply HEADLESS-1 on >>"$RESULT" 2>&1
check "apply: output on again" test "$(randr HEADLESS-1 Enabled)" = "yes"
check "shell survived the layout changes" kill -0 "$P"
