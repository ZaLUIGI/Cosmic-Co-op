#!/bin/bash
# Performance runs for PERF_PLAN.md. Each case is a solo game on a fresh copy of
# build/menu_test/a/saves (--profile save-0001), warped straight into a stage (G2C_WARP), standing
# still, in a 1920x1080 window off every screen (G2C_WINDOW_POS=-8000,60), Discord status off and
# G2C_GUI_STATS on. After WARMUP seconds it measures MEASURE seconds, then prints one table:
#   VI frames a second; work in ms a second (guest CPU, guest waiting on GX, of that the wait at the
#   slice limit, GX parse, render thread, GPU wait), the median of the 3-second windows;
#   frame times over the whole measured part (average, 1% and 0.1% lows, worst, frames over 20 ms);
#   and a frame: JIT exits, hook calls, interpreter fallbacks, gather-pipe writes.
# The slow-PC cases pin the game to 4 efficiency cores and use the integrated GPU (G2C_GPU_LOW_POWER=1).
#
#   tools/perf_run.sh [label]                 every case; results in build/perf/<label>/
#   CASES="haunty-1x slow-haunty-1x" tools/perf_run.sh [label]   (some of them; names below)
#   G2C_EXE=<exe> (default build/bin_mem2/Galaxy2Coop.exe), WARMUP=18, MEASURE=30 (seconds),
#   REPEAT=2 (each case that many times, windows and frames pooled), SLOW=0 (no slow-PC cases)
#   ENV_ALL="G2C_X=1 G2C_Y=2" (more environment for every case)
#   G2C_EXE="<before.exe>;<after.exe>" compares builds: each case runs each build in turn, so other
#   load on the PC falls on both alike; the table has a row per case and build (named by its file).
#   "<exe>|G2C_X=0 ..." gives that build more environment (a copy under another name, to compare an
#   exe with one of its switches).
#   Copies of the exe must sit next to the original (same folder: data, game_data, dxcompiler.dll).
#
# Cases: starship, haunty (GhostConveyorGalaxy:2), starshine (TropicalResortGalaxy:1), supermassive
# (BigGalaxy:1), each -1x and -4x; slow-haunty-1x, slow-starshine-1x.
# The summary is also written to build/perf/<label>/summary.md. Windows (Git Bash), with Python.
set -u
REPO="$(cd "$(dirname "$0")/.." && pwd)"
LABEL="${1:-$(date +%m%d-%H%M%S)}"
OUT="$REPO/build/perf/$LABEL"
IFS=';' read -ra EXES <<< "${G2C_EXE:-$REPO/build/bin_mem2/Galaxy2Coop.exe}"
declare -A EXENV  # an entry "<exe>|VAR=v ..." runs that build with more environment
for i in "${!EXES[@]}"; do
    x="${EXES[$i]}"; EXES[$i]="$(realpath "${x%%|*}")"
    [[ "$x" == *"|"* ]] && EXENV[${EXES[$i]}]="${x#*|}"
done
WARMUP="${WARMUP:-18}" MEASURE="${MEASURE:-30}" REPEAT="${REPEAT:-1}"
SAVES="$REPO/build/menu_test/a/saves"
ALL="starship-1x starship-4x haunty-1x haunty-4x starshine-1x starshine-4x supermassive-1x supermassive-4x"
[ "${SLOW:-1}" != 0 ] && ALL="$ALL slow-haunty-1x slow-starshine-1x"
CASES="${CASES:-$ALL}"
mkdir -p "$OUT"
[ -d "$SAVES" ] || { echo "no $SAVES"; exit 1; }
exe_label() { local b; b="$(basename "$1" .exe)"; echo "${b#Galaxy2Coop}" | sed 's/^[-_]//; s/^$/exe/'; }

