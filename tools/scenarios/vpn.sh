#!/usr/bin/env bash
# The VPN part of the network popup in headless labwc, with a stand-in NetworkManager
# (one OpenVPN connection saved) and a stand-in file chooser portal, both on a private
# bus given to the shell as the system and session bus: the list, turning a VPN on and
# off, "Connect automatically", "Add from file…" with a file that is not WireGuard and
# with one that is (its private key never logged, the wg-quick lines named), the new
# connection turned on, set to connect by itself (its settings sent back without the
# key: NetworkManager keeps it), and removed; a second file of the same name gets an
# interface of its own; the popup fits a low screen; and without Wi-Fi the popup shows the
# wired connection.
#
#   tools/scenarios/vpn.sh [--no-build]
#
# Results (PASS/FAIL lines) in target/run-nested/result.txt; exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    command -v dbus-run-session >/dev/null && python3 -c 'import gi' 2>/dev/null ||
        { echo "needs dbus-run-session and python3-gi" >&2; exit 1; }
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-vpn.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" "$SCRATCH/files"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
# Clicks below assume a full-width panel.
length = "100%"
widgets = ["launcher", "spacer", "network", "clock"]
[term]
autostart = false
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    # Keys made up for the test (32 random bytes each).
    key() { head -c 32 /dev/urandom | base64; }
    PRIVATE=$(key)
    cat >"$SCRATCH/files/wg-test.conf" <<CONF
# A provider's file.
[Interface]
PrivateKey = $PRIVATE
Address = 10.0.0.2/32, fd00::2/128
DNS = 10.0.0.1
PostUp = iptables -A FORWARD -i %i -j ACCEPT

[Peer]
PublicKey = $(key)
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = vpn.example.org:51820
PersistentKeepalive = 25
CONF
    printf '[Interface]\nAddress = 10.0.0.2/32\n' >"$SCRATCH/files/broken.conf"
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=/usr/share \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 PRIVATE \
        FAKE="$ROOT/tools/scenarios/fake-nm.py" FAKE_LOG=$SCRATCH/nm.log FAKE_PID=$SCRATCH/fake.pid \
        PORTAL="$ROOT/tools/scenarios/fake-portal.py" PORTAL_LOG=$SCRATCH/portal.log FILES=$SCRATCH/files
    parts=(wifi)
    if command -v bwrap >/dev/null; then parts+=(wired); else echo "no bwrap: without the part for a computer without Wi-Fi" >&2; fi
    for PART in "${parts[@]}"; do
        # This computer's own Wi-Fi card is hidden from the shell.
        hide=()
        [[ $PART == wired ]] && hide=(bwrap --dev-bind / / --tmpfs /sys/class/net)
        export PART FAKE_ARGS=$([[ $PART == wired ]] && echo --no-wifi)
        rm -f "$FAKE_LOG" "$PORTAL_LOG"
        "${hide[@]}" dbus-run-session -- bash -c '
            export DBUS_SYSTEM_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS
            python3 "$FAKE" "$FAKE_LOG" $FAKE_ARGS & echo $! >"$FAKE_PID"
            python3 "$PORTAL" "$PORTAL_LOG" "$FILES/broken.conf" "$FILES/wg-test.conf" "$FILES/wg-test.conf" "$FILES/wg-test.conf" & echo $! >>"$FAKE_PID"
            for _ in $(seq 30); do grep -q ready "$FAKE_LOG" 2>/dev/null && grep -q ready "$PORTAL_LOG" 2>/dev/null && break; sleep 0.1; done
            "$0/tools/run-nested.sh" --release --no-build --headless --timeout 90 --script "$0/tools/scenarios/vpn.sh"
            kill $(cat "$FAKE_PID") 2>/dev/null' "$ROOT"
        { echo "== $PART"; cat "$ROOT/target/run-nested/result.txt"; } >>"$SCRATCH/results"
        grep -q '^PASS finished' "$ROOT/target/run-nested/result.txt" || echo "FAIL $PART: did not finish" >>"$SCRATCH/results"
    done
    cp "$SCRATCH/results" "$ROOT/target/run-nested/result.txt"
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
place() {
    grep 'panel layout:' "$LOG" | tail -1 | tr ' ' '\n' | grep '^network:' | awk -F'[:,]' '{print $2, $4}'
}
wait_for() { for _ in $(seq 40); do grep -q "$1" "$2" 2>/dev/null && return 0; sleep 0.1; done; return 1; }
click() { $TI move "$1" "$2" sleep 200 click left sleep "${3:-900}" >>"$D/ti.log" 2>&1; }

