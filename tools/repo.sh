#!/usr/bin/env bash
# Assemble the package repositories (apt and dnf, channels "stable" and "nightly") as a static
# site, signed with a GPG key from the current keyring (GNUPGHOME).
#
#   tools/repo.sh --key KEYID --out SITE [--stable DIR] [--nightly DIR]
#
# DIR holds the channel's .deb and .rpm files (all versions to offer). Needs apt-ftparchive
# (apt-utils), createrepo_c and gpg. The site is published at BASE_URL (GitHub Pages).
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
        -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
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
mkdir -p "$OUT/apt" "$OUT/rpm"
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

# The website: site/ with the screenshots and the icon, its pages in every language from
# site/i18n (tools/site-langs.py); @BASE_URL@ and @FINGERPRINT@ in them are filled in here.
cp -r "$ROOT/site/." "$OUT/"
rm -rf "$OUT/i18n"
python3 "$ROOT/tools/site-langs.py" build "$OUT"
mkdir -p "$OUT/img"
cp "$ROOT"/docs/screenshots/*.png "$ROOT/dist/icons/jantar.svg" "$OUT/img/"
fingerprint=$(gpg --with-colons --fingerprint "$KEY" | awk -F: '/^fpr/{print $10; exit}' | sed 's/.\{4\}/& /g; s/ $//')
sed -i "s|@BASE_URL@|$BASE_URL|g; s|@FINGERPRINT@|$fingerprint|g" "$OUT"/*.html "$OUT"/*/*.html
echo "site: $OUT"
