#!/usr/bin/env bash
# Assemble the package repositories (apt, dnf and pacman, channels "stable" and "nightly") as
# a static site, signed with a GPG key from the current keyring (GNUPGHOME).
#
#   tools/repo.sh --key KEYID --out SITE [--stable DIR] [--nightly DIR]
#
# DIR holds the channel's .deb, .rpm and .pkg.tar.zst (with .sig) files (all versions to
# offer). Needs apt-ftparchive (apt-utils), createrepo_c, rpm, rpmsign and gpg, and repo-add (pacman) or,
# without it, docker (repo-add then runs in an archlinux container). The site is published at BASE_URL (GitHub Pages).
# Its live image links: LIVE_ISO (the ISO), LIVE_RELEASE (its release page; both default to
# the latest release's page) and LIVE_ISO_SIZE (in GB).
set -euo pipefail

BASE_URL=${BASE_URL:-https://spidero.github.io/jantar}
KEY=
OUT=
declare -A SRC=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --key) KEY=$2; shift ;;
        --out) OUT=$2; shift ;;
        --stable) SRC[stable]=$2; shift ;;
        --nightly) SRC[nightly]=$2; shift ;;
        -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done
[[ -n $KEY && -n $OUT ]] || { echo "--key and --out are required" >&2; exit 2; }
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# OUT is emptied first: it must not be (or hold) the website's sources.
mkdir -p "$OUT"
case "$ROOT/site/" in "$(cd "$OUT" && pwd)"/*) echo "--out must not be $ROOT/site or above it" >&2; exit 2 ;; esac

rm -rf "$OUT"
mkdir -p "$OUT/apt" "$OUT/rpm" "$OUT/arch"
gpg --batch --yes --armor --export "$KEY" >"$OUT/jantar.asc"
gpg --batch --yes --export "$KEY" >"$OUT/jantar.gpg"
sign() { gpg --batch --yes --local-user "$KEY" "$@"; }
# Debian architectures offered (the rpm repositories take any; dnf picks its own).
ARCHES="amd64 arm64"

for channel in stable nightly; do
    src=${SRC[$channel]:-}
    pool=$OUT/apt/pool/$channel
    dist=$OUT/apt/dists/$channel
    rpms=$OUT/rpm/$channel
    mkdir -p "$pool" "$rpms"
    if [[ -n $src ]]; then
        find "$src" -maxdepth 1 -name '*.deb' -exec cp -t "$pool" {} +
        find "$src" -maxdepth 1 -name '*.rpm' -exec cp -t "$rpms" {} +
    fi

    # apt: Packages and a signed Release (InRelease inline, Release.gpg detached).
    for arch in $ARCHES; do
        mkdir -p "$dist/main/binary-$arch"
        (cd "$OUT/apt" && apt-ftparchive --arch "$arch" packages "pool/$channel") >"$dist/main/binary-$arch/Packages"
        gzip -9kn "$dist/main/binary-$arch/Packages"
    done
    (cd "$dist" && apt-ftparchive \
        -o APT::FTPArchive::Release::Origin=Jantar \
        -o APT::FTPArchive::Release::Label=Jantar \
        -o APT::FTPArchive::Release::Suite="$channel" \
        -o APT::FTPArchive::Release::Codename="$channel" \
        -o APT::FTPArchive::Release::Architectures="$ARCHES" \
        -o APT::FTPArchive::Release::Components=main \
        release .) >"$dist/Release.tmp"
    mv "$dist/Release.tmp" "$dist/Release"
    sign --clearsign -o "$dist/InRelease" "$dist/Release"
    sign --detach-sign --armor -o "$dist/Release.gpg" "$dist/Release"

    # dnf refuses the whole transaction over one unsigned package. Jantar's own are signed when
    # they are built (packages.yml), the wallpaper sets come from their repository without.
    for rpm in "$rpms"/*.rpm; do
        [[ -e $rpm ]] || continue
        # The query names the key of a signature, or says "(none)".
        rpm -qp --nosignature --qf '%{RSAHEADER:pgpsig}%{SIGPGP:pgpsig}' "$rpm" | grep -qiE '[0-9a-f]{16}' ||
            rpmsign --addsign --define "__gpg $(command -v gpg)" --define "_gpg_name $KEY" "$rpm"
    done

    # dnf: repodata with a signed repomd.xml, and a .repo file to add.
    createrepo_c --quiet "$rpms"
    sign --detach-sign --armor -o "$rpms/repodata/repomd.xml.asc" "$rpms/repodata/repomd.xml"
    cat >"$OUT/rpm/jantar-$channel.repo" <<REPO
[jantar-$channel]
name=Jantar ($channel)
baseurl=$BASE_URL/rpm/$channel
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=$BASE_URL/jantar.asc
REPO
    # Architectures-Remove: apt skips the notice about foreign architectures (i386 on Ubuntu,
    # armhf on Armbian) that the repository does not offer, and fetches only the native index.
    cat >"$OUT/apt/jantar-$channel.sources" <<SOURCES
Types: deb
URIs: $BASE_URL/apt
Suites: $channel
Components: main
Architectures-Remove: i386 armhf
Signed-By: /usr/share/keyrings/jantar.gpg
SOURCES
done

# pacman: a repository "jantar" per channel (x86_64), its database signed (jantar.db.sig) and
# every package with its own signature (made when it was built, packages.yml).
repo_add() {
    if command -v repo-add >/dev/null; then
        (cd "$1" && repo-add -q -p jantar.db.tar.gz ./*.pkg.tar.zst)
    else
        docker run --rm -u "$(id -u):$(id -g)" -v "$(cd "$1" && pwd):/repo" -w /repo archlinux:base \
            sh -c 'repo-add -q -p jantar.db.tar.gz ./*.pkg.tar.zst'
    fi
}
for channel in stable nightly; do
    src=${SRC[$channel]:-}
    repo=$OUT/arch/$channel/x86_64
    mkdir -p "$repo"
    if [[ -n $src ]]; then
        find "$src" -maxdepth 1 \( -name '*-x86_64.pkg.tar.zst' -o -name '*-x86_64.pkg.tar.zst.sig' \) -exec cp -t "$repo" {} +
    fi
    if compgen -G "$repo/*.pkg.tar.zst" >/dev/null; then
        repo_add "$repo"
    else
        # No package yet: an empty database, so that pacman -Sy does not fail.
        tar -czf "$repo/jantar.db.tar.gz" -T /dev/null
        tar -czf "$repo/jantar.files.tar.gz" -T /dev/null
    fi
    # GitHub Pages serves no symbolic links: the names pacman asks for are copies.
    for db in db files; do
        rm -f "$repo/jantar.$db" "$repo/jantar.$db.tar.gz.old"
        cp "$repo/jantar.$db.tar.gz" "$repo/jantar.$db"
        sign --detach-sign -o "$repo/jantar.$db.sig" "$repo/jantar.$db"
        cp "$repo/jantar.$db.sig" "$repo/jantar.$db.tar.gz.sig"
    done
done

# The website: site/ with the screenshots and the icon, its pages in every language from
# site/i18n (tools/site-langs.py); @BASE_URL@, @FINGERPRINT@ and the live image's
# @LIVE_ISO@, @LIVE_ISO_NAME@, @LIVE_RELEASE@ and @LIVE_ISO_SIZE@ in them are filled in here.
cp -r "$ROOT/site/." "$OUT/"
rm -rf "$OUT/i18n"
python3 "$ROOT/tools/site-langs.py" build "$OUT"
mkdir -p "$OUT/img"
cp "$ROOT"/docs/screenshots/*.png "$ROOT/dist/icons/jantar.svg" "$OUT/img/"
fingerprint=$(gpg --with-colons --fingerprint "$KEY" | awk -F: '/^fpr/{print $10; exit}' | sed 's/.\{4\}/& /g; s/ $//')
latest=https://github.com/spidero/jantar/releases/latest
live_name=jantar-live-VERSION-amd64.iso
[[ -z ${LIVE_ISO:-} ]] || live_name=${LIVE_ISO##*/}
sed -i "s|@BASE_URL@|$BASE_URL|g; s|@FINGERPRINT@|$fingerprint|g; s|@FPR@|${fingerprint// /}|g
    s|@LIVE_ISO@|${LIVE_ISO:-$latest}|g; s|@LIVE_RELEASE@|${LIVE_RELEASE:-$latest}|g
    s|@LIVE_ISO_NAME@|$live_name|g; s|@LIVE_ISO_SIZE@|${LIVE_ISO_SIZE:-1.1}|g" "$OUT"/*.html "$OUT"/*/*.html
echo "site: $OUT"
