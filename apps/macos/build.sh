#!/usr/bin/env bash
# Builds Kebitx.app and its .dmg, for Apple Silicon and Intel in one. On a Mac with Xcode's command
# line tools and the Rust targets aarch64-apple-darwin and x86_64-apple-darwin.
#
#   apps/macos/build.sh [--out Kebitx.dmg]
#
# The app is signed ad hoc: with no Apple account there is no other way, and macOS asks before it
# opens an app like that for the first time.
set -euo pipefail
cd "$(dirname "$0")"
here=$PWD root=$(cd ../.. && pwd)
work=$here/out
version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\([^"]*\)".*/\1/p;}' "$root/Cargo.toml")
out=$work/Kebitx-$version.dmg
if [ "${1:-}" = --out ]; then out=$2; fi
app=$work/disk/Kebitx.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Frameworks" "$app/Contents/Resources" "$work/kebitx.iconset"

export MACOSX_DEPLOYMENT_TARGET=11.0
engines=()
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --manifest-path "$root/Cargo.toml" -p kebitx-ffi --target "$target"
    engines+=("$root/target/$target/release/libkebitx_ffi.dylib")
done
lipo -create "${engines[@]}" -output "$app/Contents/Frameworks/libkebitx_ffi.dylib"
install_name_tool -id @rpath/libkebitx_ffi.dylib "$app/Contents/Frameworks/libkebitx_ffi.dylib"

# the logo as numbers: Apple's clang may be too old for #embed
od -An -v -tu1 "$root/apps/desktop/src/logo96.bgra" | tr -s ' \n' '\n' | sed '/^$/d; s/$/,/' >"$work/logo96.inc"
src=$root/apps/desktop/src
clang -arch arm64 -arch x86_64 -std=gnu11 -O2 -Wall -Wextra -Werror -Wno-missing-field-initializers \
    -fstack-protector-strong -DLOGO_AS_NUMBERS -I "$work" -I "$src" \
    "$src/mac.c" "$src/ui.c" "$src/monitor.c" "$src/watch.c" "$src/draw.c" "$src/report.c" -o "$app/Contents/MacOS/kebitx-app"

sed "s/@VERSION@/$version/" Info.plist >"$app/Contents/Info.plist"
for size in 16 32 128 256 512; do
    sips -z $size $size "$root/apps/android/res/drawable-xxxhdpi/mark.png" --out "$work/kebitx.iconset/icon_${size}x$size.png" >/dev/null
done
iconutil -c icns "$work/kebitx.iconset" -o "$app/Contents/Resources/kebitx.icns"
codesign --force --sign - "$app/Contents/Frameworks/libkebitx_ffi.dylib"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

# the window people know: the app, and where to drag it
ln -sfn /Applications "$work/disk/Applications"
hdiutil create -quiet -ov -volname Kebitx -srcfolder "$work/disk" -format UDZO "$out"
ls -l "$out"
