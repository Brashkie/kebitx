#!/usr/bin/env bash
# Packs the app and the CLI, already built, as a .deb for Debian, Ubuntu, Mint and the like.
#
#   apps/linux/deb.sh <amd64|arm64> <kebitx> <kebitx-app> <libkebitx_ffi.so> <out.deb>
set -euo pipefail
[ $# -eq 5 ] || { sed -n '2,4p' "$0" >&2; exit 2; }
arch=$1 cli=$2 app=$3 engine=$4 out=$5
here=$(cd "$(dirname "$0")" && pwd) root=$(cd "$(dirname "$0")/../.." && pwd)
version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\([^"]*\)".*/\1/p;}' "$root/Cargo.toml")
tree=$(mktemp -d)
chmod 755 "$tree"
install -Dm755 "$cli" "$tree/usr/bin/kebitx"
install -Dm755 "$app" "$tree/usr/lib/kebitx/kebitx-app"
install -Dm644 "$engine" "$tree/usr/lib/kebitx/libkebitx_ffi.so"
ln -s ../lib/kebitx/kebitx-app "$tree/usr/bin/kebitx-app"
install -Dm644 "$here/kebitx.desktop" "$tree/usr/share/applications/kebitx.desktop"
install -Dm644 "$here/kebitx.xml" "$tree/usr/share/mime/packages/kebitx.xml"
install -Dm644 "$root/apps/android/res/drawable-xxxhdpi/mark.png" "$tree/usr/share/pixmaps/kebitx.png"
install -Dm644 "$root/LICENSE" "$tree/usr/share/doc/kebitx/copyright"
mkdir -p "$tree/DEBIAN"
cat >"$tree/DEBIAN/control" <<CONTROL
Package: kebitx
Version: ${version/-/\~}
Architecture: $arch
Maintainer: Brashkie <noreply@github.com>
Depends: libc6 (>= 2.34)
Recommends: fonts-dejavu-core | fonts-noto-core | fonts-liberation
Section: devel
Priority: optional
Homepage: https://github.com/Brashkie/kebitx
Installed-Size: $(du -sk "$tree/usr" | cut -f1)
Description: Semantic engine for Minecraft packs and worlds
 Checks, repairs, converts, compares and builds Minecraft add-ons, resource
 packs, mods and worlds, for Bedrock and Java, with a window and a terminal.
CONTROL
dpkg-deb --build --root-owner-group "$tree" "$out"
