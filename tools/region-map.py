#!/usr/bin/env python3
"""Makes game/regions/<game ID>.map: where what is at an address of the American game (SB4E01) is
in another region's.

    python tools/region-map.py <folder of SB4E01> <folder of the other game> [--check game/app/src]

Both folders are extracted games (with sys/main.dol and sys/boot.bin). The builds differ little:
Europe's and Japan's code is the American one's but for a function or two, with the data moved;
Asia's has a few dozen functions that are longer. Code is matched by its instructions, without the
addresses and offsets in them, and data by what refers to it: where an instruction of one build and
the same instruction of the other each take an address, the two addresses are of the same thing.
Strings are matched too, as they come in the same order. The map is a list of ranges with how far
each is moved. An address outside every range has no counterpart that is known.

The map has addresses only, nothing of the game. It is made once, by whoever has both games, and
committed: building the game of another region needs that region's disc alone.

--check lists every address that the hooks (game/sb4.cfg and the Rust files there) use, and what
does not agree: a function that is not the same in both, a value that is not.
"""

import glob
import hashlib
import os
import re
import struct
import sys
from bisect import bisect_right
from collections import Counter, defaultdict
from difflib import SequenceMatcher


class Dol:
    def __init__(self, folder):
        data = open(os.path.join(folder, "sys", "main.dol"), "rb").read()
        self.game = open(os.path.join(folder, "sys", "boot.bin"), "rb").read(6).decode()
        self.sha256 = hashlib.sha256(data).hexdigest()
        offsets, addresses, sizes = (struct.unpack(">18I", data[i : i + 72]) for i in (0, 72, 144))
        # (address, bytes, is it code)
        self.sections = [(addresses[i], data[offsets[i] : offsets[i] + sizes[i]], i < 7) for i in range(18) if sizes[i]]
        bss, size = struct.unpack(">2I", data[216:224])
        self.code = [s for s in self.sections if s[2]]
        self.data = [s for s in self.sections if not s[2]]
        # Everything the program has in memory, zeroed data and stack bases included.
        self.low = min(a for a, _, _ in self.data if a >= 0x80010000)
        self.high = max([bss + size] + [a + len(d) for a, d, _ in self.sections])

    def word(self, address):
        for start, data, _ in self.sections:
            if start <= address < start + len(data) - 3:
                return struct.unpack_from(">I", data, address - start)[0]
        return None

    def bases(self):
        """What r2 and r13 point at: set once, at the start (lis and ori of the same register)."""
        found = {}
        for a in range(0x80004000, 0x80006700, 4):
            x, y = self.word(a), self.word(a + 4)
            if x is not None and y is not None and x >> 16 in (0x3C40, 0x3DA0) and y >> 26 == 24:
                found.setdefault((x >> 21) & 31, (x & 0xFFFF) << 16 | y & 0xFFFF)
        return found


def plain(word):
    """An instruction without the offset or address in it."""
    op = word >> 26
    if op == 18:
        return word & 0xFC000003
    if op == 16:
        return word & 0xFFFF0003
    if op in (7, 8, 10, 11, 12, 13, 14, 15, 24, 25, 28, 29) or 32 <= op <= 57:
        return word & 0xFFFF0000
    return word


