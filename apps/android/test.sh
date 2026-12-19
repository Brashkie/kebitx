#!/usr/bin/env bash
# Runs the app on the phone or the emulator adb sees, as a person would: it starts, opens a pack from
# another app, goes back, and is written to. What it says is read from its log.
#
#   apps/android/test.sh <kebitx.apk> <pack.mcpack> <folder for the pictures>
set -euo pipefail
apk=$1 pack=$2 shots=$3
name=io.github.brashkie.kebitx
mkdir -p "$shots"
export MSYS_NO_PATHCONV=1
sdk=$(adb shell getprop ro.build.version.sdk | tr -d '\r')
echo "Android $(adb shell getprop ro.build.version.release | tr -d '\r') (API $sdk)"

# waits until the app says something, from its log
says() {
    for _ in $(seq 60); do
        if adb logcat -d -s kebitx:I | grep -F -- "$1" >/dev/null; then echo "ok: $1"; return 0; fi
        sleep 1
    done
    echo "the app never said: $1" >&2
    adb logcat -d -t 400 | grep -iE "kebitx|AndroidRuntime|DEBUG|NativeActivity|linker" >&2 || true
    adb exec-out screencap -p >"$shots/failed.png" || true
    exit 1
}
shot() { sleep 2; adb exec-out screencap -p >"$shots/$1-api$sdk.png"; test -s "$shots/$1-api$sdk.png"; }

adb uninstall "$name" >/dev/null 2>&1 || true
adb install -r "$apk"
adb shell settings put secure show_ime_with_hard_keyboard 1
adb logcat -c
adb shell am start -W -n "$name/android.app.NativeActivity"
says "engine ready"
says "fonts: yes"
# nothing can be read until a person allows it, and the app asks for it
says "Kebitx needs to read your files"
shot locked
if [ "$sdk" -ge 30 ]; then
    adb shell appops set --uid "$name" MANAGE_EXTERNAL_STORAGE allow
else
    adb shell pm grant "$name" android.permission.READ_EXTERNAL_STORAGE
    adb shell pm grant "$name" android.permission.WRITE_EXTERNAL_STORAGE
fi
adb shell am force-stop "$name"

adb push "$pack" /sdcard/Download/kebitx-test.mcpack
adb logcat -c
adb shell am start -W -n "$name/android.app.NativeActivity"
says "What do you want to check?"
shot home

# a pack opened with it
adb shell am force-stop "$name"
adb logcat -c
adb shell am start -W -a android.intent.action.VIEW -d file:///storage/emulated/0/Download/kebitx-test.mcpack \
    -t application/octet-stream -n "$name/android.app.NativeActivity"
says "Bedrock pack: 2 problems"
shot report

# the way back, and a finger on the box for paths, with the keyboard up
adb logcat -c
adb shell input keyevent 4
says "What do you want to check?"
read -r width height < <(adb shell wm size | tail -1 | tr -d '\r' | sed 's/.*: //; s/x/ /')
density=$(adb shell wm density | tail -1 | tr -d '\r' | sed 's/.*: //')
adb shell input tap $((width / 3)) $((205 * density / 160))
shot keyboard
adb shell input text fromthekeyboard
shot typed
adb shell input keyevent 111
# the language, at the top right
adb shell input tap $((width - 70 * density / 160)) $((50 * density / 160))
shot language
adb shell input swipe $((width / 2)) $((height * 2 / 3)) $((width / 2)) $((height / 3)) 200

if adb logcat -d | grep -E ">>> $name <<<|ANR in $name"; then
    echo "the app crashed" >&2
    exit 1
fi
adb shell pidof "$name" >/dev/null || { echo "the app is not running any more" >&2; exit 1; }
echo "done: the pictures are in $shots"
