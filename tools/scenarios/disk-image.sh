#!/usr/bin/env bash
# Writing a disk image to a USB stick, in headless labwc with a stand-in UDisks2 (as in
# disks.sh) whose stick's "device" is a file in target/ (never a real disk): an image
# that cannot start a computer (no MBR signature, as Windows ISOs) and a file of another
# kind are refused; with a card and a stick in, the note asks which one, then whether to
# overwrite it; the progress shows in the note and in the disks popup; at the end the
# "device" holds the image, byte for byte. A second write is cancelled.
#
#   tools/scenarios/disk-image.sh [--no-build] [--site]
#
# --site: on a wallpaper from ../jantar-wallpapers, and the popup's shot copied to
# docs/screenshots/usb-image.png (the website's Features page).
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    build=1 SITE=
    for a in "$@"; do
        case $a in
            --no-build) build=0 ;;
            --site) SITE=$ROOT/docs/screenshots/usb-image.png ;;
            *) echo "unknown option: $a" >&2; exit 2 ;;
        esac
    done
    background='color = "#14243a"'
    if [[ -n $SITE ]]; then
        wall=$(realpath "$ROOT/../jantar-wallpapers/mountains/mountains-4.webp") || exit 1
        background="image = \"$wall\""
    fi
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-image.XXXXXX")
    # Big files on the build disk, not in memory (/tmp is often tmpfs).
    BIG=$(mktemp -d "$ROOT/target/disk-image.XXXXXX")
    trap 'rm -rf "$SCRATCH" "$BIG"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/bin"
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<TOML
version = 1
[wallpaper]
mode = "single"
$background
[panel]
length = "100%"
widgets = ["launcher", "spacer", "disks", "clock"]
[term]
autostart = false
TOML
    printf '#!/bin/sh\necho "$@" >>"%s/opened"\n' "$SCRATCH" >"$SCRATCH/bin/xdg-open"
    chmod +x "$SCRATCH/bin/xdg-open"
    # A hybrid ISO (as Linux live images: an MBR signature at 510), big enough to watch.
    head -c 1G /dev/urandom >"$BIG/live.iso"
    printf '\x55\xaa' | dd of="$BIG/live.iso" bs=1 seek=510 conv=notrunc status=none
    # For Cancel: a sparse one, too long for a fast SSD to finish before the click.
    truncate -s 4G "$BIG/long.iso"
    printf '\x55\xaa' | dd of="$BIG/long.iso" bs=1 seek=510 conv=notrunc status=none
    # An ISO only for optical discs (as Windows ones): no signature.
    head -c 1M /dev/zero >"$BIG/windows.iso"
    echo text >"$BIG/notes.txt"
    : >"$BIG/device"
    if ((build)); then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 PATH="$SCRATCH/bin:$PATH" \
        FAKE="$ROOT/tools/scenarios/fake-udisks.py" FAKE_LOG=$SCRATCH/udisks.log \
        FAKE_PID=$SCRATCH/fake.pid BIG SITE
    dbus-run-session -- bash -c '
        export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
        python3 "$FAKE" "$FAKE_LOG" "$BIG/device" & echo $! >"$FAKE_PID"
        for _ in $(seq 30); do grep -q ready "$FAKE_LOG" 2>/dev/null && break; sleep 0.1; done
        "$0/tools/run-nested.sh" --release --no-build --headless --timeout 90 --script "$0/tools/scenarios/disk-image.sh"
        kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
wait_for() {
    local n=${3:-40}
    for _ in $(seq "$n"); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done
    return 1
}
FP=$(cat "$FAKE_PID")
msg() { "$BIN" msg write-image "$1" >>"$D/msg.log" 2>&1; }
click() { $TI move "$1" "$2" sleep 200 click left sleep 600 >>"$D/ti.log" 2>&1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
wait_for 'disks: UDisks2 has' "$LOG"

msg "$BIG/windows.iso"
wait_for 'windows.iso: not written' "$LOG"
check "an ISO that cannot start a computer is refused" "grep -q 'windows.iso: not written (NotHybrid)' '$LOG'"
sleep 0.5
shot "$D/image-not-hybrid.png"
msg "$BIG/notes.txt"
wait_for 'notes.txt: not written' "$LOG"
check "a file of another kind is refused" "grep -q 'notes.txt: not written (Kind)' '$LOG'"

kill -USR1 "$FP"
wait_for 'disks: Added' "$LOG"
sleep 1.5
msg "$BIG/live.iso"
wait_for 'stick(s) it fits on' "$LOG"
check "with a card and a stick in, both are offered" "grep -q 'live.iso (1073741824 bytes): 2 stick(s)' '$LOG'"
sleep 0.5
shot "$D/image-pick.png"
# The stick: the last button.
click 1199 89
wait_for 'image .*live.iso' "$LOG"
sleep 0.5
shot "$D/image-confirm.png"
click 1225 103
wait_for 'opened for writing' "$LOG" 80
check "the stick's whole device is opened, by nobody else (O_EXCL)" "grep -q '^open sdb rw 128' '$FAKE_LOG'"
sleep 0.4
shot "$D/image-writing.png"
# The popup follows it too.
$TI move 1197 700 sleep 200 click left sleep 700 >>"$D/ti.log" 2>&1
shot "$D/image-popup.png"
[[ -n ${SITE:-} ]] && cp "$D/image-popup.png" "$SITE"
wait_for 'writing .*live.iso ended' "$LOG" 900
check "the image is written and checked ($(grep -o 'live.iso ended: .*' "$LOG"))" \
    "grep -q 'live.iso ended: Ok(Done { checked: true })' '$LOG'"
check "the device holds the image, byte for byte" "cmp -s '$BIG/live.iso' '$BIG/device'"
sleep 0.5
shot "$D/image-done.png"
# Closed by another click on the widget.
$TI move 1197 700 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1

# Another one, cancelled while it is being written: Cancel is clicked as soon as the
# device is open, not after a fixed time (a fast SSD writes over 1 GB a second).
: >"$BIG/device"
opened=$(grep -c 'opened for writing' "$LOG")
msg "$BIG/long.iso"
wait_for 'long.iso (.*2 stick' "$LOG"
sleep 0.5
click 1199 89
sleep 0.3
$TI move 1225 103 sleep 200 click left sleep 50 >>"$D/ti.log" 2>&1
for _ in $(seq 80); do (($(grep -c 'opened for writing' "$LOG") > opened)) && break; sleep 0.05; done
# Time for the note to show the button.
$TI move 1221 121 sleep 200 click left sleep 100 >>"$D/ti.log" 2>&1
wait_for 'long.iso ended' "$LOG" 300
check "Cancel stops it ($(grep -o 'long.iso ended: .*' "$LOG"))" \
    "grep -q 'long.iso ended: Ok(Cancelled)' '$LOG' && [[ \$(stat -c %s '$BIG/device') -lt 4294967296 ]]"
sleep 0.5
shot "$D/image-cancelled.png"
check "no panics" "! grep -q panicked '$LOG'"
