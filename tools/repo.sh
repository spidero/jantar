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
    cat >"$OUT/apt/jantar-$channel.sources" <<SOURCES
Types: deb
URIs: $BASE_URL/apt
Suites: $channel
Components: main
Signed-By: /usr/share/keyrings/jantar.gpg
SOURCES
done

# A short page with the instructions (the same as in README.md).
cat >"$OUT/index.html" <<HTML
<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><title>Jantar packages</title>
<style>body{font:16px/1.5 sans-serif;max-width:46em;margin:2em auto;padding:0 1em}
pre{background:#f3f3f3;padding:.8em;overflow-x:auto}</style></head><body>
<h1>Jantar packages</h1>
<p>Lightweight graphical shell for Wayland:
<a href="https://github.com/spidero/jantar">github.com/spidero/jantar</a>.
Channels: <b>stable</b> (releases) and <b>nightly</b> (built every night from the
<code>dev</code> branch). A stable release replaces a nightly build of the same version.</p>
<h2>Ubuntu 24.04+, Debian 13, Armbian (arm64, Ubuntu 24.04 or Debian 13 based)</h2>
<pre>sudo curl -fsSLo /usr/share/keyrings/jantar.gpg $BASE_URL/jantar.gpg
sudo curl -fsSLo /etc/apt/sources.list.d/jantar.sources $BASE_URL/apt/jantar-stable.sources
sudo apt update &amp;&amp; sudo apt install jantar</pre>
<h2>Fedora</h2>
<pre>sudo dnf config-manager addrepo --from-repofile=$BASE_URL/rpm/jantar-stable.repo
sudo dnf install jantar</pre>
<p>For nightly builds use <code>jantar-nightly</code> instead of <code>jantar-stable</code>
in the file names above. Signing key: <a href="jantar.asc">jantar.asc</a>
(fingerprint <code>$(gpg --with-colons --fingerprint "$KEY" | awk -F: '/^fpr/{print $10; exit}')</code>).</p>
</body></html>
HTML
echo "site: $OUT"
