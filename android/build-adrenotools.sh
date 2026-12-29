#!/bin/sh
# Fetches libadrenotools (pinned) and builds it, with the game's shim, into the app's libraries:
# what lets the game load a Vulkan driver of its own, such as Mesa's Turnip, in place of the
# system's. Needs CMake and the Android NDK.
set -eu
COMMIT=8fae8ce254dfc1344527e05301e43f37dea2df80
HERE=$(cd "$(dirname "$0")" && pwd)
SRC="$HERE/adrenotools/libadrenotools"
. "$HERE/ndk.sh"
if [ ! -d "$SRC/.git" ]; then
  git clone -q https://github.com/bylaws/libadrenotools.git "$SRC"
fi
git -C "$SRC" fetch -q origin "$COMMIT" 2>/dev/null || true
git -C "$SRC" -c advice.detachedHead=false checkout -q "$COMMIT"
git -C "$SRC" submodule update -q --init --recursive
BUILD="$HERE/adrenotools/build"
# (From scratch: CMake refuses a folder made with another generator, or for another NDK.)
rm -rf "$BUILD"
cmake -S "$HERE/adrenotools" -B "$BUILD" -G "$GENERATOR" \
  -DCMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake" \
  -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-31 -DCMAKE_BUILD_TYPE=Release >/dev/null
cmake --build "$BUILD" -j 8 >/dev/null
OUT="$HERE/app/src/main/jniLibs/arm64-v8a"
mkdir -p "$OUT"
for lib in libsb4_adrenotools.so libhook_impl.so libmain_hook.so libfile_redirect_hook.so libgsl_alloc_hook.so; do
  find "$BUILD" -name "$lib" -exec cp {} "$OUT/" \;
done
echo "libadrenotools and its hooks in app/src/main/jniLibs/arm64-v8a"
