#!/usr/bin/env python3
"""Finds flicker in the pictures a run showed, by itself.

    flicker.py <folder of shown-NNNNNN-fFRAME.png> [--split FRAME] [--map out.png] [--threshold 14]

The pictures come from `sb4-game --dump-frames <folder>` with `SB4_DUMP_SHOWN=1` in the environment: every picture the
window shows after the upscaler, in order, those between the game's frames too.

A pixel flickers in picture i when its luma is more than the threshold above (or below) all of the pixels within 2 of it in
picture i-1 and in i+1 (up and back down, or the reverse), or so in two pictures in a row. A pixel that moves on (an edge
passing, a fade), or is taken by a neighbour (a texture panning by a pixel or two) is not counted. Pictures from the frame given by `--split` on are the moving part of the run
(the first part is standing still); the result is for each part, as `a/b`: the share of pixels that flickered (a: from one picture
to the ones next to it; b: from one to those a game frame before and after, `--stride` pictures), in ten thousandths, as the
mean over the pictures of the part, and the same for the cells of 64 pixels with any flicker in them.

Output: one line `name still=<share in 10000> moving=<share in 10000> pictures=<n still>/<n moving>`, and with `--map`
the heat map (flicker events a pixel had, from black to white) of the whole run.
"""
import functools, os, re, struct, sys, zlib
import numpy as np


def read_png(path):
    """The picture as height x width x 3 bytes (the Sub and Up filters the game's dumps use)."""
    data = open(path, 'rb').read()
    pos, idat = 8, []
    while pos < len(data):
        n, kind = struct.unpack('>I4s', data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        pos += 12 + n
        if kind == b'IHDR':
            w, h, depth, color = struct.unpack('>IIBB', body[:10])
        elif kind == b'IDAT':
            idat.append(body)
    assert depth in (8, 16) and color in (2, 6), (depth, color)
    ch = (3 if color == 2 else 4) * depth // 8  # bytes of a pixel
    raw = np.frombuffer(zlib.decompress(b''.join(idat)), np.uint8).reshape(h, 1 + w * ch)
    filters, img = raw[:, 0], raw[:, 1:].reshape(h, w, ch).astype(np.int32)
    for y in range(h):
        if filters[y] == 1:
            img[y] = np.cumsum(img[y], axis=0) & 255
        elif filters[y] == 2:
            img[y] = (img[y] + img[y - 1]) & 255 if y else img[y]
        elif filters[y] != 0:
            raise ValueError('filter %d' % filters[y])
    # (16 bits a channel, as the HDR pictures are: the high bytes, the signal's code values in 8 bits.)
    return img[..., :3] if depth == 8 else img[..., 0:6:2]


def write_gray(path, a):
    h, w = a.shape
    rows = b''.join(b'\0' + a[y].astype(np.uint8).tobytes() for y in range(h))

    def chunk(kind, body):
        return struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body))

    open(path, 'wb').write(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 0, 0, 0, 0))
                           + chunk(b'IDAT', zlib.compress(rows, 3)) + chunk(b'IEND', b''))


def luma(img):
    return (img[..., 0] * 2 + img[..., 1] * 5 + img[..., 2]) // 8


REACH = 2  # how far a pixel's value may have moved between two pictures and still be the same thing moving


def around(y, op):
    """The most (or least) of each pixel's neighbours within REACH, itself too."""
    h, w = y.shape
    out = y
    for axis, n in ((0, h), (1, w)):
        acc = out
        for d in range(1, REACH + 1):
            a, b = [slice(None)] * 2, [slice(None)] * 2
            a[axis], b[axis] = slice(d, n), slice(0, n - d)
            shifted = acc.copy()
            shifted[tuple(b)] = op(shifted[tuple(b)], out[tuple(a)])
            shifted[tuple(a)] = op(shifted[tuple(a)], out[tuple(b)])
            acc = shifted
        out = acc
    return out


# The interface of the widest screens' HUD (the game's "edges" layout) animates in every setting: not counted, as a part of
# the picture's width and height (left, top, right, bottom).
HUD = ((0.0, 0.0, 0.18, 0.34), (0.84, 0.02, 1.0, 0.33), (0.0, 0.80, 0.13, 0.95), (0.87, 0.74, 1.0, 0.96))


