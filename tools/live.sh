#!/usr/bin/env bash
# The Jantar live image (ISO for CD and USB, BIOS and UEFI): Debian 13 with Jantar from the
# signed apt repository, Firefox from Mozilla's, and the Calamares installer. The
# configuration is dist/live (live-build); it is built in a privileged debian:trixie
# container, so the host needs only docker. Downloaded packages stay in the docker volume
# jantar-live-cache between builds.
#
#   tools/live.sh build [--channel stable|nightly] [--out DIR] [--site DIR] [--plugins DIR]
#                                 --site: Jantar from a site made by tools/repo.sh, not yet
#                                 published (serve DIR on port 8123 of this computer while
#                                 the image is used: in QEMU it is http://10.0.2.2:8123)
#                                 --plugins: the live desktop's plugins from this checkout
#                                 of jantar-plugins, not from the published catalog
#   tools/live.sh test [ISO]      boot it in QEMU (BIOS, then UEFI): screenshots, the
#                                 session's processes and memory, over the serial console;
#                                 then twice from a "USB stick" made as install.html says
#                                 (the ISO, a fourth partition labelled persistence): a
#                                 file written in the first session is there in the second
#   tools/live.sh clean-cache
#
# The ISO and its checksum go to DIR (default target/live):
# jantar-live-VERSION-amd64.iso. The test's report and screenshots go to
# target/live/test; the machine's files to $JANTAR_VM_DIR (default ~/vm/jantar-live).
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
CACHE=jantar-live-cache
IMAGE=debian:trixie

usage() { sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }

VM_DIR=${JANTAR_VM_DIR:-$HOME/vm/jantar-live}
REPORT=$ROOT/target/live/test

log() { echo "$*" | tee -a "$REPORT/report.txt"; }

# One HMP command to the machine's monitor.
monitor() {
    python3 -I - "$VM_DIR/monitor.sock" "$1" <<'PY'
import socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall(sys.argv[2].encode() + b"\n")
time.sleep(1)
s.close()
PY
}

# A screenshot as PNG (QEMU 11 dumps only PPM; converted with the standard library).
shot() {
    local ppm=$VM_DIR/shot.ppm
    rm -f "$ppm"
    monitor "screendump $ppm"
    sleep 1
    python3 -I - "$ppm" "$1" <<'PY' && log "screenshot: $1"
import struct, sys, zlib
data = open(sys.argv[1], "rb").read()
fields, pos = [], 0
while len(fields) < 4:
    while data[pos:pos + 1].isspace():
        pos += 1
    end = pos
    while not data[end:end + 1].isspace():
        end += 1
    fields.append(data[pos:end])
    pos = end
w, h, pos = int(fields[1]), int(fields[2]), pos + 1
rows = b"".join(b"\0" + data[pos + y * w * 3:pos + (y + 1) * w * 3] for y in range(h))
def chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
with open(sys.argv[2], "wb") as out:
    out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
              + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))
PY
}

