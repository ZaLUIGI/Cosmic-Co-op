#!/bin/sh
# Fails when an APK holds anything from the game: libmain.so (game/code) or make-icon.sh's
# launcher icon and ship_hero. Resources are checked by name, since release builds shorten their
# paths in the APK (res/mipmap-hdpi/ic_launcher.png becomes something like res/_y.png).
# Usage: android/scripts/check-shared-apk.sh <apk>   (needs ANDROID_HOME or ANDROID_SDK_ROOT)
set -eu
APK=$1
SDK=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
if [ -z "$SDK" ]; then
  echo "Set ANDROID_HOME to the Android SDK" >&2
  exit 2
fi
AAPT2=$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)/aapt2
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

unzip -l "$APK" | awk 'NR > 3 { print $4 }' > "$WORK/files.txt"
"$AAPT2" dump resources "$APK" | awk '$1 == "resource" { print $3 }' > "$WORK/resources.txt"
if [ ! -s "$WORK/resources.txt" ]; then
  echo "aapt2 listed no resources in $APK" >&2
  exit 2
fi

FOUND=0
if grep -E '^lib/[^/]+/libmain\.so$' "$WORK/files.txt"; then
  FOUND=1
fi
if grep -E '^mipmap/ic_launcher|/ship_hero$' "$WORK/resources.txt"; then
  FOUND=1
fi
if [ "$FOUND" -ne 0 ]; then
  echo "The APK holds files made from the game (listed above)" >&2
  exit 1
fi
echo "No game files in the APK. Native libraries:"
grep '^lib/' "$WORK/files.txt"
