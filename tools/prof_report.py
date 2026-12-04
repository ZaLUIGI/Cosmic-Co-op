"""Where the guest thread's time goes, from a G2C_PROF_SAMPLE file (runtime/sampler.hpp).

    python tools/prof_report.py <samples.txt> [build_mem2/Galaxy2Coop.map] [top]

Guest functions (compiled code, by the block's function), the compiled code's shared entry and exit,
functions of the executable (named with the linker's map: functions inlined by the optimiser are
counted in the one they were inlined into) and other modules, then totals by kind; under memcpy and
the like, the functions that called them. Shares are of the busy samples: those in ntdll.dll are
mostly the thread waiting (for the GX parser, the render thread, the next VI frame) and are only
counted on their own line.
"""
import bisect
import re
import sys
from collections import Counter
from pathlib import Path


def load_map(path):
    text = Path(path).read_text(errors="replace")
    base = 0x140000000
    m = re.search(r"Preferred load address is ([0-9a-fA-F]+)", text)
    if m:
        base = int(m.group(1), 16)
    syms = []
    for line in text.splitlines():
        parts = line.split()
        if len(parts) >= 3 and re.fullmatch(r"[0-9a-fA-F]{4}:[0-9a-fA-F]{8}", parts[0]) and re.fullmatch(r"[0-9a-fA-F]{16}", parts[2]):
            va = int(parts[2], 16)
            if va >= base:
                syms.append((va - base, parts[1]))
    syms.sort()
    return syms


def undecorate(name):
    try:
        import ctypes
        buf = ctypes.create_string_buffer(1024)
        if ctypes.windll.dbghelp.UnDecorateSymbolName(name.encode(), buf, 1024, 0x1000):
            return buf.value.decode(errors="replace")
    except Exception:
        pass
    return name


def main():
    samples = Path(sys.argv[1]).read_text(errors="replace").splitlines()
    mp = sys.argv[2] if len(sys.argv) > 2 else "build_mem2/Galaxy2Coop.map"
    top = int(sys.argv[3]) if len(sys.argv) > 3 else 40
    syms = load_map(mp)
    addrs = [a for a, _ in syms]
    total = int(samples[0].split("\t")[0])
    def name(off):
        i = bisect.bisect_right(addrs, off) - 1
        return undecorate(syms[i][1]) if i >= 0 else f"+0x{off:X}"

    rows, kinds, callers = Counter(), Counter(), {}
    for line in samples[1:]:
        n, kind, what = line.split("\t", 2)
        n = int(n)
        if kind == "C":  # where the stack top points, for a sample in the executable (not in the total)
            ip, ret = what.split("\t")
            callers.setdefault(name(int(ip[1:], 16)), Counter())[name(int(ret[1:], 16))] += n
            continue
        if kind == "N":
            what = name(int(what[1:], 16))
        label = {"G": "guest", "J": "jit", "N": "native", "M": "module", "?": "?"}.get(kind, kind)
        rows[(label, what)] += n
        kinds[label] += n
    wait = rows.pop(("module", "ntdll.dll"), 0)
    kinds["module"] -= wait
    busy = max(total - wait, 1)
    print(f"{total} samples, {100 * wait / max(total, 1):.1f}% waiting (ntdll.dll); shares of the other {busy}:")
    for (label, what), n in rows.most_common(top):
        print(f"{100 * n / busy:5.1f}%  {label:6}  {what}")
        if label == "native" and re.match(r"(memcpy|memmove|memset|memcmp|strlen)", what) and what in callers:
            for who, m in callers[what].most_common(4):  # the stack top is the return address in these
                print(f"{'':15}{100 * m / busy:5.1f}%  from {who}")
    print()
    for label, n in kinds.most_common():
        print(f"{100 * n / busy:5.1f}%  {label}")


if __name__ == "__main__":
    main()
