#!/usr/bin/env bash
# Build Jantar packages (.deb and .rpm) from the files in dist/layout.txt (jantar) and
# dist/layout-amber.txt (jantar-amber, the file manager) and dist/layout-remote.txt
# (jantar-remote, the remote desktop plugin), installed under /usr. On amd64 also the .deb of
# the sets of programs, for every architecture: jantar-metapackage-installer and the
# (empty) jantar-metapackage-ID.
#
#   tools/package.sh [--channel stable|nightly] [--no-build] [--out DIR] [--deb-only|--rpm-only]
#   tools/package.sh [--channel stable|nightly] --version    only print the version
#
# stable:  version from Cargo.toml (a release tag must match it).
# nightly: <next version>~nightly.<commit date>.<commit>, so the next stable release replaces
#          it (the "~" sorts first in dpkg and rpm); the next version is the Cargo.toml version,
#          or its next patch release once that version is tagged.
# Needs dpkg-deb for .deb and rpmbuild for .rpm (apt install rpm). Binaries are built on the
# machine running this: its architecture is the packages' (amd64 or arm64), its glibc decides
# the oldest system they run on.
# Prints the paths of the built packages.
set -euo pipefail

command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CHANNEL=stable
BUILD=1
OUT=$ROOT/target/packages
DEB=1
RPM=1
PRINT_VERSION=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --channel) CHANNEL=$2; shift ;;
        --no-build) BUILD=0 ;;
        --out) OUT=$2; shift ;;
        --deb-only) RPM=0 ;;
        --rpm-only) DEB=0 ;;
        --version) PRINT_VERSION=1 ;;
        -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done
[[ $CHANNEL == stable || $CHANNEL == nightly ]] || { echo "channel: stable or nightly" >&2; exit 2; }

base=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml")
[[ -n $base ]] || { echo "no version in Cargo.toml" >&2; exit 1; }
if [[ $CHANNEL == stable ]]; then
    VERSION=$base
else
    if git -C "$ROOT" rev-parse -q --verify "refs/tags/v$base" >/dev/null; then
        IFS=. read -r major minor patch <<<"$base"
        base=$major.$minor.$((patch + 1))
    fi
    stamp=$(TZ=UTC git -C "$ROOT" log -1 --date=format-local:%Y%m%d%H%M --format=%cd)
    VERSION=$base~nightly.$stamp.$(git -C "$ROOT" rev-parse --short=7 HEAD)
fi
# --version: only print it (tools/arch-package.sh builds with the same version).
if [[ $PRINT_VERSION -eq 1 ]]; then
    echo "$VERSION"
    exit 0
fi

if [[ $BUILD -eq 1 ]]; then
    cargo build --release --locked --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-settings -p jantar-term -p jantar-lock -p jantar-amber -p jantar-remote
fi

# Package architecture names of what cargo builds (the toolchain's host, not the kernel's:
# a 64-bit kernel may run a 32-bit userland).
host=$(rustc -vV | sed -n 's/^host: //p')
case $host in
    x86_64-*) DEB_ARCH=amd64 RPM_ARCH=x86_64 ;;
    aarch64-*) DEB_ARCH=arm64 RPM_ARCH=aarch64 ;;
    *) echo "unsupported architecture: $host" >&2; exit 1 ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# stage_layout LAYOUT DIR: install the files a layout lists into DIR (under /usr).
