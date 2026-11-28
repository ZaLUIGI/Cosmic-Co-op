#!/bin/bash
# Puppet check-up: for each playable character, two copies of the game (tools/coop_loopback_test.sh)
# with that character hosting and moving, and a Mario guest watching. Writes, per character,
# <work>/checkup/<character>.png: the host's own view (left, its real model) beside the guest's view
# of its puppet (right), at the same moments.
#
#   tools/coop_model_checkup.sh [work folder] [characters...]
set -u
REPO="$(cd "$(dirname "$0")/.." && pwd)"
W="${1:-$REPO/build/coop_test}"
shift || true
CHARS="${*:-mario luigi wario waluigi toad cosmic peach rosalina chimp yoshi daisy}"
mkdir -p "$W/checkup"
for c in $CHARS; do
    echo "== $c"
    CHAR_A=$c CHAR_B=mario WIN_SIZE=1280x720 bash "$REPO/tools/coop_loopback_test.sh" "$W" 100 > /dev/null 2>&1
    run=$(ls -t "$W/a" | grep '^shots' | head -1)
    python - "$W" "$run" "$c" <<'PY'
import sys
from pathlib import Path
from PIL import Image
w, run, c = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
rows = []
for s in ("0066", "0078", "0095"):
    a, b = w / "a" / run / f"shot_{s}.0.png", w / "b" / run / f"shot_{s}.0.png"
    if a.exists() and b.exists():
        rows.append((Image.open(a).convert("RGB").resize((960, 540)), Image.open(b).convert("RGB").resize((960, 540))))
if rows:
    out = Image.new("RGB", (1920, 540 * len(rows)))
    for i, (a, b) in enumerate(rows):
        out.paste(a, (0, 540 * i)), out.paste(b, (960, 540 * i))
    out.save(w / "checkup" / f"{c}.png")
print(c, len(rows), "rows")
PY
    for who in a b; do grep -h "\[guest\]" "$W/$who/out${run#shots}.log" 2>/dev/null; done
    grep -hE "not shown|not made|not here" "$W/b/game${run#shots}.log" 2>/dev/null | sort -u | head -5
done
ls "$W"/a/crashes "$W"/b/crashes 2>/dev/null
