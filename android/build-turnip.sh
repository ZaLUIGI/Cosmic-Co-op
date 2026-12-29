#!/bin/sh
# Builds Mesa's Turnip (the open Vulkan driver for Adreno GPUs, on Qualcomm's kgsl kernel
# interface) from a pinned Mesa release, for arm64 Android, and packages it as an AdrenoTools
# driver package (a zip of meta.json and the library) in android/turnip/out. Copy the zip to the device
# and choose it in the app: Game Files, Graphics Driver.
# For macOS and Linux. Needs the Android NDK (see ndk.sh), Python 3, glslangValidator and bison 3 (on a Mac: `brew install glslang bison`); meson, ninja and Mesa's Python modules are
# installed into a virtual environment under android/turnip.
set -eu
MESA_TAG=mesa-26.3.2
# The commit the tag names: a tag can be moved, a commit cannot.
MESA_COMMIT=959338a325b2ef29977b68cd67fd34df39a97093
API=31
HERE=$(cd "$(dirname "$0")" && pwd)
WORK="$HERE/turnip"
. "$HERE/ndk.sh"
BIN=$NDK_BIN
mkdir -p "$WORK"

if [ ! -x "$WORK/venv/bin/meson" ]; then
  python3 -m venv "$WORK/venv"
  "$WORK/venv/bin/pip" install -q meson ninja mako pyyaml packaging
fi
PATH="$WORK/venv/bin:$PATH"
# macOS's own bison is 2.3; Homebrew's is kept out of the PATH.
if command -v brew >/dev/null 2>&1 && [ -x "$(brew --prefix bison)/bin/bison" ]; then
  PATH="$(brew --prefix bison)/bin:$PATH"
fi
export PATH

if [ ! -d "$WORK/mesa/.git" ]; then
  git clone -q --depth 1 --branch "$MESA_TAG" https://gitlab.freedesktop.org/mesa/mesa.git "$WORK/mesa"
fi
GOT=$(git -C "$WORK/mesa" rev-parse HEAD)
if [ "$GOT" != "$MESA_COMMIT" ]; then
  echo "$MESA_TAG is commit $GOT, expected $MESA_COMMIT: not built" >&2
  exit 1
fi

cat > "$WORK/android-aarch64.ini" <<INI
[binaries]
ar = '$BIN/llvm-ar'
c = ['$BIN/aarch64-linux-android$API-clang']
cpp = ['$BIN/aarch64-linux-android$API-clang++']
c_ld = 'lld'
cpp_ld = 'lld'
strip = '$BIN/llvm-strip'
pkg-config = ['/usr/bin/false']

[built-in options]
cpp_link_args = ['-static-libstdc++']

[host_machine]
system = 'android'
cpu_family = 'aarch64'
cpu = 'armv8'
endian = 'little'
INI

BUILD="$WORK/build"
if [ ! -f "$BUILD/build.ninja" ]; then
  meson setup "$BUILD" "$WORK/mesa" --cross-file "$WORK/android-aarch64.ini" --wrap-mode=nodownload \
    -Dbuildtype=release -Db_ndebug=true \
    -Dplatforms=android -Dplatform-sdk-version=$API -Dandroid-stub=true -Dandroid-libbacktrace=disabled \
    -Dgallium-drivers= -Dvulkan-drivers=freedreno -Dfreedreno-kmds=kgsl \
    -Dopengl=false -Degl=disabled -Dgles1=disabled -Dgles2=disabled -Dglx=disabled -Dgbm=disabled \
    -Dllvm=disabled -Dzstd=disabled -Dvalgrind=disabled -Dxmlconfig=disabled
fi
ninja -C "$BUILD" src/freedreno/vulkan/libvulkan_freedreno.so

OUT="$WORK/out"
LIB=vulkan.turnip.so
mkdir -p "$OUT"
"$BIN/llvm-strip" -o "$OUT/$LIB" "$BUILD/src/freedreno/vulkan/libvulkan_freedreno.so"
VERSION=$(cat "$WORK/mesa/VERSION")
cat > "$OUT/meta.json" <<JSON
{
  "schemaVersion": 1,
  "name": "Mesa Turnip $VERSION",
  "description": "Built from $MESA_TAG by FaceShip's android/build-turnip.sh",
  "author": "Mesa",
  "packageVersion": "1",
  "vendor": "Mesa",
  "driverVersion": "$VERSION",
  "minApi": $API,
  "libraryName": "$LIB"
}
JSON
ZIP="turnip-$VERSION.zip"
rm -f "$OUT/$ZIP"
(cd "$OUT" && python3 -m zipfile -c "$ZIP" meta.json "$LIB")
echo "Turnip $VERSION: $OUT/$ZIP"