stage_layout() {
    grep -v '^\s*\(#\|$\)' "$1" | while read -r mode from to; do
        [[ -e $ROOT/$from ]] || { echo "missing $ROOT/$from" >&2; exit 1; }
        [[ $to == /* ]] || to=/usr/$to
        install -Dm"$mode" "$ROOT/$from" "$2$to"
    done
}
# Three packages: jantar, jantar-amber (the file manager), which jantar depends on, and
# jantar-remote (the remote desktop plugin), which nothing depends on, recommends or suggests:
# remote access is there only when someone installs it knowingly.
stage=$work/root
stage_layout "$ROOT/dist/layout.txt" "$stage"
install -Dm644 "$ROOT/LICENSE" "$stage/usr/share/licenses/jantar/LICENSE"
amber=$work/amber
stage_layout "$ROOT/dist/layout-amber.txt" "$amber"
install -Dm644 "$ROOT/LICENSE" "$amber/usr/share/licenses/jantar-amber/LICENSE"
remote=$work/remote
stage_layout "$ROOT/dist/layout-remote.txt" "$remote"
install -Dm644 "$ROOT/LICENSE" "$remote/usr/share/licenses/jantar-remote/LICENSE"

# The newest glibc symbol version a binary uses.
glibc_of() {
    objdump -T "$@" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1
}
glibc=$(glibc_of "$stage"/usr/bin/jantar-{shell,settings,term,lock})
glibc_amber=$(glibc_of "$amber"/usr/bin/jantar-amber)
glibc_remote=$(glibc_of "$remote"/usr/bin/jantar-remote)
mkdir -p "$OUT"

# deb_tree STAGED NAME: a copy of a staged tree laid out for dpkg-deb.
deb_tree() {
    local deb=$work/deb-$2
    cp -a "$1" "$deb"
    install -Dm644 "$ROOT/LICENSE" "$deb/usr/share/doc/$2/copyright"
    rm -r "$deb/usr/share/licenses"
    mkdir -p "$deb/DEBIAN"
    echo "$deb"
}

if [[ $DEB -eq 1 ]]; then
    deb=$(deb_tree "$amber" jantar-amber)
    cat >"$deb/DEBIAN/control" <<CONTROL
Package: jantar-amber
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: Piotr Skwarna <piotr@skwarna.eu>
Installed-Size: $(du -sk --exclude=DEBIAN "$deb" | cut -f1)
Depends: libc6 (>= $glibc_amber), libxkbcommon0
Recommends: xdg-utils, openssh-client, sshfs, gvfs-backends, gvfs-fuse
Section: utils
Priority: optional
Homepage: https://github.com/spidero/jantar
Description: two-panel file manager of the Jantar shell
 Amber is a simple two-panel file manager driven by the keyboard (F5 copy,
 F6 move, F7 new folder, F8 to the Trash), part of the Jantar shell. In the
 Jantar session it opens folders and the Trash.
CONTROL
    file=$OUT/jantar-amber_${VERSION}_$DEB_ARCH.deb
    dpkg-deb --root-owner-group -Zxz --build "$deb" "$file" >/dev/null
    echo "$file"

    deb=$(deb_tree "$remote" jantar-remote)
    cat >"$deb/DEBIAN/control" <<CONTROL
Package: jantar-remote
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: Piotr Skwarna <piotr@skwarna.eu>
Installed-Size: $(du -sk --exclude=DEBIAN "$deb" | cut -f1)
Depends: jantar (= $VERSION), libc6 (>= $glibc_remote), wayvnc (>= 0.9), systemd
Recommends: openssh-client
Section: x11
Priority: optional
Homepage: https://github.com/spidero/jantar
Description: remote desktop plugin of the Jantar shell (VNC)
 A widget that shows this screen to a VNC viewer through wayvnc, only while the
 user wants it: two clicks turn it on, one turns it off. It is reached through
 SSH; listening on the network needs a password and encryption.
 .
 Installing it turns nothing on. No other Jantar package installs it.
CONTROL
    file=$OUT/jantar-remote_${VERSION}_$DEB_ARCH.deb
    dpkg-deb --root-owner-group -Zxz --build "$deb" "$file" >/dev/null
    echo "$file"

    # The sets of programs (dist/sets): the same for every architecture, so made once.
    if [[ $DEB_ARCH == amd64 ]]; then
        sets=$work/sets
        stage_layout "$ROOT/dist/layout-sets.txt" "$sets"
        install -Dm644 "$ROOT/LICENSE" "$sets/usr/share/licenses/jantar-metapackage-installer/LICENSE"
        deb=$(deb_tree "$sets" jantar-metapackage-installer)
        echo /etc/xdg/autostart/jantar-metapackage-installer-notice.desktop >"$deb/DEBIAN/conffiles"
        cat >"$deb/DEBIAN/control" <<CONTROL
Package: jantar-metapackage-installer
Version: $VERSION
Architecture: all
Maintainer: Piotr Skwarna <piotr@skwarna.eu>
Installed-Size: $(du -sk --exclude=DEBIAN "$deb" | cut -f1)
Recommends: libnotify-bin, pkexec
Section: admin
Priority: optional
Homepage: https://github.com/spidero/jantar
Description: sets of programs for the Jantar shell
 Installs programs for the office, games, multimedia, programming or security
 in one go: "sudo jantar-metapackage-installer install office".
 "jantar-metapackage-installer list" shows the sets.
 .
 Installing this package brings in none of them.
CONTROL
        file=$OUT/jantar-metapackage-installer_${VERSION}_all.deb
        dpkg-deb --root-owner-group -Zxz --build "$deb" "$file" >/dev/null
        echo "$file"
        ids=$(python3 "$ROOT/tools/sets.py" ids)
        for id in $ids; do
            deb=$work/deb-set-$id
            doc=$deb/usr/share/doc/jantar-metapackage-$id
            mkdir -p "$doc" "$deb/DEBIAN"
            echo "Part of Jantar, GPL-3.0-or-later: /usr/share/common-licenses/GPL-3" >"$doc/copyright"
            python3 "$ROOT/tools/sets.py" control "$id" "$VERSION" >"$deb/DEBIAN/control"
            file=$OUT/jantar-metapackage-${id}_${VERSION}_all.deb
            dpkg-deb --root-owner-group -Zxz --build "$deb" "$file" >/dev/null
            echo "$file"
        done
    fi

    deb=$(deb_tree "$stage" jantar)
    # Files in /etc are the administrator's to change: dpkg keeps their changes.
    (cd "$deb" && find etc -type f 2>/dev/null | sed 's|^|/|') >"$deb/DEBIAN/conffiles"
    [[ -s $deb/DEBIAN/conffiles ]] || rm "$deb/DEBIAN/conffiles"
    cat >"$deb/DEBIAN/control" <<CONTROL
Package: jantar
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: Piotr Skwarna <piotr@skwarna.eu>
Installed-Size: $(du -sk --exclude=DEBIAN "$deb" | cut -f1)
Depends: jantar-amber (= $VERSION), labwc, libc6 (>= $glibc), libxkbcommon0, libpam0g, curl, gpgv
Recommends: xdg-utils, grim, wl-clipboard, udisks2, pkexec, breeze-cursor-theme, gnome-themes-extra-data, xdg-desktop-portal-wlr, xdg-desktop-portal-gtk, mate-polkit | lxqt-policykit | polkit-kde-agent-1, jantar-wallpapers-amber, jantar-metapackage-installer
Suggests: greetd, cups, system-config-printer, orca, speech-dispatcher, wvkbd, qml6-module-qtquick-controls, qml6-module-qtquick-layouts, jantar-wallpapers-all, jantar-wallpapers-resin, jantar-wallpapers-mountains, jantar-wallpapers-baltic, jantar-wallpapers-minimal, jantar-wallpapers-atlas, jantar-wallpapers-antiqua, jantar-wallpapers-caelum, jantar-wallpapers-montes, jantar-wallpapers-urbes
Section: x11
Priority: optional
Homepage: https://github.com/spidero/jantar
Description: lightweight graphical shell for Wayland (on labwc)
 Jantar is a lightweight graphical shell for Wayland written in Rust: wallpaper,
 panel, desktop icons and a settings application, running on the labwc compositor.
 Choose the "Jantar" session on the login screen.
CONTROL
    file=$OUT/jantar_${VERSION}_$DEB_ARCH.deb
    dpkg-deb --root-owner-group -Zxz --build "$deb" "$file" >/dev/null
    echo "$file"
fi

if [[ $RPM -eq 1 ]]; then
    # One build root for all the packages: the spec splits it.
    both=$work/both
    cp -a "$stage" "$both"
    cp -a "$amber/." "$both/"
    cp -a "$remote/." "$both/"
    rpmbuild -bb --quiet \
        --define "_topdir $work/rpm" \
        --define "_rpmdir $OUT" \
        --define "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" \
        --define "jantar_version $VERSION" \
        --define "staging $both" \
        --target "$RPM_ARCH" \
        "$ROOT/dist/pkg/jantar.spec" >/dev/null
    echo "$OUT/jantar-$VERSION-1.$RPM_ARCH.rpm"
    echo "$OUT/jantar-amber-$VERSION-1.$RPM_ARCH.rpm"
    echo "$OUT/jantar-remote-$VERSION-1.$RPM_ARCH.rpm"
fi