# Whether the screen shows GRUB's menu: the amber in its background, at the right.
grub_menu_shown() {
    local ppm=$VM_DIR/probe.ppm
    rm -f "$ppm"
    monitor "screendump $ppm"
    sleep 0.5
    [[ -s $ppm ]] || return 1
    python3 -I - "$ppm" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
fields, pos = [], 0
while len(fields) < 4:
    while data[pos:pos + 1].isspace():
        pos += 1
    end = pos
    while not data[end:end + 1].isspace():
        end += 1
    fields.append(data[pos:end])
    pos = end
w, h = int(fields[1]), int(fields[2])
i = pos + 1 + ((h * 6 // 10) * w + w * 8 // 10) * 3
r, g, b = data[i], data[i + 1], data[i + 2]
sys.exit(0 if r > 150 and r > b + 60 else 1)
PY
}

stop_vm() {
    local pid
    [[ -f $VM_DIR/pid ]] || return 0
    pid=$(cat "$VM_DIR/pid")
    kill "$pid" 2>/dev/null || true
    for _ in $(seq 20); do kill -0 "$pid" 2>/dev/null || break; sleep 1; done
    rm -f "$VM_DIR/pid" "$VM_DIR/monitor.sock" "$VM_DIR/serial.sock"
}

# Boot the ISO in a fresh machine with an empty disk. "bios": the image's kernel and boot
# line, started directly so that a serial console can be added; "uefi": OVMF and the
# image's own GRUB, untouched; "persistence": as "bios", but with no CD: the only disk
# is the stick $VM_DIR/stick.img (kept between boots), with the boot option "persistence".
boot_vm() {
    local mode=$1 iso=$2 line
    local drives=(-drive "file=$iso,media=cdrom,readonly=on" -drive "file=$VM_DIR/disk.qcow2,if=virtio")
    stop_vm
    rm -f "$VM_DIR/disk.qcow2" "$VM_DIR/serial.log"
    qemu-img create -q -f qcow2 "$VM_DIR/disk.qcow2" 20G
    [[ $mode != persistence ]] || drives=(-drive "file=$VM_DIR/stick.img,format=raw,if=virtio")
    local args=(-enable-kvm -cpu host -smp 2 -m 4096 -name jantar-live "${drives[@]}"
        -device virtio-vga,xres=1280,yres=800 -display none
        -netdev user,id=n0 -device virtio-net-pci,netdev=n0
        -monitor "unix:$VM_DIR/monitor.sock,server,nowait"
        -pidfile "$VM_DIR/pid" -daemonize)
    if [[ $mode != uefi ]]; then
        # The first menu entry: its kernel, initrd and command line (without findiso=,
        # GRUB's variable, which is empty without GRUB).
        local cfg kernel initrd
        cfg=$(isoinfo -R -i "$iso" -x /boot/grub/grub.cfg)
        kernel=$(awk '$1 == "linux" {print $2; exit}' <<<"$cfg")
        initrd=$(awk '$1 == "initrd" {print $2; exit}' <<<"$cfg")
        line=$(awk '$1 == "linux" {$1 = $2 = ""; print; exit}' <<<"$cfg" | sed 's/^ *//; s/ findiso=[^ ]*//')
        [[ $mode != persistence ]] || line+=" persistence"
        isoinfo -R -i "$iso" -x "$kernel" >"$VM_DIR/vmlinuz"
        isoinfo -R -i "$iso" -x "$initrd" >"$VM_DIR/initrd.img"
        args+=(-kernel "$VM_DIR/vmlinuz" -initrd "$VM_DIR/initrd.img"
            -append "$line console=tty0 console=ttyS0,115200"
            -chardev "socket,id=s0,path=$VM_DIR/serial.sock,server=on,wait=off,logfile=$VM_DIR/serial.log"
            -serial chardev:s0)
    else
        cp /usr/share/OVMF/OVMF_VARS_4M.fd "$VM_DIR/vars.fd"
        args+=(-drive "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd"
            -drive "if=pflash,format=raw,file=$VM_DIR/vars.fd" -serial "file:$VM_DIR/serial.log")
    fi
    qemu-system-x86_64 "${args[@]}"
}

# Log in as the live user on the serial console and print the checks' output; $1: more
# commands to run (one a line).
serial_checks() {
    python3 -I - "$VM_DIR/serial.sock" "${1:-}" <<'PY'
import re, socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.settimeout(1)
buf = b""
def until(marker, timeout):
    global buf
    end = time.time() + timeout
    while time.time() < end:
        try:
            buf += s.recv(65536)
        except socket.timeout:
            pass
        if marker in buf:
            out, buf = buf.split(marker, 1)
            return out.decode(errors="replace")
    raise SystemExit("serial: no %r" % marker)
def send(text):
    s.sendall(text.encode() + b"\r")
send("")
until(b"login:", 60); send("jantar")
until(b"assword:", 20); send("live")
time.sleep(3)
checks = r"""
export LANG=C
echo ==BEG""IN==
uname -r
systemctl is-system-running
systemctl is-active greetd NetworkManager
for p in labwc jantar-shell jantar-term xdg-desktop-portal-wlr lxqt-policykit-agent; do printf '%s ' $p; pgrep -f "^([^ ]*/)?$p( |$)" >/dev/null && echo running || echo MISSING; done
free -m
u=$(id -u jantar); pss=0; for p in $(pgrep -u $u); do v=$(sudo awk '/^Pss:/{print $2}' /proc/$p/smaps_rollup 2>/dev/null); pss=$((pss + ${v:-0})); done; echo "session PSS: $((pss / 1024)) MB"
for p in labwc jantar-shell jantar-term; do pid=$(pgrep -u $u -x $p | head -1); v=$(sudo awk '/^Pss:/{print $2}' /proc/$pid/smaps_rollup 2>/dev/null); echo "  $p: $((${v:-0} / 1024)) MB"; done
echo "shell log warnings: $(grep -ci 'warn\|error' ~/.local/state/jantar/jantar-shell.log 2>/dev/null)"
echo "desktop: $(xdg-user-dir DESKTOP): $(ls "$(xdg-user-dir DESKTOP)" | tr "\n" " ")"
cat /etc/greetd/config.toml
ls /etc/apt/sources.list.d /etc/apt/keyrings /etc/apt/trusted.gpg.d 2>/dev/null; cat /etc/apt/sources.list.d/*.list 2>/dev/null
ls /etc/calamares/branding/jantar; grep ^branding /etc/calamares/settings.conf
firefox --version 2>/dev/null
dpkg-query -W jantar calamares libgl1-mesa-dri firmware-misc-nonfree 2>/dev/null
. /etc/os-release; echo "os-release: $PRETTY_NAME, ID=$ID, ID_LIKE=$ID_LIKE"
ls /var/lib/live/config | tr "\n" " "; echo
head -50 /var/log/live/config.log 2>/dev/null | grep -i jantar
sudo journalctl -b -u greetd -t jantar-greeter --no-pager | grep -i "session\|error" | tail -8
echo "tiles: $(grep -A1 'desktop.tiles' ~/.config/jantar/jantar.toml | grep -o '"[a-z]*"' | tr "\n" " ")plugins: $(jantar-shell plugin list | grep catalog | tr -s " " | cut -d" " -f1-3 | tr "\n" ";")"
echo "live: $(ls /run/live | tr "\n" " ")persistence: $(ls /run/live/persistence 2>/dev/null | tr "\n" " ")"
echo "shell's live note: $(grep -c "live system without persistence" ~/.local/state/jantar/jantar-shell.log 2>/dev/null)"
""" + sys.argv[2] + r"""
echo ==E""ND==
"""
for line in checks.strip().splitlines():
    send(line)
until(b"==BEGIN==\r\n", 30)
# Without the terminal's escape sequences (bracketed paste) that start some lines.
print(re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", until(b"==END==", 120).replace("\r", "")))
PY
}

# A USB stick as install.html makes it: the ISO written to it, then a partition in the
# free space after the image (sfdisk --append), ext4 labelled persistence, holding
# persistence.conf with "/ union". The file system is made in the image at the
# partition's offset, so no loop device (and no root) is needed.
make_stick() {
    local iso=$1 stick=$2 conf=$VM_DIR/persistence start size
    rm -rf "$conf" "$stick"
    mkdir -p "$conf"
    echo "/ union" >"$conf/persistence.conf"
    cp "$iso" "$stick"
    truncate -s 4G "$stick"
    echo ',,L' | sfdisk -q --append "$stick"
    read -r start size < <(sfdisk -d "$stick" | awk -F'[=,]' '/^[^ ]*4 :/ {print $2 + 0, $4 + 0}')
    mkfs.ext4 -q -L persistence -d "$conf" -b 4096 -E offset=$((start * 512)) "$stick" $((size / 8))
    sfdisk -l "$stick" | tail -5 | tee -a "$REPORT/report.txt"
}

live_test() {
    local iso=${1:-} t0
    [[ -n $iso ]] || iso=$(ls -t "$ROOT"/target/live/*.iso 2>/dev/null | head -1)
    [[ -f $iso ]] || { echo "no ISO (tools/live.sh build)" >&2; exit 1; }
    mkdir -p "$VM_DIR" "$REPORT"
    rm -f "${REPORT:?}"/*.png "${REPORT:?}"/report.txt
    trap stop_vm EXIT
    log "ISO: $(basename "$iso") ($(du -h "$iso" | cut -f1))"

    log "== BIOS (the image's kernel, serial console)"
    t0=$SECONDS
    boot_vm bios "$iso"
    for _ in $(seq 120); do grep -q 'login:' "$VM_DIR/serial.log" 2>/dev/null && break; sleep 2; done
    log "login prompt after $((SECONDS - t0)) s"
    sleep 45
    shot "$REPORT/bios-session.png"
    serial_checks | tee -a "$REPORT/report.txt"
    stop_vm

    log "== UEFI (OVMF, the image's GRUB; the Polish entry)"
    boot_vm uefi "$iso"
    # Wait for GRUB's menu (the amber in its background), then pick the second entry: a key
    # stops the countdown, so the menu stays for the screenshot.
    for _ in $(seq 30); do sleep 1; grub_menu_shown && break; done
    monitor "sendkey down"
    sleep 1
    shot "$REPORT/uefi-menu.png"
    monitor "sendkey ret"
    sleep 100
    shot "$REPORT/uefi-session.png"
    stop_vm

    log "== Persistence (a 4 GB stick: the ISO and a partition labelled persistence)"
    make_stick "$iso" "$VM_DIR/stick.img"
    local boot
    for boot in 1 2; do
        boot_vm persistence "$iso"
        for _ in $(seq 120); do grep -q 'login:' "$VM_DIR/serial.log" 2>/dev/null && break; sleep 2; done
        sleep 45
        if [[ $boot == 1 ]]; then
            serial_checks 'echo kept >~/kept.txt; sync; echo "written: $(cat ~/kept.txt)"' \
                | grep -E '^(live:|shell.s live note|written)' | tee -a "$REPORT/report.txt"
        else
            shot "$REPORT/persistence-session.png"
            serial_checks 'echo "after a restart: $(cat ~/kept.txt 2>&1)"' \
                | grep -E '^(live:|shell.s live note|after a restart)' | tee -a "$REPORT/report.txt"
        fi
        stop_vm
    done
    log "report: $REPORT/report.txt"
}

cmd=${1:-}
[[ -n $cmd ]] || usage 1
shift
channel=stable
out=$ROOT/target/live
site=
plugins=
while [[ $# -gt 0 ]]; do
    case $1 in
        --channel) channel=$2; shift 2 ;;
        --out) out=$2; shift 2 ;;
        --site) site=$(cd "$2" && pwd); shift 2 ;;
        --plugins) plugins=$(cd "$2/plugins" && pwd); shift 2 ;;
        -h|--help) usage ;;
        *.iso) iso_arg=$1; shift ;;
        *) echo "unknown argument: $1" >&2; usage 1 ;;
    esac
done
[[ $channel == stable || $channel == nightly ]] || { echo "channel: stable or nightly" >&2; exit 1; }

case $cmd in
    clean-cache) docker volume rm "$CACHE"; exit ;;
    build) ;;
    test) live_test "${iso_arg:-}"; exit ;;
    *) usage 1 ;;
esac

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
[[ $channel == nightly ]] && version="$version-nightly"
mkdir -p "$out"
out=$(cd "$out" && pwd)

work=$(mktemp -d "${TMPDIR:-/tmp}/jantar-live.XXXXXX")
trap 'rm -rf "$work"' EXIT
cp -r "$ROOT/dist/live/." "$work/"
sed -i "s/ stable main/ $channel main/" "$work/config/archives/jantar.list"
sed -i "s/@VERSION@/$version/g" "$work/config/includes.chroot_after_packages/etc/calamares/branding/jantar/branding.desc"
# The sets of programs for the installer's page (branding/jantar/sets.qml).
python3 "$ROOT/tools/sets.py" js >"$work/config/includes.chroot_after_packages/etc/calamares/branding/jantar/sets.js"
cp "$ROOT/dist/icons/jantar.svg" "$ROOT/tools/boot-theme.sh" "$work/"
if [[ -n $plugins ]]; then
    live_plugins=$work/config/includes.chroot_after_packages/usr/share/jantar-live/jantar/plugins
    mkdir -p "$live_plugins"
    for p in weather sensors; do
        cp -r "$plugins/$p" "$live_plugins/"
        sed -n 's/^version *= *\(".*"\).*/version = \1/p' "$plugins/$p/plugin.toml" >"$live_plugins/$p/.catalog"
    done
fi
site_mount=()
if [[ -n $site ]]; then
    sed -i "s|https://spidero.github.io/jantar/|http://10.0.2.2:8123/|" "$work/config/archives/jantar.list"
    cp "$site/jantar.gpg" "$work/config/archives/jantar.key"
    site_mount=(-v "$site:/site:ro")
fi
# Mozilla's signing key (the repository of the regular Firefox).
curl -fsSL https://packages.mozilla.org/apt/repo-signing-key.gpg -o "$work/config/archives/mozilla.key"
gpg --show-keys --with-colons "$work/config/archives/mozilla.key" | grep -q '^fpr:.*35BAA0B33E9EB396F59CA838C0BA5CE6DC6315A3:' \
    || { echo "Mozilla's key has an unexpected fingerprint" >&2; exit 1; }

iso=jantar-live-$version-amd64.iso
echo "building $iso ($channel) in $IMAGE"
# A sane open-files limit: with docker's default of two billion, apt closes every possible
# descriptor after each fork, and a build that took minutes hangs for hours in apt-get.
docker run --rm --privileged --ulimit nofile=65536:65536 \
    -v "$work:/src:ro" -v "$out:/out" -v "$CACHE:/cache" "${site_mount[@]}" \
    -e JANTAR_VERSION="$version" -e ISO="$iso" -e HOST_UID="$(id -u)" \
    "$IMAGE" bash -euo pipefail -c '
        apt-get update -qq
        DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
            live-build apt-utils ca-certificates librsvg2-bin fonts-dejavu-core \
            fonts-noto-core fontconfig grub-common >/dev/null
        if [ -d /site ]; then
            # The address that QEMU gives to its host, served here while building.
            apt-get install -y -qq --no-install-recommends iproute2 python3 >/dev/null
            ip addr add 10.0.2.2/32 dev lo
            python3 -m http.server -d /site 8123 >/dev/null 2>&1 &
        fi
        mkdir /build && cp -r /src/. /build/ && cd /build
        # The installer'"'"'s pictures: PNG from the SVG sources (Calamares loads PNG everywhere).
        brand=config/includes.chroot_after_packages/etc/calamares/branding/jantar
        rsvg-convert -w 256 -h 256 "$brand/jantar.svg" -o "$brand/jantar.png"
        rsvg-convert -w 600 -h 300 "$brand/welcome.svg" -o "$brand/welcome.png"
        rm "$brand/jantar.svg" "$brand/welcome.svg"
        # The boot menu: its pictures and fonts.
        ./boot-theme.sh config/bootloaders/grub-pc/live-theme jantar.svg
        rm boot-theme.sh jantar.svg
        mkdir -p /cache/lb && ln -s /cache/lb cache
        lb config
        lb build
        built=$(ls *.hybrid.iso | head -1)
        # Made again with the ISO file system as partition 1 and the EFI image appended
        # as partition 2 (as Ubuntu lays out its images). live-build mounts the medium
        # from the whole disk otherwise, and the kernel then refuses to mount any of the
        # disk'"'"'s partitions: the persistence partition on the same stick is never used.
        apt-get install -y -qq --no-install-recommends xorriso >/dev/null
        rm -f binary/boot.catalog
        xorriso -as mkisofs -R -r -J -joliet-long -l -cache-inodes -iso-level 3 \
            -V "$(xorriso -indev "$built" -pvd_info 2>/dev/null | sed -n "s/^Volume Id *: //p")" \
            --grub2-mbr --interval:local_fs:0s-15s:zero_mbrpt,zero_gpt:"$built" \
            -partition_offset 16 --mbr-force-bootable \
            -append_partition 2 0xef binary/boot/grub/efi.img -appended_part_as_gpt \
            -iso_mbr_part_type a2a0d0ebe5b9334487c068b6b72699c7 \
            -c boot.catalog -b boot/grub/grub_eltorito -no-emul-boot -boot-load-size 4 \
            -boot-info-table --grub2-boot-info \
            -eltorito-alt-boot -e --interval:appended_partition_2::: -no-emul-boot \
            -quiet -o "/out/$ISO" binary
        (cd /out && sha256sum "$ISO" >"$ISO.sha256")
        chown "$HOST_UID" "/out/$ISO" "/out/$ISO.sha256"
        cp chroot.packages.live "/out/$ISO.packages" 2>/dev/null && chown "$HOST_UID" "/out/$ISO.packages" || true
    '
ls -lh "$out/$iso"
