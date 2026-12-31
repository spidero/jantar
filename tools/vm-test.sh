#!/usr/bin/env bash
# Release tests on a clean system: a Debian 13 virtual machine with the SDDM login manager.
# Every test starts from a fresh overlay on the untouched base image, installs Jantar the way
# the website says, reboots into the Jantar session (SDDM logs the user in) and checks it.
#
#   tools/vm-test.sh base                 build the base image (once; again to start over)
#   tools/vm-test.sh test [CHANNEL|DEB]   full test: stable (default), nightly, or a local .deb
#                         [--keep]        keep the machine running afterwards (ssh, shot, stop)
#   tools/vm-test.sh start | stop | ssh [CMD] | shot FILE.png
#
# With --arch first: an Arch Linux machine (its own files and port). `test` (stable) or
# `test nightly`: from our pacman repository, as the website says; `test source`: built
# there by makepkg from dist/arch/PKGBUILD and the release's source (as the AUR will);
# `test local`: the same from this checkout's HEAD. JANTAR_SITE replaces the website's
# address (e.g. http://10.0.2.2:8000, a site from tools/repo.sh served on this computer).
#
# With --fedora first: the newest Fedora, SELinux on; `test` (stable) or `test nightly`, from
# our dnf repository, as the website says.
#
# Needs qemu-system-x86_64 with KVM, qemu-img, genisoimage, ssh. Files in $JANTAR_VM_DIR
# (default ~/vm/jantar-clean, ~/vm/jantar-arch, ~/vm/jantar-fedora): the cloud image,
# base.qcow2 (read only after `base`), run.qcow2 (the overlay of the current test), an SSH key
# used only for this machine. Results: target/vm-test/ (target/vm-test-arch/,
# target/vm-test-fedora/): report.txt, screenshots and new-packages.txt (what the install
# brought, the largest first, on Debian with what asked for it).
#
# The machine: 2 cores, 4 GB, virtio-vga without 3D (a weak computer), 1280x800, SSH on
# localhost:2299, user `test` with password `test` (needed by the lock screen; the machine
# is reachable only from this computer). The Arch one: 6 cores and 6 GB for the Rust build,
# SSH on localhost:2297. Fedora's SSH is on localhost:2296.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DISTRO=debian
if [[ ${1:-} == --arch || ${1:-} == --fedora ]]; then
    DISTRO=${1#--}
    shift
fi
SITE=${JANTAR_SITE:-https://spidero.github.io/jantar}
if [[ $DISTRO == arch ]]; then
    DIR=${JANTAR_VM_DIR:-$HOME/vm/jantar-arch}
    IMAGE_URL=https://geo.mirror.pkgbuild.com/images/latest
    IMAGE=Arch-Linux-x86_64-cloudimg.qcow2
    PORT=2297
    # Building from source (test source) links several programs at once: 6 GB were too few.
    CPUS=6 MEM=10240 DISK=32G
    OUT=$ROOT/target/vm-test-arch
elif [[ $DISTRO == fedora ]]; then
    DIR=${JANTAR_VM_DIR:-$HOME/vm/jantar-fedora}
    IMAGE_URL=https://dl.fedoraproject.org/pub/fedora/linux/releases   # the release: build_base
    IMAGE=fedora-cloud.qcow2
    PORT=2296
    CPUS=2 MEM=4096 DISK=16G
    OUT=$ROOT/target/vm-test-fedora
else
    DIR=${JANTAR_VM_DIR:-$HOME/vm/jantar-clean}
    IMAGE_URL=https://cloud.debian.org/images/cloud/trixie/latest
    # The generic image, not genericcloud: the cloud kernel has no graphics drivers (no
    # /dev/dri, so logind gives seat0 no graphics and SDDM waits for it forever).
    IMAGE=debian-13-generic-amd64.qcow2
    PORT=2299
    CPUS=2 MEM=4096 DISK=16G
    OUT=$ROOT/target/vm-test
fi
KEY=$DIR/id_ed25519
MONITOR=$DIR/monitor.sock
PIDFILE=$DIR/qemu.pid

log() { printf '%s %s\n' "$(date +%T)" "$*" >&2; }
die() { log "error: $*"; exit 1; }

vssh() {
    ssh -q -i "$KEY" -p "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o ConnectTimeout=5 -o BatchMode=yes test@localhost "$@"
}

running() { [[ -f $PIDFILE ]] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; }

# Boot DISK (the overlay, or the base while building it) with optional extra arguments.
boot() {
    local disk=$1
    shift
    running && die "the machine is already running (tools/vm-test.sh stop)"
    rm -f "$MONITOR"
    qemu-system-x86_64 -enable-kvm -cpu host -smp "$CPUS" -m "$MEM" -name "jantar-$DISTRO" \
        -drive "file=$disk,if=virtio" \
        -device virtio-vga,xres=1280,yres=800 -display none \
        -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$PORT-:22" -device virtio-net-pci,netdev=n0 \
        -monitor "unix:$MONITOR,server,nowait" -serial "file:$DIR/serial.log" \
        -pidfile "$PIDFILE" -daemonize "$@"
}

wait_ssh() {
    for _ in $(seq 120); do
        vssh true 2>/dev/null && return
        sleep 2
    done
    die "no SSH after 4 minutes (see $DIR/serial.log)"
}

monitor() { python3 -I - "$MONITOR" "$1" <<'PY'
import socket, sys, time
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall(sys.argv[2].encode() + b"\n")
time.sleep(1)
s.close()
PY
}

stop() {
    running || return 0
    vssh sudo poweroff 2>/dev/null || true
    for _ in $(seq 30); do running || break; sleep 1; done
    running && kill "$(cat "$PIDFILE")"
    rm -f "$PIDFILE" "$MONITOR"
}

shot() {
    # HMP in QEMU 11 rejects "screendump -f png", so dump PPM and convert it with the standard library
    local file=$1 ppm
    ppm=$(mktemp "$DIR/shot.XXXXXX.ppm")
    monitor "screendump $ppm"
    sleep 1
    python3 -I - "$ppm" "$file" <<'PY' || log "screenshot failed: $file"
import struct, sys, zlib
data = open(sys.argv[1], "rb").read()
fields, pos = [], 0
while len(fields) < 4:
    while data[pos:pos + 1].isspace():
        pos += 1
    if data[pos:pos + 1] == b"#":
        pos = data.index(b"\n", pos)
        continue
    end = pos
    while not data[end:end + 1].isspace():
        end += 1
    fields.append(data[pos:end])
    pos = end
if fields[0] != b"P6" or fields[3] != b"255":
    sys.exit("not an 8-bit PPM")
w, h, pos = int(fields[1]), int(fields[2]), pos + 1
rows = b"".join(b"\0" + data[pos + y * w * 3:pos + (y + 1) * w * 3] for y in range(h))
def chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
with open(sys.argv[2], "wb") as out:
    out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
              + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))
PY
    rm -f "$ppm"
    log "screenshot: $file"
}

