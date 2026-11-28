#!/bin/bash
# Yoshi colour check: for each Yoshi colour, two copies of the game (tools/coop_loopback_test.sh)
# with a Mario host watching a Yoshi guest of that colour, the guest's puppet turned to face the
# host's camera (G2C_COOP_TURN). Writes <work>/checkup/yoshi_colours.png: one tile per colour, from
# the host's view, labelled, and lists who showed each guest (their puppet or a spare).
#
#   tools/coop_yoshi_colours.sh [work folder] [colours...]
set -u
REPO="$(cd "$(dirname "$0")/.." && pwd)"
W="${1:-$REPO/build/coop_test}"
shift || true
COLOURS="${*:-green red blue yellow pink light_blue purple orange black white fire cyan olive}"
mkdir -p "$W/checkup"
LIST=""
for c in $COLOURS; do
    G2C_COOP_TURN=180 CHAR_A=mario CHAR_B=yoshi QOL_B="yoshi_color=$c" WIN_SIZE=1280x720 bash "$REPO/tools/coop_loopback_test.sh" "$W" 100 > /dev/null 2>&1
    run=$(ls -t "$W/a" | grep '^shots' | head -1)
    echo "== $c ($run)"
    grep -hE "shown by|\[guest\]" "$W/a/game${run#shots}.log" "$W"/*/out"${run#shots}".log 2>/dev/null | sort -u
    LIST="$LIST $c:$run"
done
python - "$W" $LIST <<'PY'
import sys
from pathlib import Path
from PIL import Image, ImageDraw
w = Path(sys.argv[1])
tiles = []
for item in sys.argv[2:]:
    colour, run = item.split(":")
    shot = w / "a" / run / "shot_0078.0.png"
    if not shot.exists():
        continue
    im = Image.open(shot).convert("RGB").crop((250, 220, 530, 480)).resize((280, 260))
    ImageDraw.Draw(im).text((6, 4), colour, fill=(255, 255, 255))
    tiles.append(im)
cols = 5
out = Image.new("RGB", (280 * cols, 260 * ((len(tiles) + cols - 1) // cols)))
for i, t in enumerate(tiles):
    out.paste(t, ((i % cols) * 280, (i // cols) * 260))
out.save(w / "checkup" / "yoshi_colours.png")
print(len(tiles), "tiles")
PY
