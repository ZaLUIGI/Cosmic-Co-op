#!/bin/sh
# Builds the game (from game/code, which `sb4 build` recompiled from your disc) as libmain.so
# for arm64 Android, and puts it in the app: for a build of the app with the game in it. (`sb4
# android` builds the same library, on any system, and packs it for an app that is installed.)
# Needs cargo-ndk and the Android NDK (see ndk.sh).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(dirname "$HERE")
. "$HERE/ndk.sh"
[ -d "$ROOT/game/code" ] || { echo "no game/code: run \`target/release/sb4 build\` first" >&2; exit 1; }
cd "$ROOT/game"
cargo ndk -t arm64-v8a --platform 31 build --release -p sb4-game-android
mkdir -p "$HERE/app/src/main/jniLibs/arm64-v8a"
cp target/aarch64-linux-android/release/libmain.so "$HERE/app/src/main/jniLibs/arm64-v8a/"
echo "libmain.so in app/src/main/jniLibs/arm64-v8a"