@functools.lru_cache(maxsize=None)
def counted(shape):
    h, w = shape
    mask = np.ones(shape, bool)
    for l, t, r, b in HUD:
        mask[int(t * h):int(b * h), int(l * w):int(r * w)] = False
    return mask


def pulses(window, p, stride, threshold):
    """Pixels of picture `p` of the window that are one picture, or two in a row, off the surroundings of the pictures
    `stride` before and after (above or below them)."""
    (_, bmax, bmin, _, _), (e, _, _, _, _) = window[p - stride], window[p]
    r1, r1max, r1min = window[p + stride][:3]
    r2max, r2min = window[p + 2 * stride][1:3]
    up = e > bmax + threshold
    down = e < bmin - threshold
    one = (up & (e > r1max + threshold)) | (down & (e < r1min - threshold))
    two = (up & (r1 > bmax + threshold) & (e > r2max + threshold) & (r1 > r2max + threshold)) | (
        down & (r1 < bmin - threshold) & (e < r2min - threshold) & (r1 < r2min - threshold))
    return (one | two) & counted(one.shape)


def main():
    args = sys.argv[1:]
    folder = args[0]
    opt = lambda name, default=None: args[args.index(name) + 1] if name in args else default
    split = int(opt('--split', 1 << 60))
    threshold = int(opt('--threshold', 14))
    stride = int(opt('--stride', 3))  # the pictures of a game frame
    names = sorted(f for f in os.listdir(folder) if re.match(r'shown-\d+-f\d+\.png$', f))
    frames = [int(re.search(r'-f(\d+)', f).group(1)) for f in names]
    window = []  # (luma, its most and least round each pixel, whether it is of the moving part, its game frame)
    kinds = ('picture', 'game')
    per = {(k, m): [] for k in kinds for m in (False, True)}  # share of pixels flickering in the pictures
    cells = {(k, m): [] for k in kinds for m in (False, True)}
    heat = None
    for number, (name, frame) in enumerate(zip(names, frames)):
        y = luma(read_png(os.path.join(folder, name))).astype(np.int16)
        window.append((y, around(y, np.maximum), around(y, np.minimum), frame >= split, frame))
        if heat is None:
            heat = np.zeros(y.shape, np.uint16)
        need_before, need_after = stride, 2 * stride
        if len(window) == need_before + 1 + need_after:
            p = need_before
            if window[-1][4] - window[0][4] <= len(window):  # one run of frames, not two with a gap between
                moving = window[p][3]
                hit = {}
                hit['game'] = pulses(window, p, stride, threshold)
                hit['picture'] = pulses(window, p, 1, threshold) if stride > 1 else hit['game']
                for k in kinds:
                    per[(k, moving)].append(hit[k].sum() / counted(hit[k].shape).sum())
                    h, w = hit[k].shape
                    cells[(k, moving)].append(hit[k][:h // 64 * 64, :w // 64 * 64].reshape(h // 64, 64, w // 64, 64).any(axis=(1, 3)).mean())
                heat += hit['game'] | hit['picture']
            window.pop(0)
    if heat is None:
        print(os.path.basename(folder.rstrip('/\\')), 'no pictures')
        return
    share = lambda l: int(round(10000 * np.mean(l))) if l else -1
    print('%s still=%d/%d moving=%d/%d cells_still=%d/%d cells_moving=%d/%d pictures=%d/%d' % (
        os.path.basename(folder.rstrip('/\\')), share(per[('picture', False)]), share(per[('game', False)]),
        share(per[('picture', True)]), share(per[('game', True)]), share(cells[('picture', False)]), share(cells[('game', False)]),
        share(cells[('picture', True)]), share(cells[('game', True)]), len(per[('game', False)]), len(per[('game', True)])))
    if '--map' in args:
        top = max(int(heat.max()), 1)
        write_gray(opt('--map'), np.minimum(255, heat.astype(np.int32) * 255 // min(top, 4)))


main()
