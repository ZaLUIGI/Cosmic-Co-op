#!/bin/sh
# One command on the computer makes the game bundle the app imports, from your own disc:
#
#   android/make-game-bundle.sh <disc image | extracted folder> [--common-key <file>] [--hd] [--out <dir>]
#
# It extracts the disc (`sb4 extract`; WIA and RVZ need no key, ISO, WBFS and CISO need the
# Wii's common key as a file), recompiles it into game/code (`sb4 recompile`, replacing what is
# there), builds libmain.so (build-game.sh), with --hd makes or finishes the HD pack in hd/pack
# (`sb4 hd-pack`, about 50 minutes on a fast graphics card), then zips it all with
# scripts/pack-game-bundle.sh into <out>/faceship-game-<game ID>-c<contract>.zip.
# For macOS and Linux; `sb4 android` makes the same zip on every system, from a game that is
# extracted already.
# The bundle is made from your disc: keep it on your own devices. It is written outside this
# checkout (default "Cosmic Co-op phone file" in the home folder) and never inside it.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd -P)
ROOT=$(dirname "$HERE")
APP_ID=io.github.zaluigi.cosmiccoopr

die() {
  echo "make-game-bundle: $*" >&2
  exit 1
}

usage="usage: android/make-game-bundle.sh <disc image | extracted folder> [--common-key <file>] [--hd] [--out <dir>]"
DISC=
KEY=
HD=0
OUT="$HOME/Cosmic Co-op phone file"
while [ $# -gt 0 ]; do
  case "$1" in
    --common-key) KEY=${2:?--common-key needs a file}; shift 2 ;;
    --hd) HD=1; shift ;;
    --out) OUT=${2:?--out needs a folder}; shift 2 ;;
    -h | --help) echo "$usage"; exit 0 ;;
    -*) die "unknown option $1
$usage" ;;
    *) [ -z "$DISC" ] || die "one disc image at a time
$usage"; DISC=$1; shift ;;
  esac
done
[ -n "$DISC" ] || die "$usage"
[ -e "$DISC" ] || die "no disc image or folder at $DISC"
[ -z "$KEY" ] || [ -f "$KEY" ] || die "no common key file at $KEY"

CREATED=0
[ -d "$OUT" ] || { mkdir -p "$OUT"; CREATED=1; }
OUT=$(cd "$OUT" && pwd -P)
case "$OUT/" in
  "$ROOT"/*)
    [ "$CREATED" = 0 ] || rmdir "$OUT" 2>/dev/null || true
    die "--out $OUT is inside the checkout; the bundle holds the game, so it goes outside it" ;;
esac

VERSION=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$ROOT/Cargo.toml" | head -1)
[ -n "$VERSION" ] || die "no version in Cargo.toml"

SB4="$ROOT/target/release/sb4"
# (Always: one from before the checkout was updated would recompile the game for the old crates.
# It takes a moment where nothing changed.)
echo "Building the sb4 tools"
(cd "$ROOT" && cargo build --release -p sb4)

WORK=$(mktemp -d "$OUT/.work.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

if [ -d "$DISC" ]; then
  EXTRACTED=$(cd "$DISC" && pwd -P)
else
  EXTRACTED="$WORK/extracted"
  echo "Extracting $DISC"
  if [ -n "$KEY" ]; then
    "$SB4" extract "$DISC" --common-key "$KEY" --out "$EXTRACTED"
  else
    "$SB4" extract "$DISC" --out "$EXTRACTED"
  fi
fi
[ -f "$EXTRACTED/sys/boot.bin" ] || die "$EXTRACTED has no sys/boot.bin: not an extracted game"

echo "Recompiling into game/code"
(cd "$ROOT" && "$SB4" recompile "$EXTRACTED")
echo "Building libmain.so"
sh "$HERE/build-game.sh"

pack() {
  sh "$HERE/scripts/pack-game-bundle.sh" --extracted "$EXTRACTED" \
    --library "$HERE/app/src/main/jniLibs/arm64-v8a/libmain.so" --out "$OUT" \
    --made-by "make-game-bundle.sh $VERSION" "$@"
}
if [ "$HD" = 1 ]; then
  echo "Making the HD pack"
  (cd "$ROOT" && "$SB4" hd-pack "$EXTRACTED")
  BUNDLE=$(pack --hd-pack "$ROOT/hd/pack")
else
  BUNDLE=$(pack)
fi

echo
echo "Done: $BUNDLE"
echo "It is made from your disc: keep it on your own devices."
echo "Copy it to the device and choose it in the app (Game Files, Import Game Bundle), or, with the"
echo "device connected and the app started once, put it in the app's folder and choose the same:"
echo "  adb push \"$BUNDLE\" /sdcard/Android/data/$APP_ID/files/import/"