# The efficiency cores (Windows' lowest efficiency class), the first 4 of them, as an affinity mask.
ecores() {
    powershell -NoProfile -Command '
$src = "using System; using System.Runtime.InteropServices; public static class CpuSets {
  [DllImport(\"kernel32.dll\")] static extern bool GetSystemCpuSetInformation(IntPtr i, uint l, out uint r, IntPtr p, uint f);
  public static long Mask(int n) { uint len; GetSystemCpuSetInformation(IntPtr.Zero, 0, out len, IntPtr.Zero, 0);
    IntPtr b = Marshal.AllocHGlobal((int)len); GetSystemCpuSetInformation(b, len, out len, IntPtr.Zero, 0);
    int min = 255, max = 0; for (int o = 0; o < len; o += Marshal.ReadInt32(b, o)) { int e = Marshal.ReadByte(b, o + 18); min = Math.Min(min, e); max = Math.Max(max, e); }
    long m = 0; int c = 0; for (int o = 0; o < len && c < n; o += Marshal.ReadInt32(b, o)) {
      if (Marshal.ReadByte(b, o + 18) == min && min != max) { m |= 1L << Marshal.ReadByte(b, o + 14); c++; } }
    return m; } }"
Add-Type -TypeDefinition $src; [CpuSets]::Mask(4)' 2>/dev/null | tr -d '\r'
}
SLOW_MASK=""

run_case() {  # case name, exe, run folder
    local name=$1 exe=$2 D=$3 stage res slow=""
    case "$name" in
        slow-*) slow=1; name="${name#slow-}" ;;
    esac
    res="${name##*-}"
    case "${name%-*}" in
        starship) stage=Starship ;;
        haunty) stage=GhostConveyorGalaxy:2 ;;
        starshine) stage=TropicalResortGalaxy:1 ;;
        supermassive) stage=BigGalaxy:1 ;;
        *) echo "unknown case $1"; return 1 ;;
    esac
    rm -rf "$D" && mkdir -p "$D" && cp -r "$SAVES" "$D/saves"
    printf "window_mode=windowed\ndiscord_status=0\ncheck_updates=0\npause_unfocused=off\nresolution=%s\n" "$res" > "$D/settings.ini"
    local extra=()
    [ -n "$slow" ] && extra=(G2C_GPU_LOW_POWER=1)
    [ -n "${ENV_ALL:-}" ] && read -ra more <<< "$ENV_ALL" && extra+=("${more[@]}")
    [ -n "${EXENV[$exe]:-}" ] && read -ra more <<< "${EXENV[$exe]}" && extra+=("${more[@]}")
    cd "$D" || return 1
    env G2C_MUTE=1 "${extra[@]}" G2C_SAVES_DIR="$(cygpath -w "$D/saves")" G2C_SETTINGS="$(cygpath -w "$D/settings.ini")" \
        G2C_WINDOW_SIZE=1920x1080 G2C_WINDOW_POS=-8000,60 G2C_IGNORE_MOUSE=1 G2C_NO_CRASH_BOX=1 G2C_GUI_STATS=1 \
        G2C_FRAME_TIMES="$(cygpath -w "$D/frames.txt")" G2C_LOG_FILE="$(cygpath -w "$D/game.log")" G2C_WARP="$stage" \
        "$exe" --profile save-0001 > "$D/out.log" 2>&1 &
    local pid=$! wpid
    cd "$REPO"
    sleep 1
    # the game's own Windows process id (stopped by it at the end, never by name)
    wpid=""
    for t in 1 2 3 4 5; do wpid="$(cat "/proc/$pid/winpid" 2>/dev/null)" && [ -n "$wpid" ] && break; sleep 1; done
    echo "$wpid" > "$D/pid"
    if [ -n "$slow" ] && [ -n "$wpid" ]; then
        [ -n "$SLOW_MASK" ] || SLOW_MASK="$(ecores)"
        [ -n "$SLOW_MASK" ] && [ "$SLOW_MASK" != 0 ] || SLOW_MASK=$((0xF000))
        powershell -NoProfile -Command "(Get-Process -Id $wpid).ProcessorAffinity = $SLOW_MASK" > /dev/null
    fi
    sleep $((WARMUP + MEASURE + 3))
    if [ -n "$wpid" ]; then powershell -NoProfile -Command "Stop-Process -Id $wpid -Force -ErrorAction SilentlyContinue" > /dev/null; else kill -9 "$pid" 2>/dev/null; fi
    wait "$pid" 2>/dev/null
    sleep 2
}

LABELS=""
for e in "${EXES[@]}"; do LABELS="$LABELS $(exe_label "$e")"; done
for c in $CASES; do
    for r in $(seq 1 "$REPEAT"); do
        for e in "${EXES[@]}"; do
            l="$(exe_label "$e")"
            echo "[perf] $c, $l ($r of $REPEAT)"
            run_case "$c" "$e" "$OUT/$c.$l.$r"
        done
    done
done

