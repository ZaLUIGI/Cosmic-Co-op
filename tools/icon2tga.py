"""icon2tga.py <picture> <out.tga> [--size N] [--keep-bg]

Makes a HUD icon for Galaxy2Coop's mods/icons/<character>.tga (wario.tga, waluigi.tga, ...: the
character's settings.ini name) from a picture the player owns (PNG, JPEG, WebP; needs Pillow).

The background is cut away: from the picture's edges, everything close to the edge colour is
removed (flood fill), stopping at the character's outline; then only the largest connected shape
(the character) is kept, so specks of a dotted background go too. The rest is cropped to the character, centred in a square and scaled to
N x N (128 by default), and written as an uncompressed 32-bit TGA, which the game reads directly.
--keep-bg skips the cut (the picture already has transparency)."""
import argparse
from collections import deque

from PIL import Image


def cut_background(img, tol=60):
    w, h = img.size
    px = img.load()
    # the edge colour: the most common colour along the border
    border = [px[x, 0] for x in range(w)] + [px[x, h - 1] for x in range(w)] + [px[0, y] for y in range(h)] + [px[w - 1, y] for y in range(h)]
    counts = {}
    for p in border:
        k = (p[0] // 16, p[1] // 16, p[2] // 16)
        counts[k] = counts.get(k, 0) + 1
    key = max(counts, key=counts.get)
    bg = [p for p in border if (p[0] // 16, p[1] // 16, p[2] // 16) == key]
    ref = tuple(sum(c[i] for c in bg) // len(bg) for i in range(3))

    def near(p):
        return p[3] > 0 and sum(abs(p[i] - ref[i]) for i in range(3)) <= tol

    def dark(p):
        return p[3] > 0 and max(p[:3]) < 70

    gone = bytearray(w * h)
    q = deque()
    for x in range(w):
        for y in (0, h - 1):
            if near(px[x, y]):
                gone[y * w + x] = 1
                q.append((x, y))
    for y in range(h):
        for x in (0, w - 1):
            if near(px[x, y]) and not gone[y * w + x]:
                gone[y * w + x] = 1
                q.append((x, y))
    while q:
        x, y = q.popleft()
        for nx, ny in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
            if 0 <= nx < w and 0 <= ny < h and not gone[ny * w + nx] and near(px[nx, ny]):
                gone[ny * w + nx] = 1
                q.append((nx, ny))
    # what is left in the background (a dotted pattern, the dots' soft edges): only the largest
    # connected shape, the character, is kept
    label = [0] * (w * h)
    sizes = [0]
    for y0 in range(h):
        for x0 in range(w):
            i0 = y0 * w + x0
            if gone[i0] or label[i0] or px[x0, y0][3] == 0:
                continue
            lab = len(sizes)
            sizes.append(0)
            q = deque([(x0, y0)])
            label[i0] = lab
            while q:
                x, y = q.popleft()
                sizes[lab] += 1
                for nx, ny in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
                    if 0 <= nx < w and 0 <= ny < h:
                        j = ny * w + nx
                        if not gone[j] and not label[j] and px[nx, ny][3] > 0:
                            label[j] = lab
                            q.append((nx, ny))
    if len(sizes) > 1:
        keep = max(range(1, len(sizes)), key=lambda k: sizes[k])
        for i in range(w * h):
            if label[i] != keep:
                gone[i] = 1
    out = img.copy()
    op = out.load()
    for y in range(h):
        for x in range(w):
            if gone[y * w + x]:
                op[x, y] = (0, 0, 0, 0)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('picture')
    ap.add_argument('out')
    ap.add_argument('--size', type=int, default=128)
    ap.add_argument('--keep-bg', action='store_true')
    a = ap.parse_args()
    img = Image.open(a.picture).convert('RGBA')
    if max(img.size) > 1024:
        img.thumbnail((1024, 1024), Image.LANCZOS)
    if not a.keep_bg:
        img = cut_background(img)
    box = img.getbbox()
    if box:
        img = img.crop(box)
    side = max(img.size)
    sq = Image.new('RGBA', (side, side), (0, 0, 0, 0))
    sq.paste(img, ((side - img.width) // 2, (side - img.height) // 2))
    sq = sq.resize((a.size, a.size), Image.LANCZOS)
    # uncompressed true-colour TGA, 32 bits, top-left origin
    hdr = bytes([0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, a.size & 255, a.size >> 8, a.size & 255, a.size >> 8, 32, 0x28])
    raw = sq.tobytes()  # RGBA
    data = bytearray(len(raw))
    data[0::4], data[1::4], data[2::4], data[3::4] = raw[2::4], raw[1::4], raw[0::4], raw[3::4]
    with open(a.out, 'wb') as f:
        f.write(hdr + data)
    print('wrote', a.out, a.size, 'x', a.size)


if __name__ == '__main__':
    main()
