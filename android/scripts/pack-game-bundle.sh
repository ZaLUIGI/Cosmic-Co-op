#!/bin/sh
# Zips a built game into the bundle the app imports, faceship-game-<game ID>-c<contract>.zip:
# manifest.json (first, so a reader finds it at once), lib/arm64-v8a/libmain.so, extracted/ and,
# with --hd-pack, hd/pack/. Stored, not compressed: the game's files are compressed already.
# make-game-bundle.sh runs it; it can also be run alone on a game built before.
#
#   pack-game-bundle.sh --extracted <dir> --library <libmain.so> --out <dir> --made-by <text>
#                       [--hd-pack <dir>]
#
# The game ID is read from extracted/sys/boot.bin and the contract from the library's exported
# faceship_contract_v<N> (game/app/src/android.rs). Prints the zip's path last.
set -eu

die() {
  echo "pack-game-bundle: $*" >&2
  exit 1
}

EXTRACTED=
LIBRARY=
HD_PACK=
OUT=
MADE_BY=
while [ $# -gt 0 ]; do
  case "$1" in
    --extracted) EXTRACTED=${2:?--extracted needs a folder}; shift 2 ;;
    --library) LIBRARY=${2:?--library needs a file}; shift 2 ;;
    --hd-pack) HD_PACK=${2:?--hd-pack needs a folder}; shift 2 ;;
    --out) OUT=${2:?--out needs a folder}; shift 2 ;;
    --made-by) MADE_BY=${2:?--made-by needs text}; shift 2 ;;
    *) die "unknown option $1" ;;
  esac
done
[ -n "$EXTRACTED" ] && [ -n "$LIBRARY" ] && [ -n "$OUT" ] && [ -n "$MADE_BY" ] ||
  die "usage: pack-game-bundle.sh --extracted <dir> --library <libmain.so> --out <dir> --made-by <text> [--hd-pack <dir>]"
[ -f "$EXTRACTED/sys/boot.bin" ] || die "$EXTRACTED has no sys/boot.bin: not an extracted game"
[ -f "$LIBRARY" ] || die "no library at $LIBRARY"
[ -z "$HD_PACK" ] || [ -d "$HD_PACK" ] || die "no HD pack at $HD_PACK"
[ -d "$OUT" ] || die "no folder $OUT"
command -v zip >/dev/null 2>&1 || die "needs zip (macOS has it; on Linux install the zip package)"
case "$MADE_BY" in *[\"\\]*) die "--made-by can't hold quotes or backslashes" ;; esac

EXTRACTED=$(cd "$EXTRACTED" && pwd -P)
GAME_ID=$(dd if="$EXTRACTED/sys/boot.bin" bs=1 count=6 2>/dev/null | LC_ALL=C tr -d '\000')
echo "$GAME_ID" | LC_ALL=C grep -Eq '^[A-Z0-9]{6}$' || die "boot.bin's game ID '$GAME_ID' isn't one"

nm_tool() {
  # (In a shell of its own: it ends the script that reads it where there is no NDK.)
  BIN=$( (. "$(dirname "$0")/../ndk.sh" && echo "$NDK_BIN") 2>/dev/null || true)
  [ -n "$BIN" ] && [ -x "$BIN/llvm-nm" ] && { echo "$BIN/llvm-nm"; return; }
  command -v llvm-nm || command -v nm || die "needs nm (the Android NDK's llvm-nm, or binutils)"
}
NM=$(nm_tool)
STAMPS=$("$NM" -D --defined-only "$LIBRARY" 2>/dev/null | awk '{print $NF}' | grep -E '^faceship_contract_v[0-9]+$' || true)
[ -n "$STAMPS" ] || die "$LIBRARY exports no faceship_contract_v<N>: build it with android/build-game.sh"
[ "$(echo "$STAMPS" | wc -l | tr -d ' ')" = 1 ] || die "$LIBRARY exports more than one contract: $STAMPS"
CONTRACT=${STAMPS#faceship_contract_v}

if command -v sha256sum >/dev/null 2>&1; then
  SHA=$(sha256sum "$LIBRARY" | cut -d' ' -f1)
else
  SHA=$(shasum -a 256 "$LIBRARY" | cut -d' ' -f1)
fi

NAME="faceship-game-$GAME_ID-c$CONTRACT.zip"
STAGE=$(mktemp -d "$OUT/.pack.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/lib/arm64-v8a"
cp "$LIBRARY" "$STAGE/lib/arm64-v8a/libmain.so"
# Links, not copies: zip stores what they point to.
mkdir -p "$STAGE/extracted/cosmic"
for part in "$EXTRACTED"/*; do ln -s "$part" "$STAGE/extracted/"; done
# The characters and the loading screen's pictures go in with the game's files.
ROOT=$(cd "$(dirname "$0")/../.." && pwd -P)
for part in costumes loading; do
  [ ! -d "$ROOT/$part" ] || ln -s "$ROOT/$part" "$STAGE/extracted/cosmic/$part"
done
if [ -n "$HD_PACK" ]; then
  mkdir -p "$STAGE/hd"
  ln -s "$(cd "$HD_PACK" && pwd -P)" "$STAGE/hd/pack"
  HD_JSON='"hd/pack/"'
else
  HD_JSON=null
fi
cat > "$STAGE/manifest.json" <<EOF
{"format":1,"game_id":"$GAME_ID","contract":$CONTRACT,"library":"lib/arm64-v8a/libmain.so","library_sha256":"$SHA","extracted":"extracted/","hd":$HD_JSON,"made_by":"$MADE_BY"}
EOF

PARTS="lib extracted"
[ -z "$HD_PACK" ] || PARTS="$PARTS hd"
(
  cd "$STAGE"
  zip -q -0 -X bundle.zip manifest.json
  # shellcheck disable=SC2086
  zip -q -0 -X -r bundle.zip $PARTS -x '*.DS_Store'
)
mv "$STAGE/bundle.zip" "$OUT/$NAME"
echo "$OUT/$NAME"
