#!/bin/bash
# Frame-dump check for speed work: runs builds on the same stages with G2C_DUMP_FRAMES (a picture
# every EVERY pictures; dumps keep GX parsing on the game thread) and specialised shaders off
# (G2C_TEV_SPEC=0, so no picture depends on when a background compile finishes) and CPU reads of the
# picture fixed (G2C_PEEK_CONST=1: otherwise what a read sees depends on how far the render thread has
# got, and the game can take another path from there), then compares the
# pictures the builds wrote, file by file. Same setup as tools/perf_run.sh: solo on a copy of
# build/menu_test/a/saves (--profile save-0001), warped in with G2C_WARP, a 1920x1080 window off every
# screen, Discord status off.
#
#   G2C_EXE="<before.exe>;<after.exe>" tools/frame_check.sh [label]     results in build/perf/<label>/
#   ("<exe>|G2C_X=0 ...": that build with more environment, as in tools/perf_run.sh)
#   STAGES="GhostConveyorGalaxy:2 BigGalaxy:1 TropicalResortGalaxy:1" SECS=70 EVERY=200 RES=1x
#   (copies of the exe must sit next to the original: data, game_data, dxcompiler.dll)
# Prints, per stage, how many pictures both builds wrote and how many differ. Windows (Git Bash).
set -u
REPO="$(cd "$(dirname "$0")/.." && pwd)"
LABEL="${1:-frames-$(date +%m%d-%H%M%S)}"
OUT="$REPO/build/perf/$LABEL"
IFS=';' read -ra EXES <<< "${G2C_EXE:-$REPO/build/bin_mem2/Galaxy2Coop.exe}"
declare -A EXENV  # an entry "<exe>|VAR=v ..." runs that build with more environment
for i in "${!EXES[@]}"; do
    x="${EXES[$i]}"; EXES[$i]="$(realpath "${x%%|*}")"
    [[ "$x" == *"|"* ]] && EXENV[${EXES[$i]}]="${x#*|}"
done
STAGES="${STAGES:-GhostConveyorGalaxy:2 BigGalaxy:1 TropicalResortGalaxy:1}"
SECS="${SECS:-70}" EVERY="${EVERY:-200}" RES="${RES:-1x}"
SAVES="$REPO/build/menu_test/a/saves"
mkdir -p "$OUT"
label() { local b; b="$(basename "$1" .exe)"; echo "${b#Galaxy2Coop}" | sed 's/^[-_]//; s/^$/exe/'; }
for st in $STAGES; do
    for e in "${EXES[@]}"; do
        D="$OUT/${st//:/-}.$(label "$e")"
        rm -rf "$D" && mkdir -p "$D/frames" && cp -r "$SAVES" "$D/saves"
        printf "window_mode=windowed\ndiscord_status=0\ncheck_updates=0\npause_unfocused=off\nresolution=%s\n" "$RES" > "$D/settings.ini"
        echo "[frames] $st, $(label "$e")"
        cd "$D" || exit 1
        env G2C_MUTE=1 G2C_SAVES_DIR="$(cygpath -w "$D/saves")" G2C_SETTINGS="$(cygpath -w "$D/settings.ini")" G2C_WINDOW_SIZE=1920x1080 \
            G2C_WINDOW_POS=-8000,60 G2C_IGNORE_MOUSE=1 G2C_NO_CRASH_BOX=1 G2C_TEV_SPEC=0 G2C_PEEK_CONST=1 G2C_DUMP_FRAMES="$(cygpath -w "$D/frames")" \
            G2C_DUMP_EVERY="$EVERY" G2C_WARP="$st" ${ENV_ALL:-} ${EXENV[$e]:-} "$e" --profile save-0001 > "$D/out.log" 2>&1 &
        pid=$!
        cd "$REPO"
        sleep 1
        wpid=""
        for t in 1 2 3 4 5; do wpid="$(cat "/proc/$pid/winpid" 2>/dev/null)" && [ -n "$wpid" ] && break; sleep 1; done
        sleep "$SECS"
        # stop this copy only (by its process id; the shell's own handle on it if the Windows one is unknown)
        if [ -n "$wpid" ]; then powershell -NoProfile -Command "Stop-Process -Id $wpid -Force -ErrorAction SilentlyContinue" > /dev/null; else kill -9 "$pid" 2>/dev/null; fi
        wait "$pid" 2>/dev/null
        sleep 2
    done
done
python - "$OUT" "$STAGES" "${EXES[@]}" <<'PY'
import hashlib, os, sys
out, stages, exes = sys.argv[1], sys.argv[2].split(), sys.argv[3:]
def label(e):
    b = os.path.splitext(os.path.basename(e))[0][len("Galaxy2Coop"):].lstrip("-_")
    return b or "exe"
labels = [label(e) for e in exes]
bad = none = 0
for st in stages:
    dirs = [os.path.join(out, f"{st.replace(':', '-')}.{l}", "frames") for l in labels]
    sets = [set(os.listdir(d)) if os.path.isdir(d) else set() for d in dirs]
    common = sorted(set.intersection(*sets)) if sets else []
    h = lambda p: hashlib.sha1(open(p, "rb").read()).hexdigest()
    differ = [f for f in common if len({h(os.path.join(d, f)) for d in dirs}) > 1]
    bad += len(differ)
    none += not common
    print(f"{st}: {len(common)} pictures in common ({', '.join(f'{l} {len(s)}' for l, s in zip(labels, sets))}), {len(differ)} differ"
          + (": " + " ".join(differ[:12]) if differ else ""))
print(f"frames: {bad} differ" if bad else "frames: nothing to compare" if none == len(stages) else
      "frames: identical" + (f" (no pictures on {none} stage(s))" if none else ""))
PY