# The downloaded image against the distribution's checksums.
checksum() {
    local sums
    if [[ $DISTRO == arch ]]; then
        (cd "$DIR" && curl -fsSL "$IMAGE_URL/$IMAGE.SHA256" | sha256sum -c - >/dev/null 2>&1)
    elif [[ $DISTRO == fedora ]]; then
        sums=$(curl -fsSL "$IMAGE_URL/" | grep -oE 'Fedora-Cloud-[^"<>]*CHECKSUM' | head -n 1)
        (cd "$DIR" && curl -fsSL "$IMAGE_URL/$sums" | grep "^SHA256 ($IMAGE)" | sha256sum -c - >/dev/null 2>&1)
    else
        (cd "$DIR" && curl -fsSL "$IMAGE_URL/SHA512SUMS" | grep " $IMAGE\$" | sha512sum -c - >/dev/null 2>&1)
    fi
}

build_base() {
    mkdir -p "$DIR"
    stop
    if [[ $DISTRO == fedora ]]; then
        # The newest release; its image's name holds the version and the build.
        local release name
        release=$(curl -fsSL "$IMAGE_URL/" | grep -oE 'href="[0-9]+/' | tr -dc '0-9\n' | sort -n | tail -n 1)
        IMAGE_URL+=/$release/Cloud/x86_64/images
        name=$(curl -fsSL "$IMAGE_URL/" | grep -oE 'Fedora-Cloud-Base-Generic-[^"<>]*\.qcow2' | head -n 1)
        [[ -n $name ]] || die "no cloud image in $IMAGE_URL"
        IMAGE=$name
    fi
    # An image downloaded before may be older than the one the checksums are for now: again.
    [[ ! -f $DIR/$IMAGE ]] || checksum || { log "the downloaded $IMAGE is not the newest"; rm -f "$DIR/$IMAGE"; }
    if [[ ! -f $DIR/$IMAGE ]]; then
        log "downloading $IMAGE"
        curl -fsSLo "$DIR/$IMAGE" "$IMAGE_URL/$IMAGE"
        checksum || die "checksum of $IMAGE does not match"
    fi
    [[ -f $KEY ]] || ssh-keygen -q -t ed25519 -N '' -C jantar-vm-test -f "$KEY"
    rm -f "$DIR/base.qcow2" "$DIR/run.qcow2"
    qemu-img convert -O qcow2 "$DIR/$IMAGE" "$DIR/base.qcow2"
    qemu-img resize -q "$DIR/base.qcow2" "$DISK"

    # cloud-init: the user, the key, SDDM with automatic login into the Jantar session
    # (jantar.desktop comes with the package; until then SDDM shows its login screen).
    local seed=$DIR/seed
    rm -rf "$seed" && mkdir -p "$seed"
    printf 'instance-id: jantar-clean\nlocal-hostname: jantar-clean\n' >"$seed/meta-data"
    # Arch: the admin group is wheel, services are not enabled on install, makepkg needs
    # base-devel and cargo (Rust from the distribution, as an AUR helper would use).
    # Debian: with a small theme named, sddm does not bring its recommended one, which needs
    # the whole of Plasma (and KDE Connect, which then starts in every session).
    local group=sudo packages="sddm, sddm-theme-maldives, curl, ca-certificates" enable=""
    if [[ $DISTRO == arch ]]; then
        group=wheel packages="sddm, sudo, base-devel, git, rust"
        enable="  - [systemctl, enable, sddm]"
    elif [[ $DISTRO == fedora ]]; then
        # kernel-modules: the cloud image has only the core ones.
        group=wheel packages="sddm, sddm-wayland-generic, kernel-modules"
        enable="  - [systemctl, enable, sddm]"
    fi
    cat >"$seed/user-data" <<EOF
#cloud-config
users:
  - name: test
    gecos: Test
    shell: /bin/bash
    groups: [$group, video, audio, input]
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    plain_text_passwd: test
    ssh_authorized_keys: ["$(cat "$KEY.pub")"]
package_update: true
packages: [$packages]
write_files:
  - path: /etc/sddm.conf.d/autologin.conf
    content: |
      [Autologin]
      User=test
      Session=jantar
runcmd:
  - [systemctl, set-default, graphical.target]
$enable
  - [cloud-init, clean, --logs]
power_state:
  mode: poweroff
  timeout: 1800
EOF
    genisoimage -quiet -output "$DIR/seed.iso" -volid cidata -joliet -rock "$seed/user-data" "$seed/meta-data"
    log "first boot: installing SDDM (several minutes)"
    boot "$DIR/base.qcow2" -drive "file=$DIR/seed.iso,media=cdrom,readonly=on"
    while running; do sleep 5; done
    rm -f "$PIDFILE"
    chmod a-w "$DIR/base.qcow2"
    log "base image ready: $DIR/base.qcow2"
}

