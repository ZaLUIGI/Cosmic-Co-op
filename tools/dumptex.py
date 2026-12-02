# dumptex.py <arc> <outdir>: every texture in the archive's .bdl/.bmd as PNG (CMPR, RGB5A3), with its format
import sys, os, struct, importlib.util
from PIL import Image
spec = importlib.util.spec_from_file_location("m2a", os.path.join(os.path.dirname(os.path.abspath(__file__)), "model2arc.py"))
m2a = importlib.util.module_from_spec(spec); spec.loader.exec_module(m2a)
arc, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
d = open(arc, 'rb').read()
if d[:4] == b'Yaz0': d = m2a.yaz0(d)
files = m2a.rarc_files(d)
items = files.items() if isinstance(files, dict) else files
def c565(v):
    r, g, b = (v >> 11) & 31, (v >> 5) & 63, v & 31
    return (r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255)
def cmpr(data, w, h):
    im = Image.new('RGBA', (w, h)); px = im.load(); o = 0
    for ty in range(0, h, 8):
        for tx in range(0, w, 8):
            for sb in range(4):
                c0, c1 = struct.unpack('>HH', data[o:o + 4]); bits = struct.unpack('>I', data[o + 4:o + 8])[0]; o += 8
                a, b = c565(c0), c565(c1)
                if c0 > c1: pal = [a, b, tuple((2 * a[i] + b[i]) // 3 for i in range(3)) + (255,), tuple((a[i] + 2 * b[i]) // 3 for i in range(3)) + (255,)]
                else: pal = [a, b, tuple((a[i] + b[i]) // 2 for i in range(3)) + (255,), (0, 0, 0, 0)]
                bx, by = tx + (sb % 2) * 4, ty + (sb // 2) * 4
                for k in range(16):
                    x, y = bx + k % 4, by + k // 4
                    if x < w and y < h: px[x, y] = pal[(bits >> (30 - 2 * k)) & 3]
    return im
def rgb5a3(data, w, h):
    im = Image.new('RGBA', (w, h)); px = im.load(); o = 0
    for ty in range(0, h, 4):
        for tx in range(0, w, 4):
            for k in range(16):
                v = struct.unpack('>H', data[o:o + 2])[0]; o += 2
                if v & 0x8000: c = ((v >> 10 & 31) * 255 // 31, (v >> 5 & 31) * 255 // 31, (v & 31) * 255 // 31, 255)
                else: c = ((v >> 8 & 15) * 17, (v >> 4 & 15) * 17, (v & 15) * 17, (v >> 12 & 7) * 255 // 7)
                x, y = tx + k % 4, ty + k // 4
                if x < w and y < h: px[x, y] = c
    return im
for name, data in items:
    if not (name.endswith('.bdl') or name.endswith('.bmd')): continue
    i = data.find(b'TEX1')
    n = struct.unpack('>H', data[i + 8:i + 10])[0]
    hdr = i + struct.unpack('>I', data[i + 12:i + 16])[0]
    st = i + struct.unpack('>I', data[i + 16:i + 20])[0]
    cnt = struct.unpack('>H', data[st:st + 2])[0]
    names = []
    for k in range(cnt):
        off = struct.unpack('>H', data[st + 4 + k * 4 + 2:st + 4 + k * 4 + 4])[0]
        s = data[st + off:data.index(b'\0', st + off)].decode('ascii', 'replace'); names.append(s)
    for k in range(n):
        h0 = hdr + k * 32
        fmt = data[h0]; w, hh = struct.unpack('>HH', data[h0 + 2:h0 + 6])
        mips = data[h0 + 0x18]; doff = struct.unpack('>I', data[h0 + 0x1C:h0 + 0x20])[0]
        wrap = (data[h0 + 6], data[h0 + 7]); filt = (data[h0 + 0x14], data[h0 + 0x15])
        raw = data[h0 + doff:]
        im = cmpr(raw, w, hh) if fmt == 14 else rgb5a3(raw, w, hh) if fmt == 5 else None
        alpha = None
        if im:
            al = [p[3] for p in im.getdata()]; alpha = (sum(a < 128 for a in al), len(al))
            im.save(os.path.join(out, f"{os.path.basename(name)}_{k:02d}_{names[k] if k < len(names) else k}.png"))
        print(f"{name} #{k} {names[k] if k < len(names) else '?'} fmt={fmt} {w}x{hh} mips={mips} wrap={wrap} filter={filt} clear={alpha}")
