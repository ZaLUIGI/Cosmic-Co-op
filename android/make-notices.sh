#!/bin/sh
# Writes the third-party notices the app shows (Licenses, on the launcher's Game Files screen) into
# app/src/main/assets/licenses: the app's own license, SDL, libadrenotools and its linker library,
# libarchive, every crate linked into libfaceship_front.so (android/front's Cargo.lock) and
# every library in the release runtime classpath. Each text comes from the pinned source the build
# uses, so run it after fetch-sdl.sh, build-front.sh and build-adrenotools.sh (before
# assembleRelease). The output is committed: same inputs, same files. Needs python3 and cargo.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
python3 -I "$HERE/scripts/notices.py" \
  --android "$HERE" \
  --texts "$HERE/scripts/license-texts" \
  --out "$HERE/app/src/main/assets/licenses"
echo "Notices in app/src/main/assets/licenses ($(wc -l < "$HERE/app/src/main/assets/licenses/index.tsv" | tr -d ' ') components)"
