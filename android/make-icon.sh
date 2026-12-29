#!/bin/sh
# The app's launcher icon: the launcher's picture of the ship, drawn from your game files (so it is
# made here and never committed), at each of Android's densities in app/icon-from-game. Without it
# the app has FaceShip's star. Only local builds use it: a build with -Pfaceship.shared=true
# leaves it out. Needs the launcher built (`sb4 build`) and, for the resizing, macOS's sips or
# ImageMagick. With the HD texture pack built, the ship comes from the pack's sharper copy.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(dirname "$HERE")
GAME=${1:-$ROOT/extracted}
OUT="$HERE/app/icon-from-game"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
"$ROOT/target/release/sb4-launcher" --write-icon "$GAME" "$WORK/ship.png" >/dev/null
for pair in mdpi:48 hdpi:72 xhdpi:96 xxhdpi:144 xxxhdpi:192; do
  density=${pair%%:*}
  size=${pair##*:}
  mkdir -p "$OUT/mipmap-$density"
  if command -v sips >/dev/null 2>&1; then
    sips -z "$size" "$size" "$WORK/ship.png" --out "$OUT/mipmap-$density/ic_launcher.png" >/dev/null
  else
    magick "$WORK/ship.png" -resize "${size}x${size}" "$OUT/mipmap-$density/ic_launcher.png"
  fi
done
# Older runs also wrote Home's ship here; drop it so it no longer goes into the APK.
rm -rf "$OUT/drawable-nodpi"
echo "the ship icon in app/icon-from-game"