BUILDS=""
for e in "${EXES[@]}"; do BUILDS="$BUILDS $e${EXENV[$e]:+ (${EXENV[$e]})}"; done
python - "$OUT" "$WARMUP" "$MEASURE" "$CASES" "$REPEAT" "$LABELS" "${BUILDS# }" <<'PY'
import math, os, re, statistics, sys
out, warmup, measure, cases, repeat = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4].split(), int(sys.argv[5])
labels, exes = sys.argv[6].split(), sys.argv[7]
skip, keep = (warmup + 2) // 3, measure // 3
num = r"([-0-9.]+)"
def windows(text):
    # one window per "[gui] <x> VI frames/s" line, with the lines that follow it
    parts = re.split(r"(?m)^(?=\[gui\] [0-9.]+ VI frames/s)", text)
    return [p for p in parts if p.startswith("[gui]")]
def grab(w, pat, n=1):
    m = re.search(pat, w)
    return [float(x) for x in m.groups()[:n]] if m else [float("nan")] * n
rows = []
for c in cases:
    for l in labels:
        vi, guest, wait, cap, parse, render, gpu = [], [], [], [], [], [], []
        exits, hooks, fb, gw = [], [], [], []
        frames, used = [], 0
        for r in range(1, repeat + 1):
            d = os.path.join(out, f"{c}.{l}.{r}")
            try:
                text = open(os.path.join(d, "out.log"), encoding="utf-8", errors="replace").read()
                ft = [float(x) for x in open(os.path.join(d, "frames.txt")).read().split()]
            except OSError:
                continue
            offset = 0
            for i, w in enumerate(windows(text)):
                n = grab(w, r"\[gui\] frame times: .*\((\d+) frames\)")[0]
                n = 0 if n != n else int(n)
                if skip <= i < skip + keep:
                    used += 1
                    vi.append(grab(w, r"\[gui\] " + num + " VI frames/s")[0])
                    g = grab(w, r"guest " + num + r" ms, waiting for the render thread \(two frames ahead\) " + num + r" ms, GX parse " + num + r" ms, render thread " + num + r" ms, GPU wait " + num, 5)
                    guest.append(g[0]); wait.append(g[1]); parse.append(g[2]); render.append(g[3]); gpu.append(g[4])
                    cap.append(grab(w, r"guest (?:two slices ahead of|ahead of) the parser " + num)[0])
                    a = grab(w, r"\[gui\] a frame: " + num + r" JIT exits .*?, " + num + r" hook calls, " + num + r" interpreter fallbacks, .*?, " + num + r" gather-pipe writes", 4)
                    exits.append(a[0]); hooks.append(a[1]); fb.append(a[2]); gw.append(a[3])
                    frames += ft[offset:offset + n]
                offset += n
        good = lambda v: [x for x in v if x == x]
        med = lambda v: statistics.median(good(v)) if good(v) else float("nan")
        if frames:
            f = sorted(frames)
            pct = lambda p: f[min(len(f) - 1, max(0, math.ceil(p * len(f) - 1e-9) - 1))]
            avg, p99, p999, worst = sum(f) / len(f), pct(0.99), pct(0.999), f[-1]
            over = 100.0 * sum(1 for x in f if x > 20.0) / len(f)
        else:
            avg = p99 = p999 = worst = over = float("nan")
        name = c if len(labels) == 1 else f"{c} {l}"
        rows.append((name, med(vi), med(guest), med(wait), med(cap), med(parse), med(render), med(gpu), avg, p99, p999, worst, over,
                     med(exits), med(hooks), med(fb), med(gw), used, len(frames)))
hdr = ("| Case | VI/s | Guest | Guest waits | (at slice limit) | GX parse | Render | GPU wait | Frame avg | 1% low | 0.1% low | Worst | >20 ms "
       "| JIT exits | Hook calls | Fallbacks | GP writes | Windows | Frames |")
lines = [f"Builds: {exes}; {warmup} s warm-up, {measure} s measured, {repeat} run(s) a case. Work in ms a second (median of 3 s windows); "
         "frame times in ms over every measured frame; the last six columns a frame, then what was measured.", "", hdr, "|" + "---|" * (hdr.count("|") - 1)]
fmt = lambda x, d=0: "-" if x != x else f"{x:.{d}f}"
for r in rows:
    lines.append("| " + " | ".join([r[0], fmt(r[1], 1)] + [fmt(x) for x in r[2:8]] + [fmt(x, 1) for x in r[8:12]] + [fmt(r[12], 1) + "%"] +
                                    [fmt(x) for x in r[13:17]] + [str(r[17]), str(r[18])]) + " |")
text = "\n".join(lines)
print(text)
open(os.path.join(out, "summary.md"), "w").write(text + "\n")
PY