# The checks, run in the machine after the reboot into the session.
CHECKS=$(cat <<'EOF'
set -u
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; }
check() { local what=$1; shift; if "$@" >/dev/null 2>&1; then pass "$what"; else fail "$what"; fi; }
export XDG_RUNTIME_DIR=/run/user/$(id -u)
sock=""
for _ in $(seq 90); do
    sock=$(ls "$XDG_RUNTIME_DIR"/jantar.wayland-*.sock 2>/dev/null | head -n 1)
    [ -n "$sock" ] && break
    sleep 1
done
[ -n "$sock" ] && pass "session started (SDDM autologin, $sock)" || { fail "no jantar-shell socket"; exit 0; }
WAYLAND_DISPLAY=$(basename "$sock" .sock); WAYLAND_DISPLAY=${WAYLAND_DISPLAY#jantar.}
export WAYLAND_DISPLAY
sleep 5
check "labwc runs" pgrep -x labwc
check "jantar-shell runs" pgrep -x jantar-shell
echo "INFO version: $(jantar-shell msg version 2>&1)"
check "jantar-term started minimized" pgrep -x jantar-term
if command -v dpkg >/dev/null; then
    check "xdg-desktop-portal-wlr installed (Recommends)" dpkg -s xdg-desktop-portal-wlr
fi
check "portal config for the session" test -f /usr/share/xdg-desktop-portal/jantar-portals.conf
if command -v getenforce >/dev/null; then
    echo "INFO SELinux: $(getenforce)"
    # -o cat: without the host name, which has "jantar" in it too.
    denied=$(sudo journalctl -b -o cat --no-pager 2>/dev/null | grep 'avc:  denied' | grep -c jantar)
    [ "$denied" = 0 ] && pass "SELinux denied Jantar nothing" || fail "SELinux denials for Jantar: $denied"
fi
check "PAM file for the lock" test -f /etc/pam.d/jantar-lock
log=$HOME/.local/state/jantar/jantar-shell.log
if grep -E 'ERROR|WARN' "$log" >/dev/null 2>&1; then
    fail "jantar-shell log has warnings:"; grep -E 'ERROR|WARN' "$log" | sed 's/^/    /' | head -20
else
    pass "jantar-shell log clean"
fi
pss=0
for p in $(pgrep -u "$(id -u)"); do
    v=$(awk '/^Pss:/{print $2}' "/proc/$p/smaps_rollup" 2>/dev/null)
    pss=$((pss + ${v:-0}))
done
echo "INFO memory of the user's processes: $((pss / 1024)) MB PSS"
echo "INFO other programs in the session, 3 MB or more:"
for p in $(pgrep -u "$(id -u)"); do
    v=$(awk '/^Pss:/{print $2}' "/proc/$p/smaps_rollup" 2>/dev/null)
    [ "${v:-0}" -ge 3072 ] && echo "INFO   $((v / 1024)) MB $(tr '\0' ' ' <"/proc/$p/cmdline" | cut -c1-80)"
done | grep -vE ' (labwc|jantar-shell|/usr/bin/jantar-term) ' | sort -k2 -rn
for p in labwc jantar-shell jantar-term; do
    pid=$(pgrep -u "$(id -u)" -x "$p" | head -n 1)
    v=$(awk '/^Pss:/{print $2}' "/proc/$pid/smaps_rollup" 2>/dev/null)
    [ -n "$v" ] && echo "INFO   $p: $((v / 1024)) MB PSS"
done
EOF
)