$TI move 600 300 sleep 800 >>"$D/ti.log" 2>&1
[[ $PART == wired ]] || wait_for 'network shown: .*Wifi' "$LOG"
read -r x w < <(place)
cx=$((x + w / 2))
open_popup() {
    click "$cx" 705 900
    # "wifi popup placed at X Y W H on a panel Some((PW, PH))", relative to the bottom panel.
    read -r X Y W H _ PH < <(grep -o 'wifi popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | tr '\n' ' ')
    Y=$((720 - PH + ${Y:-0}))
}
open_popup
if [[ -z ${PH:-} ]]; then
    fail "the popup's place was not logged"
    exit
fi
if [[ $PART == wired ]]; then
    wait_for 'vpn: \[("Office VPN"' "$LOG"
    # The connection (12 + 44 + 8), then the VPN header and rows.
    check "without Wi-Fi: the connection in use, then the VPNs" "[[ $H -ge $((12 + 44 + 8 + 36 + 8 + 6 * 44 + 12)) ]]"
    shot "$D/vpn-wired.png"
    click $((X + W - 40)) $((Y + 12 + 44 + 8 + 36 + 8 + 22)) 1200
    check "the VPN's switch is where it is drawn" "grep -q '^vpn connected Office VPN' '$FAKE_LOG'"
    check "no panics" "! grep -q panicked '$LOG'"
    pass finished
    return 0
fi
# The VPN header under 7 Wi-Fi rows (12 + 36 + 8 + 7 × 44 + 8), its rows under it.
HEADY=$((Y + 372 + 18))
row() { echo $((Y + 416 + 44 * $1 + 22)); }
MX=$((X + 150))
SWITCH=$((X + W - 40))
ADD=$((X + W - 40))
wait_for 'vpn: \[("Office VPN", Off, true)\]' "$LOG"
check "the popup lists NetworkManager's VPN (it connects by itself)" \
    "grep -q 'vpn: \[(\"Office VPN\", Off, true)\]' '$LOG'"
shot "$D/vpn-popup.png"

click "$SWITCH" "$(row 0)" 1200
check "its switch turns it on" "grep -q '^vpn up Office VPN' '$FAKE_LOG' && grep -q '^vpn connected Office VPN' '$FAKE_LOG'"
check "the popup shows it connected" "grep -q 'vpn: \[(\"Office VPN\", On, true)\]' '$LOG'"
shot "$D/vpn-on.png"
click "$SWITCH" "$(row 0)"
check "and off" "grep -q '^vpn down Office VPN' '$FAKE_LOG'"

click "$MX" "$(row 0)" 600
shot "$D/vpn-options.png"
click $((X + 58)) "$(row 1)"
check "\"Connect automatically\" off" "grep -q '^update Office VPN auto=False key-sent=False' '$FAKE_LOG'"
check "the popup shows it" "grep -q 'vpn: \[(\"Office VPN\", Off, false)\]' '$LOG'"

# Add from file: a file that is not WireGuard, then one that is.
click "$ADD" "$HEADY" 1500
check "\"Add from file…\" opens a file chooser for .conf files" \
    "grep -q '^pick Choose a WireGuard file \[\*.conf \*.CONF\]' '$PORTAL_LOG'"
check "a file that is not WireGuard is refused" \
    "grep -q 'vpn: notification VpnAddFailed: \"Not a WireGuard file: no \[Interface\] with a PrivateKey\"' '$LOG' && ! grep -q '^added' '$FAKE_LOG'"
shot "$D/vpn-refused.png"
open_popup
click "$ADD" "$HEADY" 1500
check "a WireGuard file is added, not connecting by itself" \
    "grep -q '^added wg-test wireguard iface=wg-test auto=False key=set peers=1 endpoint=vpn.example.org:51820 address=10.0.0.2/32 dns=1' '$FAKE_LOG'"
check "the notification names it and the wg-quick line left out" \
    "grep -q 'vpn: notification VpnAdded: \"wg-test.*left out: PostUp\"' '$LOG'"
check "the private key is never logged" "! grep -qF '$PRIVATE' '$LOG'"
shot "$D/vpn-added.png"

open_popup
wait_for 'vpn: \[("Office VPN", Off, false), ("wg-test", Off, false)\]' "$LOG"
check "the popup lists it" "grep -q '(\"wg-test\", Off, false)' '$LOG'"
click "$SWITCH" "$(row 1)" 1200
check "it connects" "grep -q '^vpn connected wg-test' '$FAKE_LOG'"
click "$MX" "$(row 1)" 600
click $((X + 58)) "$(row 2)"
check "\"Connect automatically\" on: its settings sent back whole, no key" \
    "grep -q '^update wg-test auto=True key-sent=False endpoint=vpn.example.org:51820' '$FAKE_LOG'"
shot "$D/vpn-wireguard.png"
click $((X + W - 60)) "$(row 2)" 500
check "Remove asks first" "! grep -q '^delete wg-test' '$FAKE_LOG'"
shot "$D/vpn-remove.png"
click $((X + W - 60)) "$(row 2)"
check "a second press removes it" "grep -q '^delete wg-test' '$FAKE_LOG' && grep -q 'vpn: \[(\"Office VPN\", Off, false)\]\$' '$LOG'"
# The same file twice: two connections that can both be on.
$TI move 600 300 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
for _ in 1 2; do
    open_popup
    click "$ADD" "$HEADY" 1500
done
check "a second file of the same name gets an interface of its own" \
    "grep -q '^added wg-test wireguard iface=wg-test ' '$FAKE_LOG' && grep -q '^added wg-test (2) wireguard iface=wg-test-2 ' '$FAKE_LOG'"
$TI move 600 300 sleep 200 click left sleep 500 >>"$D/ti.log" 2>&1
if command -v wlr-randr >/dev/null; then
    wlr-randr --output HEADLESS-1 --custom-mode 1024x600
    sleep 1.5
    read -r x w < <(place)
    "$REL/jantar-testinput" extent 1024 600 move $((x + w / 2)) 585 sleep 200 click left sleep 900 >>"$D/ti.log" 2>&1
    read -r _ low _ < <(grep -o 'wifi popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | sed -n 2p | sed 's/^/y /')
    read -r tall < <(grep -o 'wifi popup placed at .*' "$LOG" | tail -1 | grep -oE -- '-?[0-9]+' | sed -n 4p)
    check "on a low screen the popup is lower and fits (top $low, height $tall)" "[[ $tall -lt 560 && $((600 - PH + low)) -ge 0 ]]"
    shot "$D/vpn-low.png"
fi
check "no panics" "! grep -q panicked '$LOG'"
pass finished