def match_code(one, other):
    """Ranges of code that are the same in both: [start, end, how far it is moved]."""
    ranges = []
    for (start, a, _), (there, b, _) in zip(one.code, other.code):
        a = [plain(w) for w in struct.unpack(f">{len(a) // 4}I", a[: len(a) // 4 * 4])]
        b = [plain(w) for w in struct.unpack(f">{len(b) // 4}I", b[: len(b) // 4 * 4])]
        runs = []
        if len(a) == len(b) and sum(x != y for x, y in zip(a, b)) < 50:
            runs = [[0, len(a), 0]]
        else:
            # Stretches of 16 instructions that there are once in each.
            length = 16

            def stretches(words):
                places = {}
                for i in range(len(words) - length):
                    key = tuple(words[i : i + length])
                    places[key] = -1 if key in places else i
                return places

            of_a, of_b = stretches(a), stretches(b)
            pairs = sorted((i, of_b[key]) for key, i in of_a.items() if i >= 0 and of_b.get(key, -1) >= 0)
            found = []
            for i, j in pairs:
                if found and found[-1][2] == j - i:
                    found[-1][1], found[-1][3] = i + length, found[-1][3] + 1
                else:
                    found.append([i, i + length, j - i, 1])
            for run in (r for r in found if r[3] >= 4):
                if runs and runs[-1][2] == run[2]:
                    runs[-1][1] = run[1]
                else:
                    runs.append(run[:3])
            # Each grown to the first instruction that differs.
            for n, run in enumerate(runs):
                # (Not into the one before or after, here or there.)
                low, high = 0, min(len(a), len(b) - run[2])
                if n:
                    low = max(runs[n - 1][1], runs[n - 1][1] + runs[n - 1][2] - run[2])
                if n + 1 < len(runs):
                    high = min(high, runs[n + 1][0], runs[n + 1][0] + runs[n + 1][2] - run[2])
                run[0], run[1] = max(run[0], low, -run[2]), min(run[1], high)
                while run[0] > max(low, -run[2]) and a[run[0] - 1] == b[run[0] - 1 + run[2]]:
                    run[0] -= 1
                while run[1] < high and a[run[1]] == b[run[1] + run[2]]:
                    run[1] += 1
        # Cut where the two differ, so that what is in a range is the same in both.
        for low, high, moved in runs:
            i = low
            while i < high:
                if a[i] != b[i + moved]:
                    i += 1
                    continue
                j = i
                while j < high and a[j] == b[j + moved]:
                    j += 1
                ranges.append([start + 4 * i, start + 4 * j, there - start + 4 * moved])
                i = j
    return ranges


def signed(value):
    return (value & 0xFFFF) - ((value & 0x8000) << 1)


def match_data(one, other, code):
    """For each address of data that code takes: what the same code takes in the other."""
    bases = (one.bases(), other.bases())
    votes = defaultdict(Counter)
    for start, end, moved in code:
        upper = ({}, {})
        for a in range(start, end, 4):
            x, y = one.word(a), other.word(a + moved)
            op, to, of = x >> 26, (x >> 21) & 31, (x >> 16) & 31
            if op == 15 and of == 0:  # lis
                upper[0][to], upper[1][to] = (x & 0xFFFF) << 16, (y & 0xFFFF) << 16
            elif op in (14, 24) or 32 <= op <= 57:
                base = to if op == 24 else of
                known = bases if base in (2, 13) else upper if base in upper[0] else None
                if known:
                    low = (lambda v: v & 0xFFFF) if op == 24 else signed
                    mask = 0xFFF if op in (56, 57) else 0xFFFF
                    here = known[0][base] + low(x & mask) & 0xFFFFFFFF
                    there = known[1][base] + low(y & mask) & 0xFFFFFFFF
                    if one.low <= here < one.high and other.low <= there < other.high:
                        votes[here][there] += 1
                if op in (14, 24) or 32 <= op <= 35 or 40 <= op <= 43:
                    upper[0].pop(to, None), upper[1].pop(to, None)
            elif op == 18 and x & 1:  # a call: r0 and r3 to r12 are the callee's
                for r in range(13):
                    upper[0].pop(r, None), upper[1].pop(r, None)
            elif op == 19:
                upper[0].clear(), upper[1].clear()
    return votes


def strings(dol):
    """The strings of the data, in order: (text, address)."""
    found = []
    for start, data, _ in dol.data:
        if start >= 0x80010000:
            found += [(m[1], start + m.start(1)) for m in re.finditer(rb"(?:^|\0)([\x20-\x7e]{6,})(?=\0)", data)]
    return found


def match_strings(one, other, votes):
    a, b = strings(one), strings(other)
    matcher = SequenceMatcher(None, [t for t, _ in a], [t for t, _ in b], autojunk=False)
    for i, j, n in matcher.get_matching_blocks():
        for k in range(n):
            votes[a[i + k][1]][b[j + k][1]] += 1


def ranges_of(votes):
    """Runs of data addresses that are moved equally far. Constants that look like addresses (an
    upper half that is the same in both) are told apart by what their neighbours say."""
    points = [(a, c.most_common(1)[0][0] - a) for a, c in sorted(votes.items())]
    kept = [p for p in points if p[1] % 0x10000 or p[0] % 0x10000 > 0x1000]
    runs = []
    for a, moved in kept:
        if runs and runs[-1][2] == moved:
            runs[-1][1], runs[-1][3] = a, runs[-1][3] + 1
        else:
            runs.append([a, a, moved, 1])
    # One address against its neighbours is a mistake of the matching.
    strong = []
    for run in (r for r in runs if r[3] >= 3):
        if strong and strong[-1][2] == run[2]:
            strong[-1][1] = run[1]
        else:
            strong.append(run)
    return [[low, high + 4 & ~3 if high % 4 == 0 else (high + 3) & ~3, moved] for low, high, moved, _ in strong]


def checked(ranges):
    """In order, with nothing in two ranges, here or there. What lies between two ranges that are
    moved equally far is moved as they are (a function that differs, but is as long)."""
    joined = []
    for low, high, moved in sorted(r for r in ranges if r[0] < r[1]):
        if joined and joined[-1][2] == moved:
            joined[-1][1] = max(joined[-1][1], high)
        else:
            joined.append([low, high, moved])
    ranges = joined
    for before, after in zip(ranges, ranges[1:]):
        assert before[1] <= after[0], f"{before[1]:x} and {after[0]:x} overlap"
    there = sorted((low + moved, high + moved) for low, high, moved in ranges)
    for before, after in zip(there, there[1:]):
        assert before[1] <= after[0], f"{before[1]:x} and {after[0]:x} overlap there"
    return ranges


def moved_by(ranges, address):
    i = bisect_right(ranges, [address, 0xFFFFFFFF, 0]) - 1
    return ranges[i][2] if i >= 0 and ranges[i][0] <= address < ranges[i][1] else None


def check_hooks(one, other, ranges, votes, folder):
    """What the hooks use, and what is not the same in the other game."""
    used = defaultdict(set)
    config = os.path.join(folder, "..", "..", "sb4.cfg")
    for line in open(config, encoding="utf8"):
        words = line.split("#")[0].split()
        if len(words) >= 2:
            used[int(words[1], 16)].add("sb4.cfg")
    for path in glob.glob(os.path.join(folder, "*.rs")):
        text = open(path, encoding="utf8").read().split("#[cfg(test)]")[0]
        text = "\n".join(line.split("//")[0] for line in text.split("\n"))
        for m in re.finditer(r"\bat\(0x([0-9a-fA-F]{4})_([0-9a-fA-F]{4})\)|\bfn_([0-9a-f]{8})\b", text):
            used[int(m[3] or m[1] + m[2], 16)].add(os.path.basename(path))
    wrong = 0
    for address, where in sorted(used.items()):
        moved, why = moved_by(ranges, address), None
        if moved is None:
            why = "has no counterpart"
        elif one.word(address) is None:
            if address in votes and votes[address].most_common(1)[0][0] != address + moved:
                why = "is referred to elsewhere"
        elif address < one.low:
            # To the end of the function.
            for a in range(address, address + 0x4000, 4):
                x, y = one.word(a), other.word(a + moved)
                if x is None or y is None or plain(x) != plain(y):
                    why = f"is a function that differs at {a:08x}"
                    break
                if x == 0x4E800020:
                    break
        elif one.word(address & ~3) != other.word((address & ~3) + moved) and address not in votes:
            why = "has another value, and nothing refers to it"
        if why:
            wrong += 1
            print(f"  {address:08x} ({', '.join(sorted(where))}) {why}")
    print(f"  {len(used)} addresses used, {wrong} to look at")


def main():
    args = sys.argv[1:]
    check = args[args.index("--check") + 1] if "--check" in args else None
    one, other = Dol(args[0]), Dol(args[1])
    code = match_code(one, other)
    votes = match_data(one, other, code)
    match_strings(one, other, votes)
    ranges = checked(code + ranges_of(votes))
    out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "game", "regions", f"{other.game}.map")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf8", newline="\n") as f:
        f.write(
            f"# Where what is at an address of {one.game} is in {other.game}: made by tools/region-map.py, which says how.\n"
            f"# `range <from> <to> <distance>`: from there up to there ({one.game}'s addresses) is this much further on.\n"
            f"game {other.game}\nsha256 {other.sha256}\n"
        )
        for low, high, moved in ranges:
            f.write(f"range {low:08x} {high:08x} {'-' if moved < 0 else ''}{abs(moved):x}\n")
    print(f"{out}: {len(ranges)} ranges, {len(votes)} addresses of data matched")
    if check:
        check_hooks(one, other, ranges, votes, check)


if __name__ == "__main__":
    main()
