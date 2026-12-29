#!/bin/sh
# Checks that the game applies a mod on the device: pushes our own test mod (test-mod/, one new
# text file the game never reads), starts the game with only it (`--mod`, which leaves the
# mods turned on in the app alone), and looks for its line in game.log.
# Usage: android/scripts/check-mods.sh [seconds to wait, default 30]
# The app on the device must be a development build (`./gradlew assembleRelease -Pfaceship.dev=true`):
# no other takes the game's options from adb.
# Pick a device with ANDROID_SERIAL when more than one is connected.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
WAIT=${1:-30}
PKG=io.github.zaluigi.cosmiccoopr
NAME=faceship-check
FILES=/sdcard/Android/data/$PKG/files
MOD=$FILES/sb4-recomp/mods/$NAME
OUT=${TMPDIR:-/tmp}/faceship-check-mods
LINE="[mods] applied: $NAME,"

adb get-state >/dev/null
STAGE=/data/local/tmp/$NAME
# adb push cannot make nested folders inside the app's own folder on some devices (the Thor):
# stage the mod in /data/local/tmp and copy it into place from the device's shell.
adb shell "rm -rf $STAGE $MOD"
adb push "$HERE/test-mod" "$STAGE" >/dev/null
adb shell "mkdir -p $FILES/sb4-recomp/mods && cp -r $STAGE $MOD && rm -rf $STAGE"
adb shell am force-stop $PKG
adb shell am start -n $PKG/jr.brian.faceship.HomeActivity --ez autostart true --es args "'--mod $MOD --timeout 15'" >/dev/null
echo "started; waiting ${WAIT}s for the game"
sleep "$WAIT"
adb shell am force-stop $PKG

mkdir -p "$OUT"
adb pull "$FILES/game.log" "$OUT/game.log" >/dev/null
grep "^\[mods\]" "$OUT/game.log" || true
if grep -qF "$LINE" "$OUT/game.log"; then
  echo "PASS: $NAME applied (log: $OUT/game.log)"
else
  echo "FAIL: no \"$LINE\" line in $OUT/game.log"
  exit 1
fi
