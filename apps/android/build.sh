#!/usr/bin/env bash
# Builds kebitx's APK, with Google's own tools and nothing else: no Gradle, no Java code.
#
#   apps/android/build.sh [--abi arm64-v8a]... [--out kebitx.apk]
#
# It needs the NDK (ANDROID_NDK_HOME), the SDK's build-tools and a platform (ANDROID_HOME), a Java
# to run Google's signer (JAVA_HOME or the PATH), and the Rust targets aarch64-linux-android and
# x86_64-linux-android. It runs on Linux, macOS, and Windows with Git Bash.
#
# Signed with the key in KEBITX_KEYSTORE (its password in KEBITX_KEYSTORE_PASSWORD) if there is one;
# else with a test key, kept in out/: Android only updates an app with one signed by the same key.
set -euo pipefail
cd "$(dirname "$0")"
here=$PWD root=$(cd ../.. && pwd)
abis=() out=""
while [ $# -gt 0 ]; do
    case "$1" in
        --abi) abis+=("$2"); shift 2 ;;
        --out) out=$2; shift 2 ;;
        *) echo "build.sh: unknown option $1" >&2; exit 2 ;;
    esac
done
[ ${#abis[@]} -gt 0 ] || abis=(arm64-v8a x86_64)

# the oldest Android it runs on (7.0), and the one it is written for
min=24 target=34
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-${ANDROID_NDK_LATEST_HOME:-}}}
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
[ -d "$ndk" ] || { echo "build.sh: set ANDROID_NDK_HOME to the NDK" >&2; exit 2; }
[ -d "$sdk" ] || { echo "build.sh: set ANDROID_HOME to the SDK" >&2; exit 2; }
bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
tools=$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)
platform=$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)/android.jar
exe="" cmd=""
case "$(uname -s)" in MINGW* | MSYS*) exe=.exe cmd=.cmd ;; esac
java=java keytool=keytool
if [ -n "${JAVA_HOME:-}" ]; then java=$JAVA_HOME/bin/java keytool=$JAVA_HOME/bin/keytool; fi

version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\([0-9.]*\).*/\1/p;}' "$root/Cargo.toml")
IFS=. read -r major minor patch <<<"$version"
code=$((major * 10000 + minor * 100 + patch))

# every file here is written over by the next build
work=$here/out
built=$work/package
mkdir -p "$built"
out=${out:-$work/kebitx-$version.apk}
# the logo as numbers: the NDK's clang may be too old for #embed
od -An -v -tu1 "$root/apps/desktop/src/logo96.bgra" | tr -s ' \n' '\n' | sed '/^$/d; s/$/,/' >"$work/logo96.inc"
# 16384: the pages of memory of newer phones
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"
for abi in "${abis[@]}"; do
    case "$abi" in
        arm64-v8a) triple=aarch64-linux-android ;;
        x86_64) triple=x86_64-linux-android ;;
        *) echo "build.sh: $abi is not one of arm64-v8a, x86_64" >&2; exit 2 ;;
    esac
    name=$(echo "$triple" | tr a-z- A-Z_)
    env "CARGO_TARGET_${name}_LINKER=$bin/$triple$min-clang$cmd" CARGO_TARGET_DIR="$root/target/android" \
        cargo build --release --locked --manifest-path "$root/Cargo.toml" -p kebitx-ffi --target "$triple"
    mkdir -p "$built/lib/$abi"
    "$bin/llvm-strip$exe" -o "$built/lib/$abi/libkebitx_ffi.so" "$root/target/android/$triple/release/libkebitx_ffi.so"
    "$bin/clang$exe" "--target=$triple$min" -std=gnu11 -O2 -fPIC -shared -Wall -Wextra -Werror \
        -Wno-missing-field-initializers -fvisibility=hidden -fstack-protector-strong -D_FORTIFY_SOURCE=2 \
        -Wl,-soname,libkebitx.so -Wl,-z,max-page-size=16384 -Wl,--no-undefined -Wl,--strip-all \
        -DLOGO_AS_NUMBERS -I "$work" -I "$root/apps/desktop/src" "$here/src/android.c" "$root/apps/desktop/src/ui.c" "$root/apps/desktop/src/monitor.c" "$root/apps/desktop/src/watch.c" \
        "$root/apps/desktop/src/draw.c" "$root/apps/desktop/src/report.c" \
        -landroid -llog -lm -o "$built/lib/$abi/libkebitx.so"
done

"$tools/aapt2$exe" compile --dir res -o "$work/res.zip"
"$tools/aapt2$exe" link -o "$work/unsigned.apk" --manifest AndroidManifest.xml -I "$platform" "$work/res.zip" \
    --min-sdk-version $min --target-sdk-version $target --version-code "$code" --version-name "$version"
libs=()
for abi in "${abis[@]}"; do libs+=("lib/$abi/libkebitx_ffi.so" "lib/$abi/libkebitx.so"); done
(cd "$built" && "$tools/aapt$exe" add "$work/unsigned.apk" "${libs[@]}" >/dev/null)
"$tools/zipalign$exe" -f 4 "$work/unsigned.apk" "$work/aligned.apk"

key=${KEBITX_KEYSTORE:-}
if [ -z "$key" ]; then
    key=$work/test.keystore
    export KEBITX_KEYSTORE_PASSWORD=kebitx-test
    [ -f "$key" ] || "$keytool" -genkeypair -keystore "$key" -storetype PKCS12 -alias kebitx -keyalg RSA \
        -keysize 2048 -validity 10000 -dname "CN=Kebitx test" -storepass "$KEBITX_KEYSTORE_PASSWORD"
    echo "build.sh: signed with a test key"
fi
"$java" -jar "$tools/lib/apksigner.jar" sign --ks "$key" --ks-pass env:KEBITX_KEYSTORE_PASSWORD \
    --v4-signing-enabled false --out "$out" "$work/aligned.apk"
"$java" -jar "$tools/lib/apksigner.jar" verify "$out"
ls -l "$out"
