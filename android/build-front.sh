#!/bin/sh
# Builds android/front (the launcher, as the app's home screen) as libfaceship_front.so for arm64
# Android, and puts it in the app, building libarchive for it first when needed
# (build-libarchive.sh). Needs cargo-ndk, CMake and the Android NDK (see ndk.sh). Needs no game
# files.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/ndk.sh"
sh "$HERE/build-libarchive.sh" android
cd "$HERE/front"
cargo ndk -t arm64-v8a --platform 31 build --release
mkdir -p "$HERE/app/src/main/jniLibs/arm64-v8a"
cp target/aarch64-linux-android/release/libfaceship_front.so "$HERE/app/src/main/jniLibs/arm64-v8a/"
echo "libfaceship_front.so in app/src/main/jniLibs/arm64-v8a"
