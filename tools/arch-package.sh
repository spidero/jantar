#!/usr/bin/env bash
# Build the Arch Linux package (.pkg.tar.zst) from this checkout's HEAD with makepkg and
# dist/arch/PKGBUILD: the same recipe as from the release's source, only the version and
# the source tarball differ (nightly: <next version>nightly.<commit date>.<commit>, which
# pacman sorts before <next version>).
#
#   tools/arch-package.sh [--channel stable|nightly] [--out DIR]
#
# Run on Arch (or in an archlinux container) as a user who may build (not root), with
# base-devel, git and cargo installed. Prints the path of the built package.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
CHANNEL=stable
OUT=$ROOT/target/packages
while [[ $# -gt 0 ]]; do
    case "$1" in
        --channel) CHANNEL=$2; shift ;;
        --out) OUT=$2; shift ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

# pacman versions have no "~" (and no "-"): 0.10.1~nightly.X becomes 0.10.1nightly.X.
version=$("$ROOT/tools/package.sh" --channel "$CHANNEL" --version)
pkgver=${version//\~/}
work=$(mktemp -d "${TMPDIR:-/tmp}/jantar-arch.XXXXXX")
trap 'rm -rf "$work"' EXIT
sed "s/^pkgver=.*/pkgver=$pkgver/" "$ROOT/dist/arch/PKGBUILD" >"$work/PKGBUILD"
git -C "$ROOT" archive --format=tar.gz --prefix="jantar-$pkgver/" HEAD >"$work/jantar-$pkgver.tar.gz"
# The tarball is this checkout, not the release's: its checksum is not the one in PKGBUILD.
(cd "$work" && PKGDEST="$work/out" makepkg --skipchecksums --nodeps --noconfirm -f >&2)
mkdir -p "$OUT"
for f in "$work"/out/*.pkg.tar.zst; do
    cp "$f" "$OUT/"
    echo "$OUT/$(basename "$f")"
done
