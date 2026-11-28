"""Names the Galaxy2Coop.exe offsets in a crash report (src/crash_report.cpp) with the linker's map file.

    python tools/symbolize_crash.py <crash-....txt> [build/Galaxy2Coop.map]

The map comes from the same build as the executable that crashed (the build writes it to
build/Galaxy2Coop.map). Functions inlined by the optimiser don't appear: an offset is named after
the function it was inlined into.
"""
import bisect
import re
import sys
from pathlib import Path


def load_map(path):
    text = Path(path).read_text(errors="replace")
    base = 0x140000000
    m = re.search(r"Preferred load address is ([0-9a-fA-F]+)", text)
    if m:
        base = int(m.group(1), 16)
    syms = []
    for line in text.splitlines():
        # " 0001:00012340       ?foo@@YAXXZ                0000000140013340 f   obj.obj"
        parts = line.split()
        if len(parts) >= 3 and re.fullmatch(r"[0-9a-fA-F]{4}:[0-9a-fA-F]{8}", parts[0]) and re.fullmatch(r"[0-9a-fA-F]{16}", parts[2]):
            va = int(parts[2], 16)
            if va >= base:
                syms.append((va - base, parts[1], parts[-1] if len(parts) > 4 else ""))
    syms.sort()
    return syms


def undecorate(name):
    try:
        import ctypes
        buf = ctypes.create_string_buffer(1024)
        if ctypes.windll.dbghelp.UnDecorateSymbolName(name.encode(), buf, 1024, 0x1000):  # UNDNAME_NAME_ONLY
            return buf.value.decode(errors="replace")
    except Exception:
        pass
    return name


def main():
    report = Path(sys.argv[1])
    map_path = Path(sys.argv[2]) if len(sys.argv) > 2 else Path(__file__).resolve().parent.parent / "build" / "Galaxy2Coop.map"
    syms = load_map(map_path)
    keys = [s[0] for s in syms]
    for line in report.read_text(errors="replace").splitlines():
        m = re.search(r"Galaxy2Coop\.exe\+0x([0-9A-Fa-f]+)", line)
        if not m or not syms:
            print(line)
            continue
        rva = int(m.group(1), 16)
        i = bisect.bisect_right(keys, rva) - 1
        if i < 0:
            print(line)
            continue
        off, name, obj = syms[i]
        print(f"{line}   {undecorate(name)}+0x{rva - off:X}  [{obj}]")


if __name__ == "__main__":
    main()
