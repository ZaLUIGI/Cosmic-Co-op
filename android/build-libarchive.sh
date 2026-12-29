#!/bin/sh
# Fetches libarchive (BSD-2-Clause, pinned release checked by SHA-256) and builds it as a static
# library with none of its optional libraries (no zlib, bzip2, xz, zstd, crypto, XML or iconv):
# what android/front links to unpack rar mods, which needs only libarchive's own rar readers.
# `android` (the default) builds it for arm64 Android with the NDK; `host` builds it for this
# computer, for `cargo test` in android/front. The library lands in android/libarchive/out/<which>.
# Needs CMake (and the Android NDK for `android`).
set -eu
VERSION=3.8.11
SHA256=a3dc0872b1b39da34dc18ef1b944f0f11ffd37425d70ae04be679279f1cf43d2
URL="https://github.com/libarchive/libarchive/releases/download/v$VERSION/libarchive-$VERSION.tar.xz"
API=31
WHICH=${1:-android}
HERE=$(cd "$(dirname "$0")" && pwd)
WORK="$HERE/libarchive"
OUT="$WORK/out/$WHICH"
STAMP="$VERSION $SHA256"

case "$WHICH" in
  android | host) ;;
  *) echo "usage: $0 [android|host]" >&2; exit 2 ;;
esac
if [ -f "$OUT/lib/libarchive.a" ] && [ "$(cat "$OUT/stamp" 2>/dev/null)" = "$STAMP" ]; then
  echo "libarchive $VERSION ($WHICH) already in $OUT"
  exit 0
fi

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

mkdir -p "$WORK"
TARBALL="$WORK/libarchive-$VERSION.tar.xz"
if [ ! -f "$TARBALL" ]; then
  curl -fsSL -o "$TARBALL.part" "$URL"
  mv "$TARBALL.part" "$TARBALL"
fi
GOT=$(sha256 "$TARBALL")
if [ "$GOT" != "$SHA256" ]; then
  rm -f "$TARBALL"
  echo "libarchive-$VERSION.tar.xz has SHA-256 $GOT, expected $SHA256: deleted" >&2
  exit 1
fi
SRC="$WORK/libarchive-$VERSION"
if [ ! -f "$SRC/CMakeLists.txt" ]; then
  rm -rf "$SRC"
  tar -xJf "$TARBALL" -C "$WORK"
fi

set -- -DCMAKE_BUILD_TYPE=Release -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DBUILD_SHARED_LIBS=OFF \
  -DENABLE_OPENSSL=OFF -DENABLE_MBEDTLS=OFF -DENABLE_NETTLE=OFF -DENABLE_MD=OFF -DENABLE_CNG=OFF \
  -DENABLE_LIBB2=OFF -DENABLE_LZ4=OFF -DENABLE_LZO=OFF -DENABLE_LZMA=OFF -DENABLE_ZSTD=OFF \
  -DENABLE_ZLIB=OFF -DENABLE_BZip2=OFF -DENABLE_LIBXML2=OFF -DENABLE_BSDXML=OFF -DENABLE_EXPAT=OFF \
  -DENABLE_WIN32_XMLLITE=OFF -DENABLE_PCREPOSIX=OFF -DENABLE_PCRE2POSIX=OFF -DENABLE_LIBGCC=OFF \
  -DENABLE_ICONV=OFF -DENABLE_XATTR=OFF -DENABLE_ACL=OFF -DENABLE_TAR=OFF -DENABLE_CPIO=OFF \
  -DENABLE_CAT=OFF -DENABLE_UNZIP=OFF -DENABLE_TEST=OFF -DENABLE_INSTALL=OFF -DENABLE_WERROR=OFF
GENERATOR="Unix Makefiles"
if [ "$WHICH" = android ]; then
  . "$HERE/ndk.sh"
  set -- "$@" -DCMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM="android-$API"
fi
BUILD="$WORK/build/$WHICH"
rm -rf "$BUILD"
cmake -S "$SRC" -B "$BUILD" -G "$GENERATOR" "$@" >/dev/null
cmake --build "$BUILD" --target archive_static -j 8 >/dev/null
rm -rf "$OUT"
mkdir -p "$OUT/lib"
cp "$BUILD/libarchive/libarchive.a" "$OUT/lib/"
cp "$SRC/COPYING" "$OUT/COPYING"
echo "$STAMP" > "$OUT/stamp"
echo "libarchive $VERSION ($WHICH) in $OUT"
