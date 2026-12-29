#!/bin/sh
# Fetches SDL 3's Android package (pinned, checked by SHA-256) and puts its Java classes and
# arm64 library where the app build takes them. From the same release's source (also pinned) it
# keeps only the license texts of SDL and of the code built into libSDL3.so, in app/libs/sdl-src,
# for make-notices.sh. None of it is committed.
set -eu
VERSION=3.4.22
SHA256=803fe14168ce74c638b16a1188d845e893cc52f934795af4cd934861907c3907
SRC_SHA256=60311d7eb782ba4db8dcf29c01c25e04071973a464a31dd96016dcdbe3ec9427
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
RELEASE="https://github.com/libsdl-org/SDL/releases/download/release-$VERSION"

fetch() {
  curl --proto '=https' --tlsv1.2 -fsSL -o "$WORK/$1" "$RELEASE/$1"
  if command -v sha256sum >/dev/null 2>&1; then
    GOT=$(sha256sum "$WORK/$1" | cut -d' ' -f1)
  else
    GOT=$(shasum -a 256 "$WORK/$1" | cut -d' ' -f1)
  fi
  if [ "$GOT" != "$2" ]; then
    echo "$1 has SHA-256 $GOT, expected $2" >&2
    exit 1
  fi
}

fetch "SDL3-devel-$VERSION-android.zip" "$SHA256"
unzip -q "$WORK/SDL3-devel-$VERSION-android.zip" "SDL3-$VERSION.aar" -d "$WORK"
unzip -q -o "$WORK/SDL3-$VERSION.aar" classes.jar 'prefab/modules/SDL3-shared/libs/android.arm64-v8a/libSDL3.so' -d "$WORK/aar"
mkdir -p "$HERE/app/libs" "$HERE/app/src/main/jniLibs/arm64-v8a"
cp "$WORK/aar/classes.jar" "$HERE/app/libs/sdl3.jar"
cp "$WORK/aar/prefab/modules/SDL3-shared/libs/android.arm64-v8a/libSDL3.so" "$HERE/app/src/main/jniLibs/arm64-v8a/"

fetch "SDL3-$VERSION.tar.gz" "$SRC_SHA256"
S="SDL3-$VERSION"
rm -rf "$HERE/app/libs/sdl-src"
mkdir -p "$HERE/app/libs/sdl-src"
tar -xzf "$WORK/$S.tar.gz" -C "$HERE/app/libs/sdl-src" --strip-components=1 \
  "$S/LICENSE.txt" "$S/src/hidapi/LICENSE.txt" "$S/src/hidapi/LICENSE-bsd.txt" "$S/src/hidapi/LICENSE-orig.txt" \
  "$S/src/video/yuv2rgb/LICENSE" "$S/src/libm/math_private.h" "$S/src/video/stb_image.h" "$S/src/video/miniz.h" \
  "$S/src/video/khronos/KHR/khrplatform.h" "$S/src/video/khronos/EGL/egl.h" "$S/src/video/khronos/GLES2/gl2.h" \
  "$S/src/video/khronos/vulkan/vulkan_core.h"
echo "SDL $VERSION in app/libs and app/src/main/jniLibs"