# The installed packages, run in the machine: name, size in kB, sorted by name.
PACKAGES=$(cat <<'EOF'
export LC_ALL=C
if command -v dpkg-query >/dev/null; then
    dpkg-query -W -f '${db:Status-Abbrev}\t${Package}\t${Installed-Size}\n' | awk -F'\t' '$1 ~ /^ii/ {print $2 "\t" $3}'
elif command -v pacman >/dev/null; then
    pacman -Qi | awk -F' : ' '/^Name/ {n = $2} /^Installed Size/ {split($2, s, " ")
        k = s[1] * (s[2] == "GiB" ? 1048576 : s[2] == "MiB" ? 1024 : s[2] == "KiB" ? 1 : 0); printf "%s\t%d\n", n, k}'
else
    rpm -qa --qf '%{NAME}\t%{SIZE}\n' | awk -F'\t' '{printf "%s\t%d\n", $1, $2 / 1024}'
fi | sort -u -t "$(printf '\t')" -k1,1
EOF
)
# For each package named on the input, the installed ones that ask for it (Debian only).
PULLED_BY=$(cat <<'EOF'
dpkg-query -W -f '${Package}\t${Pre-Depends}, ${Depends}\t${Recommends}\n' | awk -F'\t' '
    { for (f = 2; f <= 3; f++) { n = split($f, d, /[,|]/)
        for (i = 1; i <= n; i++) { gsub(/^ +| *\(.*| +$|:.*/, "", d[i])
            if (d[i] != "") print d[i] "\t" $1 (f == 3 ? " (recommends)" : "") } } }' | sort -u
EOF
)
# Parts of other desktops: neither the clean system nor Jantar may bring them.
FOREIGN='^(plasma-|kdeconnect|kde-cli|kwin|powerdevil|gnome-shell|gnome-session|gnome-software|mutter|xfce4-|xfdesktop|cinnamon|mate-panel|mate-session|lxqt-panel|lxqt-session|budgie-)'

# What came with Jantar: new-packages.txt (kB, name, pulled in by), a summary in the report.
packages_report() {
    local before=$OUT/packages-before.txt after=$OUT/packages-after.txt new=$OUT/new-packages.txt found
    found=$(cut -f1 "$before" | grep -E "$FOREIGN" | paste -sd' ' || true)
    if [[ -n $found ]]; then echo "FAIL the clean system has parts of another desktop: $found"
    else echo "PASS the clean system has no other desktop ($(wc -l <"$before") packages)"; fi
    : >"$OUT/pulled-by.txt"
    [[ $DISTRO != debian ]] || vssh "$PULLED_BY" >"$OUT/pulled-by.txt"
    join -t $'\t' -v 2 <(cut -f1 "$before" | sort) <(sort -t $'\t' -k1,1 "$after") |
        awk -F'\t' 'NR == FNR { by[$1] = by[$1] (by[$1] ? ", " : "") $2; next } { print $2 "\t" $1 "\t" by[$1] }' \
            "$OUT/pulled-by.txt" - | sort -rn >"$new"
    found=$(cut -f2 "$new" | grep -E "$FOREIGN" | paste -sd' ' || true)
    if [[ -n $found ]]; then echo "FAIL Jantar brought parts of another desktop: $found"
    else echo "PASS Jantar brought no other desktop"; fi
    awk -F'\t' '{ s += $1 } END { printf "INFO new packages: %d, %d MB; the largest:\n", NR, s / 1024 }' "$new"
    head -n 12 "$new" | awk -F'\t' '{ printf "INFO   %4d MB %s%s\n", $1 / 1024, $2, $3 ? " <- " substr($3, 1, 90) : "" }'
}

run_test() {
    local what=stable keep=0
    for arg in "$@"; do
        case "$arg" in
            --keep) keep=1 ;;
            *) what=$arg ;;
        esac
    done
    [[ -f $DIR/base.qcow2 ]] || die "no base image: tools/vm-test.sh base"
    stop
    mkdir -p "$OUT"
    rm -f "$OUT"/*.png
    local report=$OUT/report.txt
    rm -f "$DIR/run.qcow2"
    qemu-img create -q -f qcow2 -F qcow2 -b "$DIR/base.qcow2" "$DIR/run.qcow2"
    boot "$DIR/run.qcow2"
    wait_ssh
    {
        echo "Jantar on a clean $DISTRO system ($what), $(date '+%F %T')"
        vssh 'echo "INFO system: $(. /etc/os-release; echo $PRETTY_NAME), labwc $(dpkg-query -W -f "\${Version}" labwc 2>/dev/null || pacman -Q labwc 2>/dev/null || { rpm -q --quiet labwc && rpm -q labwc; } 2>/dev/null || echo "not installed")"'
    } >"$report"
    shot "$OUT/1-login-screen.png"
    vssh "$PACKAGES" >"$OUT/packages-before.txt"

    log "installing Jantar ($what)"
    local install version="dpkg-query -W -f '\${Version}' jantar"
    if [[ $DISTRO == arch ]]; then
        version="pacman -Q jantar"
    elif [[ $DISTRO == fedora ]]; then
        version="rpm -q jantar"
    fi
    if [[ $DISTRO == fedora ]]; then
        [[ $what == stable || $what == nightly ]] || die "on Fedora: test [stable|nightly]"
        # The commands from the website (site/install.html); -y takes the repository's key.
        install="sudo dnf config-manager addrepo --from-repofile=$SITE/rpm/jantar-$what.repo &&
            sudo dnf install -y jantar"
    elif [[ $DISTRO == arch && ( $what == stable || $what == nightly ) ]]; then
        # The commands from the website (site/install.html); the fingerprint there is fixed,
        # here it is the served key's (JANTAR_SITE may hold a test key).
        install="curl -fsSLo /tmp/jantar.asc $SITE/jantar.asc &&
            sudo pacman-key --add /tmp/jantar.asc &&
            sudo pacman-key --lsign-key \$(gpg --show-keys --with-colons /tmp/jantar.asc | sed -n 's/^fpr:*\([0-9A-F]*\):.*/\1/p' | head -n 1) &&
            printf '\n[jantar]\nServer = %s\n' '$SITE/arch/$what/\$arch' | sudo tee -a /etc/pacman.conf &&
            sudo pacman -Syu --noconfirm jantar"
    elif [[ $DISTRO == arch ]]; then
        # makepkg as the user, as from the AUR; `local`: this checkout's HEAD as the source
        # tarball (its checksum then differs from the release's).
        local pkgver skip=""
        pkgver=$(sed -n 's/^pkgver=//p' "$ROOT/dist/arch/PKGBUILD")
        vssh 'rm -rf ~/jantar-pkg && mkdir ~/jantar-pkg'
        scp -q -i "$KEY" -P "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
            "$ROOT/dist/arch/PKGBUILD" test@localhost:jantar-pkg/PKGBUILD
        if [[ $what == local ]]; then
            git -C "$ROOT" archive --format=tar.gz --prefix="jantar-$pkgver/" HEAD |
                vssh "cat > ~/jantar-pkg/jantar-$pkgver.tar.gz"
            skip=--skipchecksums
        elif [[ $what != source ]]; then
            die "on Arch: test [stable|nightly|source|local]"
        fi
        install="cd ~/jantar-pkg && sudo pacman -Syu --noconfirm -q &&
            makepkg -s --noconfirm $skip &&
            sudo pacman -U --noconfirm jantar-[0-9]*.pkg.tar.zst jantar-amber-*.pkg.tar.zst &&
            makepkg --printsrcinfo > .SRCINFO"
    elif [[ $what == stable || $what == nightly ]]; then
        # The commands from the website (site/install.html); the wait: unattended-upgrades may
        # hold dpkg after the boot (apt waits by itself, apt-get does not).
        install="sudo curl -fsSLo /usr/share/keyrings/jantar.gpg $SITE/jantar.gpg &&
            sudo curl -fsSLo /etc/apt/sources.list.d/jantar.sources $SITE/apt/jantar-$what.sources &&
            sudo apt-get update -q && sudo DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=600 install -y -q jantar"
    else
        [[ -f $what ]] || die "no such package: $what"
        # jantar depends on jantar-amber of the same version: built next to it.
        local amber
        amber=$(dirname "$what")/$(basename "$what" | sed 's/^jantar_/jantar-amber_/')
        [[ -f $amber ]] || die "no $amber next to $what"
        scp -q -i "$KEY" -P "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
            "$what" test@localhost:/tmp/jantar.deb
        scp -q -i "$KEY" -P "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
            "$amber" test@localhost:/tmp/jantar-amber.deb
        install="sudo apt-get update -q && sudo DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=600 install -y -q /tmp/jantar.deb /tmp/jantar-amber.deb"
    fi
    if vssh "$install" >"$OUT/install.log" 2>&1; then
        echo "PASS install ($(vssh "$version"))" >>"$report"
        if [[ $DISTRO == arch ]]; then
            grep -i '^warning:\|^error:' "$OUT/install.log" | sed 's/^/    pacman: /' >>"$report" || true
        elif [[ $DISTRO == fedora ]]; then
            grep -iE '^(warning|error|failed)' "$OUT/install.log" | sed 's/^/    dnf: /' >>"$report" || true
        else
            grep -i 'notice\|warning\|W:' "$OUT/install.log" | sed 's/^/    apt: /' >>"$report" || true
        fi
        vssh "$PACKAGES" >"$OUT/packages-after.txt"
        packages_report >>"$report"
    else
        echo "FAIL install (see install.log)" >>"$report"
    fi

    log "rebooting into the session"
    vssh sudo reboot 2>/dev/null || true
    sleep 10
    wait_ssh
    vssh "$CHECKS" >>"$report" 2>&1 || echo "FAIL checks did not run" >>"$report"
    shot "$OUT/2-session.png"

    log "lock screen"
    vssh 'XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=$(basename $(ls /run/user/$(id -u)/jantar.wayland-*.sock) .sock | sed s/^jantar.//) jantar-shell msg lock' \
        >/dev/null 2>&1 || true
    sleep 3
    local locked=0
    if vssh pgrep -x jantar-lock >/dev/null; then locked=1; echo "PASS lock screen runs" >>"$report"; else echo "FAIL lock screen" >>"$report"; fi
    shot "$OUT/3-lock.png"
    # Unlock: type the password on the machine's keyboard.
    monitor "sendkey t"; monitor "sendkey e"; monitor "sendkey s"; monitor "sendkey t"; monitor "sendkey ret"
    sleep 3
    if [[ $locked -eq 0 ]] || vssh pgrep -x jantar-lock >/dev/null; then echo "FAIL unlock with the password" >>"$report"; else echo "PASS unlock with the password (PAM)" >>"$report"; fi
    shot "$OUT/4-unlocked.png"

    cat "$report"
    if [[ $keep -eq 0 ]]; then
        stop
        rm -f "$DIR/run.qcow2"
    else
        log "the machine keeps running: tools/vm-test.sh ssh | shot FILE | stop"
    fi
    ! grep -q '^FAIL' "$report"
}

case ${1:-} in
    base) build_base ;;
    test) shift; run_test "$@" ;;
    start)
        [[ -f $DIR/run.qcow2 ]] || qemu-img create -q -f qcow2 -F qcow2 -b "$DIR/base.qcow2" "$DIR/run.qcow2"
        boot "$DIR/run.qcow2" && wait_ssh && log "running: tools/vm-test.sh ssh" ;;
    stop) stop ;;
    ssh) shift; vssh "$@" ;;
    shot) shot "${2:?file}" ;;
    *) sed -n '2,21p' "$0"; exit 2 ;;
esac
