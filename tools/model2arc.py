"""model2arc.py: turns a character model you own (glTF .glb or Collada .dae, with its textures) into
a Super Mario Galaxy 2 model archive for Galaxy2Coop's mods folder (mods/ObjectData/<Name>.arc).

    python model2arc.py <model.glb|model.dae> <Name> <your disc's files/ folder> <out.arc>
                        [--height H] [--textures DIR] [--tex-size N] [--flip-v]

  (--textures: the folder holding a .dae's PNG textures; default <model folder>/../textures)

- A skinned model keeps its own skeleton and skin weights; Galaxy2Coop poses its joints from
  Mario's every frame (characters.hpp: joints are matched by name and a short per-character list).
- A model without a skeleton, standing in a T-pose, gets one with Mario's joint names, fitted to the
  mesh, and skin weights from the distance to each bone.
- Materials copy Mario's own face material (read from your disc's ObjectData/Mario.arc), so the
  model is lit like Mario; each keeps its own texture.
- The model is scaled so it stands H units tall (Mario is about 120) with its feet at 0.

Nothing from the game is written except into the output archive, which stays on your machine.
Needs numpy and Pillow."""
import argparse
import re, io, json, math, os, struct, sys, zlib
import xml.etree.ElementTree as ET
import numpy as np
from PIL import Image


# ----------------------------------------------------------------------------------------------
# The mesh in memory

class Mesh:
    def __init__(self):
        self.P = np.zeros((0, 3)); self.N = np.zeros((0, 3)); self.UV = np.zeros((0, 2))
        self.F = np.zeros((0, 3), int); self.FM = np.zeros(0, int)
        self.materials = []      # (name, PIL RGBA image)
        self.joints = []         # dict(name, parent, world 4x4)
        self.weights = []        # per vertex: list of (joint, weight)


def mat4_trs(t=(0, 0, 0), q=(0, 0, 0, 1), s=(1, 1, 1)):
    x, y, z, w = q
    r = np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                  [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                  [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]])
    m = np.eye(4); m[:3, :3] = r * np.array(s)[None, :]; m[:3, 3] = t
    return m


# ----------------------------------------------------------------------------------------------
# glTF binary

def load_glb(path, skip=None):
    d = open(path, 'rb').read()
    if d[:4] != b'glTF': sys.exit('not a .glb file')
    jl = struct.unpack_from('<I', d, 12)[0]
    j = json.loads(d[20:20 + jl])
    binoff = 20 + jl + 8
    CT = {5126: ('f', 4), 5123: ('H', 2), 5125: ('I', 4), 5121: ('B', 1), 5122: ('h', 2), 5120: ('b', 1)}
    NC = {'SCALAR': 1, 'VEC2': 2, 'VEC3': 3, 'VEC4': 4, 'MAT4': 16}

    def acc(i):
        a = j['accessors'][i]; bv = j['bufferViews'][a['bufferView']]
        t, sz = CT[a['componentType']]; n = NC[a['type']]
        off = binoff + bv.get('byteOffset', 0) + a.get('byteOffset', 0)
        stride = bv.get('byteStride', sz * n)
        dt = np.dtype('<' + t)
        if stride == sz * n:
            out = np.frombuffer(d, dt, a['count'] * n, off).reshape(a['count'], n)
        else:
            out = np.stack([np.frombuffer(d, dt, n, off + k * stride) for k in range(a['count'])])
        out = out.astype(np.float64)
        if a.get('normalized'):
            out /= {5121: 255, 5123: 65535, 5120: 127, 5122: 32767}[a['componentType']]
        return out

    def image(i):
        im = j['images'][i]
        bv = j['bufferViews'][im['bufferView']]
        raw = d[binoff + bv.get('byteOffset', 0): binoff + bv.get('byteOffset', 0) + bv['byteLength']]
        return Image.open(io.BytesIO(raw)).convert('RGBA')

    # node world matrices
    nodes = j['nodes']; parent = {}
    for i, n in enumerate(nodes):
        for c in n.get('children', []): parent[c] = i
    def local(n):
        if 'matrix' in n: return np.array(n['matrix']).reshape(4, 4).T
        return mat4_trs(n.get('translation', (0, 0, 0)), n.get('rotation', (0, 0, 0, 1)), n.get('scale', (1, 1, 1)))
    def world(i):
        m = local(nodes[i])
        while i in parent:
            i = parent[i]; m = local(nodes[i]) @ m
        return m

    mesh = Mesh()
    matmap = {}
    for mi, m in enumerate(j.get('materials', [])):
        tex = m.get('pbrMetallicRoughness', {}).get('baseColorTexture')
        img = image(j['textures'][tex['index']]['source']) if tex else Image.new('RGBA', (8, 8), (200, 200, 200, 255))
        matmap[mi] = len(mesh.materials); mesh.materials.append((m.get('name') or 'mat%d' % mi, img))
    # A skin (one skeleton for the file): its joints, with the bind pose from the inverse bind
    # matrices; a skinned mesh's vertices are in that bind pose already (its node's own transform
    # is not used, as glTF says).
    jointOf = {}
    if j.get('skins'):
        sk = j['skins'][0]
        ibm = acc(sk['inverseBindMatrices']).reshape(-1, 4, 4).transpose(0, 2, 1) if 'inverseBindMatrices' in sk else np.tile(np.eye(4), (len(sk['joints']), 1, 1))
        for k, ni in enumerate(sk['joints']):
            jointOf[ni] = k
        for k, ni in enumerate(sk['joints']):
            par = parent.get(ni)
            while par is not None and par not in jointOf: par = parent.get(par)
            mesh.joints.append({'name': nodes[ni].get('name') or 'joint%d' % k, 'parent': jointOf[par] if par is not None else -1,
                                'world': np.linalg.inv(ibm[k]), 'bindFromSkin': True})
    P, N, UV, F, FM, WT = [], [], [], [], [], []
    base = 0
    for ni, n in enumerate(nodes):
        if 'mesh' not in n: continue
        skinned = 'skin' in n and mesh.joints
        W = np.eye(4) if skinned else world(ni)
        # an unskinned mesh in a skinned file goes with the joint it hangs from (or the first)
        hang = ni
        while hang is not None and hang not in jointOf: hang = parent.get(hang)
        rigid = [(jointOf[hang] if hang is not None else 0, 1.0)]
        for p in j['meshes'][n['mesh']]['primitives']:
            # left out by name, the mesh's or its material's (a rip's overlay sheets: Wario's eye
            # tiles, cells of an eye animation laid over the eyes the face texture already has)
            mname = (j.get('materials') or [{}])[p.get('material', 0)].get('name', '') if j.get('materials') else ''
            if skip and (re.search(skip, j['meshes'][n['mesh']].get('name') or '') or re.search(skip, mname or '')): continue
            pos = acc(p['attributes']['POSITION'])
            nrm = acc(p['attributes']['NORMAL']) if 'NORMAL' in p['attributes'] else np.zeros_like(pos)
            uv = acc(p['attributes']['TEXCOORD_0']) if 'TEXCOORD_0' in p['attributes'] else np.zeros((len(pos), 2))
            idx = acc(p['indices']).astype(int).reshape(-1, 3) if 'indices' in p else np.arange(len(pos)).reshape(-1, 3)
            pos = (np.c_[pos, np.ones(len(pos))] @ W.T)[:, :3]
            nrm = nrm @ np.linalg.inv(W[:3, :3])
            P.append(pos); N.append(nrm); UV.append(uv); F.append(idx + base)
            FM.append(np.full(len(idx), matmap.get(p.get('material', 0), 0)))
            if skinned and 'JOINTS_0' in p['attributes']:
                jj = acc(p['attributes']['JOINTS_0']).astype(int); ww = acc(p['attributes']['WEIGHTS_0'])
                for v in range(len(pos)):
                    lst = [(int(jj[v, c]), float(ww[v, c])) for c in range(4) if ww[v, c] > 1e-4]
                    t = sum(w for _, w in lst) or 1.0
                    WT.append([(a_, w / t) for a_, w in lst] or rigid)
            else:
                WT += [rigid] * len(pos)
            base += len(pos)
    if mesh.joints:
        mesh.weights = WT
    mesh.P, mesh.N, mesh.UV = np.vstack(P), np.vstack(N), np.vstack(UV)
    mesh.F, mesh.FM = np.vstack(F), np.concatenate(FM)
    return mesh


# ----------------------------------------------------------------------------------------------
# Collada

def load_dae(path, texdir, skip=None):
    root = ET.parse(path).getroot()
    ns = {'c': root.tag.split('}')[0][1:]}
    q = lambda e, p: e.find(p, ns)
    qa = lambda e, p: e.findall(p, ns)
    byid = {e.get('id'): e for e in root.iter() if e.get('id')}

    def floats(src):
        return np.array([float(x) for x in q(src, 'c:float_array').text.split()])
    def stride(src):
        a = q(src, 'c:technique_common/c:accessor')
        return int(a.get('stride', '1'))

    # images and materials
    images = {i.get('id'): q(i, 'c:init_from').text for i in qa(root, './/c:library_images/c:image')}
    def effect_image(eff):
        params = {}
        for np_ in qa(eff, './/c:newparam'):
            surf = q(np_, 'c:surface/c:init_from'); samp = q(np_, 'c:sampler2D/c:source')
            if surf is not None: params[np_.get('sid')] = ('surface', surf.text)
            if samp is not None: params[np_.get('sid')] = ('sampler', samp.text)
        tex = q(eff, './/c:diffuse/c:texture')
        if tex is None: return None
        t = tex.get('texture')
        while t in params:
            kind, v = params[t]
            t = v
            if kind == 'surface': break
        return images.get(t, t)
    matimg = {}
    for m in qa(root, './/c:library_materials/c:material'):
        eff = byid[q(m, 'c:instance_effect').get('url')[1:]]
        matimg[m.get('id')] = effect_image(eff)

    def load_image(name):
        if not name: return Image.new('RGBA', (8, 8), (200, 200, 200, 255))
        base = os.path.basename(name.replace('file:///', '').replace('\\', '/'))
        for cand in (base, base + '.png', os.path.splitext(base)[0] + '.png'):
            p = os.path.join(texdir, cand)
            if os.path.exists(p): return Image.open(p).convert('RGBA')
        print('  texture not found:', name, '(grey instead)')
        return Image.new('RGBA', (8, 8), (200, 200, 200, 255))

    # joints from the visual scene
    joints, jindex = [], {}
    def walk(node, parent, pw):
        m = q(node, 'c:matrix')
        loc = np.array([float(x) for x in m.text.split()]).reshape(4, 4) if m is not None else np.eye(4)
        w = pw @ loc
        me = parent
        if node.get('type') == 'JOINT':
            me = len(joints); jindex[node.get('sid') or node.get('name')] = me; jindex[node.get('name')] = me
            joints.append({'name': node.get('name'), 'parent': parent, 'world': w})
        for c in qa(node, 'c:node'): walk(c, me, w)
    instances = []
    for vs in qa(root, './/c:library_visual_scenes/c:visual_scene'):
        for n in qa(vs, 'c:node'): walk(n, -1, np.eye(4))
        for ic in vs.iter('{%s}instance_controller' % ns['c']): instances.append(ic)
        for ig in vs.iter('{%s}instance_geometry' % ns['c']): instances.append(ig)

    mesh = Mesh(); mesh.joints = joints
    P, N, UV, F, FM, WT = [], [], [], [], [], []
    base = 0
    matslot = {}
    for inst in instances:
        bindmap = {im.get('symbol'): im.get('target')[1:] for im in inst.iter('{%s}instance_material' % ns['c'])}
        url = inst.get('url')[1:]
        ctrl = byid[url] if inst.tag.endswith('instance_controller') else None
        if skip:  # meshes left out by name (a rip's alternate faces, eyelids, hand poses)
            g = byid[q(ctrl, 'c:skin').get('source')[1:]] if ctrl is not None else byid[url]
            if re.search(skip, g.get('name') or g.get('id') or ''):
                continue
        if ctrl is not None:
            skin = q(ctrl, 'c:skin'); geom = byid[skin.get('source')[1:]]
            bsm = np.array([float(x) for x in q(skin, 'c:bind_shape_matrix').text.split()]).reshape(4, 4)
            jinputs = {i.get('semantic'): byid[i.get('source')[1:]] for i in qa(skin, 'c:joints/c:input')}
            jn = q(jinputs['JOINT'], 'c:Name_array').text.split()
            ibm = floats(jinputs['INV_BIND_MATRIX']).reshape(-1, 4, 4)
            vw = q(skin, 'c:vertex_weights')
            winputs = {i.get('semantic'): (int(i.get('offset')), byid[i.get('source')[1:]]) for i in qa(vw, 'c:input')}
            wvals = floats(winputs['WEIGHT'][1])
            vcount = [int(x) for x in q(vw, 'c:vcount').text.split()]
            v = [int(x) for x in q(vw, 'c:v').text.split()]
            per = []
            k = 0
            for c in vcount:
                lst = []
                for _ in range(c):
                    ji, wi = v[k + winputs['JOINT'][0]], v[k + winputs['WEIGHT'][0]]; k += 2
                    lst.append((jindex[jn[ji]], wvals[wi]))
                per.append(lst)
            # bind pose: the joints' world matrices from the inverse bind matrices
            for ji, name in enumerate(jn):
                joints[jindex[name]]['world'] = np.linalg.inv(ibm[ji]) @ np.eye(4)
                joints[jindex[name]]['bindFromSkin'] = True
        else:
            geom = byid[url]; bsm = np.eye(4); per = None
        m = q(geom, 'c:mesh')
        vpos = q(m, 'c:vertices')
        possrc = byid[q(vpos, "c:input[@semantic='POSITION']").get('source')[1:]]
        pos = floats(possrc).reshape(-1, stride(possrc))[:, :3]
        pos = (np.c_[pos, np.ones(len(pos))] @ bsm.T)[:, :3]
        for tri in qa(m, 'c:triangles'):
            inputs = qa(tri, 'c:input')
            nin = max(int(i.get('offset')) for i in inputs) + 1
            idx = np.array([int(x) for x in q(tri, 'c:p').text.split()]).reshape(-1, nin)
            off = {}
            for i in inputs:
                sem = i.get('semantic')
                if sem == 'TEXCOORD' and i.get('set', '0') != '0': continue
                off[sem] = (int(i.get('offset')), i.get('source')[1:])
            vi = idx[:, off['VERTEX'][0]]
            nsrc = byid[off['NORMAL'][1]] if 'NORMAL' in off else None
            tsrc = byid[off['TEXCOORD'][1]] if 'TEXCOORD' in off else None
            nrm = floats(nsrc).reshape(-1, stride(nsrc))[idx[:, off['NORMAL'][0]], :3] if nsrc is not None else np.zeros((len(idx), 3))
            uv = floats(tsrc).reshape(-1, stride(tsrc))[idx[:, off['TEXCOORD'][0]], :2] if tsrc is not None else np.zeros((len(idx), 2))
            nrm = nrm @ np.linalg.inv(bsm[:3, :3])
            sym = tri.get('material'); mat = bindmap.get(sym, sym)
            if mat not in matslot:
                matslot[mat] = len(mesh.materials); mesh.materials.append((mat, load_image(matimg.get(mat))))
            P.append(pos[vi]); N.append(nrm); UV.append(uv)
            F.append(np.arange(len(idx)).reshape(-1, 3) + base)
            FM.append(np.full(len(idx) // 3, matslot[mat]))
            WT += [per[i] for i in vi] if per else [[(0, 1.0)]] * len(vi)
            base += len(idx)
    mesh.P, mesh.N, mesh.UV = np.vstack(P), np.vstack(N), np.vstack(UV)
    mesh.F, mesh.FM = np.vstack(F), np.concatenate(FM)
    mesh.weights = WT
    mesh.dae = True
    # Z up (Blender's and many rips' choice; the game's is Y up): turned upright, -90 degrees about X,
    # positions, normals and joints together.
    up = q(root, 'c:asset/c:up_axis')
    if up is not None and up.text.strip().upper() == 'Z_UP':
        r3 = np.array([[1, 0, 0], [0, 0, 1], [0, -1, 0]], dtype=float)
        r4 = np.eye(4); r4[:3, :3] = r3
        mesh.P = mesh.P @ r3.T
        mesh.N = mesh.N @ r3.T
        for j in mesh.joints:
            j['world'] = r4 @ j['world']
        print('  Z-up model turned upright')
    return mesh


# ----------------------------------------------------------------------------------------------
# A skeleton for a T-posed mesh without one: Mario's joint names, fitted to the mesh

def auto_rig(mesh):
    P = mesh.P
    H = P[:, 1].max()
    W = np.abs(P[:, 0]).max()
    # arms: the vertices furthest out to the sides
    far = np.abs(P[:, 0]) > 0.75 * W
    armY = float(np.median(P[far, 1]))
    # torso half-width a little under the armpits
    band = (P[:, 1] > armY - 0.20 * H) & (P[:, 1] < armY - 0.10 * H)
    torso = float(np.percentile(np.abs(P[band, 0]), 95)) if band.any() else 0.3 * W
    shoulderX = min(torso * 0.95, 0.45 * W)
    wristX = 0.80 * W
    elbowX = (shoulderX + wristX) / 2
    # legs: the highest point where the space between them is still empty
    crotchY = 0.2 * H
    for y in np.linspace(0.02 * H, 0.6 * H, 120):
        sl = np.abs(P[:, 1] - y) < 0.01 * H
        if sl.sum() > 5 and (np.abs(P[sl, 0]) < 0.04 * W).any():
            crotchY = y; break
    low = P[:, 1] < crotchY * 0.6
    legX = float(np.median(np.abs(P[low, 0]))) if low.any() else 0.15 * W
    hipY = crotchY + 0.04 * H
    ankleY0 = 0.06 * H
    kneeY = (crotchY + 0.04 * H + ankleY0) / 2  # halfway between hip and ankle
    ankleY = 0.06 * H
    neckY = armY + 0.06 * H
    chestY = armY - 0.10 * H
    print('  fitted skeleton: height %.1f, arms at %.1f (shoulder %.1f, elbow %.1f, wrist %.1f), legs at x %.1f, crotch %.1f'
          % (H, armY, shoulderX, elbowX, wristX, legX, crotchY))
    # Mario's left side is +x in his model (his LegL1 sits at +x).
    J = []
    def add(name, parent, pos):
        m = np.eye(4); m[:3, 3] = pos
        J.append({'name': name, 'parent': parent, 'world': m}); return len(J) - 1
    root = add('All_Root', -1, (0, 0, 0))
    center = add('Center', root, (0, hipY + 0.02 * H, 0))
    jroot = add('JointRoot', center, (0, hipY + 0.01 * H, 0))
    hip = add('Hip', jroot, (0, hipY, 0))
    for side, s in (('L', 1), ('R', -1)):
        l1 = add('Leg%s1' % side, hip, (s * legX, hipY, 0))
        l2 = add('Leg%s2' % side, l1, (s * legX, kneeY, 0))
        add('Foot%s' % side, l2, (s * legX, ankleY, 0))
    sp1 = add('Spine1', jroot, (0, hipY + 0.03 * H, 0))
    sp2 = add('Spine2', sp1, (0, chestY, 0))
    head = add('Head', sp2, (0, neckY, 0))
    for side, s in (('L', 1), ('R', -1)):
        sh = add('Shoulder%s' % side, sp2, (s * shoulderX * 0.55, armY, 0))
        a1 = add('Arm%s1' % side, sh, (s * shoulderX, armY, 0))
        a2 = add('Arm%s2' % side, a1, (s * elbowX, armY, 0))
        add('Hand%s' % side, a2, (s * wristX, armY, 0))
    mesh.joints = J
    pos = {j['name']: j['world'][:3, 3] for j in J}
    # bones (joint that moves the bone, start, end)
    tip = lambda a, b, k=0.6: pos[b] + (pos[b] - pos[a]) * k
    bones = {'torso': [('Hip', pos['Hip'] - (0, 0.05 * H, 0), pos['Spine1']), ('Spine1', pos['Spine1'], pos['Spine2']),
                       ('Spine2', pos['Spine2'], pos['Head']), ('Head', pos['Head'], pos['Head'] + (0, 0.35 * H, 0))]}
    for side, s in (('L', 1), ('R', -1)):
        bones['arm' + side] = [('Shoulder' + side, pos['Shoulder' + side], pos['Arm%s1' % side]), ('Arm%s1' % side, pos['Arm%s1' % side], pos['Arm%s2' % side]),
                               ('Arm%s2' % side, pos['Arm%s2' % side], pos['Hand' + side]), ('Hand' + side, pos['Hand' + side], tip('Arm%s2' % side, 'Hand' + side, 0.8))]
        bones['leg' + side] = [('Leg%s1' % side, pos['Leg%s1' % side], pos['Leg%s2' % side]), ('Leg%s2' % side, pos['Leg%s2' % side], pos['Foot' + side]),
                               ('Foot' + side, pos['Foot' + side], pos['Foot' + side] + (0, -ankleY, 0.15 * H))]
    jid = {j['name']: i for i, j in enumerate(J)}
    def segdist(p, a, b):
        ab = b - a; t = np.clip(((p - a) @ ab) / max(ab @ ab, 1e-9), 0, 1)
        return np.linalg.norm(p - (a[None, :] + t[:, None] * ab[None, :]), axis=1)
    weights = []
    region = np.full(len(P), 'torso', dtype=object)
    for i, p in enumerate(P):
        x, y = p[0], p[1]
        if abs(x) > shoulderX * 0.9 and abs(y - armY) < 0.25 * H and y > chestY - 0.05 * H:
            region[i] = 'armL' if x > 0 else 'armR'
        elif y < hipY - 0.01 * H:
            region[i] = 'legL' if x > 0 else 'legR'
    for reg in set(region):
        sel = np.where(region == reg)[0]
        bl = bones[reg]
        d = np.stack([segdist(P[sel], a, b) for _, a, b in bl], 1)
        w = 1.0 / np.maximum(d, 1e-3) ** 4
        order = np.argsort(-w, 1)[:, :2]
        for row, vi in enumerate(sel):
            k0, k1 = order[row]
            w0, w1 = w[row, k0], w[row, k1]
            if len(bl) == 1 or w1 < 0.05 * w0: lst = [(jid[bl[k0][0]], 1.0)]
            else: lst = [(jid[bl[k0][0]], w0 / (w0 + w1)), (jid[bl[k1][0]], w1 / (w0 + w1))]
            weights.append((vi, lst))
    mesh.weights = [None] * len(P)
    for vi, lst in weights: mesh.weights[vi] = lst


# ----------------------------------------------------------------------------------------------
# Mario's skeleton layout (--mario-rig): the character rebuilt on Mario's own joints

def mario_skeleton(files_dir):
    """Mario's joints from the player's disc (ObjectData/Mario.arc, Mario.bdl): names, parents and
    rest world matrices (J3D: local = T * Rz * Ry * Rx * S)."""
    files = rarc_files(yaz0(open(os.path.join(files_dir, 'ObjectData', 'Mario.arc'), 'rb').read()))
    b = files['Mario.bdl']
    def block(tag):
        i = 0x20
        while i < len(b) - 8:
            if b[i:i + 4] == tag: return i
            i += struct.unpack_from('>I', b, i + 4)[0]
        sys.exit('Mario.bdl: no ' + tag.decode())
    j = block(b'JNT1')
    n = struct.unpack_from('>H', b, j + 8)[0]
    eo, ro, no = struct.unpack_from('>III', b, j + 12)
    nt = j + no
    names = []
    for k in range(struct.unpack_from('>H', b, nt)[0]):
        so = struct.unpack_from('>H', b, nt + 4 + k * 4 + 2)[0]
        names.append(b[nt + so:b.index(b'\0', nt + so)].decode())
    remap = struct.unpack_from('>%dH' % n, b, j + ro)
    inf = block(b'INF1'); p = inf + struct.unpack_from('>I', b, inf + 0x14)[0]
    parent, stack, last = [-1] * n, [-1], -1
    while True:
        t, v = struct.unpack_from('>HH', b, p); p += 4
        if t == 0: break
        if t == 1: stack.append(last)
        elif t == 2: stack.pop()
        elif t == 0x10: parent[v] = stack[-1]; last = v
    J = []
    for i in range(n):
        e = j + eo + remap[i] * 0x40
        s = struct.unpack_from('>3f', b, e + 4); r = struct.unpack_from('>3h', b, e + 16); t = struct.unpack_from('>3f', b, e + 24)
        loc = np.eye(4); loc[:3, :3] = rot_xyz(*[v * math.pi / 32768 for v in r]) * np.array(s)[None, :]; loc[:3, 3] = t
        w = (J[parent[i]]['world'] @ loc) if parent[i] >= 0 else loc
        J.append({'name': names[i], 'parent': parent[i], 'world': w})
    return J


# Where each of Mario's joints sits on the character's own skeleton: candidate names, first found
# wins (Mario Kart 8 rips: Skl_Root, LegL, KneeL, ArmL, ElbowL...; Super Mario 3D World's and the
# fitted skeleton use Mario's own names).
MARIO_RIG_ALIASES = {
    'JointRoot': ['JointRoot', 'Skl_Root', 'Hip', 'Center'],
    'Hip': ['Hip', 'Waist', 'Skl_Root'],
    'LegL1': ['LegL1', 'LegL', 'ThighL'], 'LegL2': ['LegL2', 'KneeL', 'CalfL'], 'FootL': ['FootL', 'AnkleL'],
    'LegR1': ['LegR1', 'LegR', 'ThighR'], 'LegR2': ['LegR2', 'KneeR', 'CalfR'], 'FootR': ['FootR', 'AnkleR'],
    'Spine1': ['Spine1', 'Spine'], 'Spine2': ['Spine2', 'Chest'], 'Head': ['Head', 'Neck'],
    'ShoulderL': ['ShoulderL', 'ClavicleL'], 'ArmL1': ['ArmL1', 'ArmL', 'UpperArmL'], 'ArmL2': ['ArmL2', 'ElbowL', 'ForeArmL'], 'HandL': ['HandL', 'WristL'],
    'ShoulderR': ['ShoulderR', 'ClavicleR'], 'ArmR1': ['ArmR1', 'ArmR', 'UpperArmR'], 'ArmR2': ['ArmR2', 'ElbowR', 'ForeArmR'], 'HandR': ['HandR', 'WristR'],
}


def mario_rig(mesh, files_dir, overrides=None, skirt=None, skirt_follow=0.35, keep=None):
    """Rebuilds the model on Mario's skeleton: his 30 joints, with his rest orientations, placed
    where the character's own joints are, so the runtime copies Mario's turns joint for joint and
    only the bone lengths are the character's. Every original joint's skin weight goes to the Mario
    joint it maps to, or to the one its nearest mapped ancestor maps to (fingers to the hand; hair,
    cap and moustache to the head). The mesh must stand in Mario's rest pose: a T-pose, arms level
    along X, legs straight down.
    skirt: a regex for a dress's own joints. Their vertices are not welded to the hips: each takes a
    share of the thigh on its side (Mario's LegL1 / LegR1), none at the waist and `skirt_follow` at
    the knees and below, both thighs alike at the middle, so the hem swings with the legs without
    the dress stretching like trousers.
    keep: a regex for joints kept as joints of their own after Mario's (long hair, ponytails), each
    hanging from the nearest kept or Mario joint above it, with its own rest pose; Galaxy2Coop swings
    them on a spring."""
    M = mario_skeleton(files_dir)
    old = mesh.joints
    oid = {j['name']: i for i, j in enumerate(old)}
    alias = dict(MARIO_RIG_ALIASES)
    for k, v in (overrides or {}).items(): alias[k] = [v] if isinstance(v, str) else v
    found = {}      # Mario joint -> old joint
    for mj in M:
        for cand in alias.get(mj['name'], []):
            if cand in oid and oid[cand] not in found.values(): found[mj['name']] = oid[cand]; break
    for need in ('JointRoot', 'LegL1', 'LegL2', 'FootL', 'LegR1', 'LegR2', 'FootR', 'Spine1', 'Head', 'ArmL1', 'ArmL2', 'HandL', 'ArmR1', 'ArmR2', 'HandR'):
        if need not in found: sys.exit('--mario-rig: no joint for Mario\'s %s (give it with --rig-map %s=<joint>)' % (need, need))
    opos = lambda i: old[i]['world'][:3, 3].copy()
    mpos = {j['name']: j['world'][:3, 3] for j in M}
    ratio = opos(found['JointRoot'])[1] / max(mpos['JointRoot'][1], 1e-6)
    pos = {}
    for mj in M:
        nm = mj['name']
        if nm in found: pos[nm] = opos(found[nm])
    # the rest: Hip and the spine between pelvis and head if missing, Center above the pelvis as
    # Mario's is, his cap/eye/face anchors and hand tips on their parent, the roots at the feet
    if 'Hip' not in pos: pos['Hip'] = pos['JointRoot'] + (mpos['Hip'] - mpos['JointRoot']) * ratio
    if 'Spine1' not in pos: pos['Spine1'] = pos['JointRoot']
    if 'Spine2' not in pos: pos['Spine2'] = (pos['Spine1'] + pos['Head']) / 2
    for side in 'LR':
        if 'Shoulder' + side not in pos: pos['Shoulder' + side] = (pos['Spine2'] + pos['Arm%s1' % side]) / 2
    pos['Center'] = pos['JointRoot'] + (mpos['Center'] - mpos['JointRoot']) * ratio
    pos['All_Root'] = np.array([pos['JointRoot'][0], 0.0, pos['JointRoot'][2]]); pos['PartsControl'] = pos['All_Root']
    for mj in M:
        if mj['name'] not in pos: pos[mj['name']] = pos[M[mj['parent']]['name']]
    J = []
    for mj in M:
        w = mj['world'].copy()
        r = w[:3, :3]; u, _, vt = np.linalg.svd(r); w[:3, :3] = u @ vt
        w[:3, 3] = pos[mj['name']]
        J.append({'name': mj['name'], 'parent': mj['parent'], 'world': w})
    nid = {j['name']: i for i, j in enumerate(J)}
    target = {}
    for mname, oi in found.items(): target[oi] = nid[mname]
    kept = 0
    for oi, oj in enumerate(old):  # (parents come before children in the joint list)
        if not keep or oi in target or not re.search(keep, oj['name']) or oj['name'] in nid: continue
        a = oj['parent']
        while a >= 0 and a not in target: a = old[a]['parent']
        J.append({'name': oj['name'], 'parent': target[a] if a >= 0 else nid['Head'], 'world': oj['world'].copy()})
        target[oi] = len(J) - 1; kept += 1
    if keep: print('  %d joints kept for swinging: %s' % (kept, ', '.join(j['name'] for j in J[len(M):])))
    def dest(oi):
        a = oi
        while a >= 0 and a not in target: a = old[a]['parent']
        return target[a] if a >= 0 else nid['JointRoot']
    tgt = [dest(i) for i in range(len(old))]
    isSkirt = [bool(skirt and re.search(skirt, j['name'])) for j in old]
    waist, knee = pos['Hip'][1], pos['LegL2'][1]
    spread = max(abs(pos['LegL1'][0]) * 2, 1e-3)
    W, nskirt = [], 0
    for vi, lst in enumerate(mesh.weights):
        acc = {}
        lst = lst or [(0, 1.0)]
        for oi, w in lst:
            acc[tgt[oi]] = acc.get(tgt[oi], 0) + w
        s = sum(acc.values()) or 1
        acc = {k: v / s for k, v in acc.items()}
        if skirt and isSkirt[max(lst, key=lambda x: x[1])[0]]:
            x, y = mesh.P[vi, 0], mesh.P[vi, 1]
            f = skirt_follow * min(max((waist - y) / max(waist - knee, 1e-3), 0.0), 1.0)
            left = min(max(0.5 + x / (2 * spread), 0.0), 1.0)
            acc = {nid['Hip']: 1 - f, nid['LegL1']: f * left, nid['LegR1']: f * (1 - left)}
            nskirt += 1
        W.append([(k, v) for k, v in acc.items() if v > 1e-4])
    if skirt: print('  dress: %d vertices share the thighs (up to %.2f)' % (nskirt, skirt_follow))
    mesh.joints, mesh.weights = J, W
    print('  Mario\'s skeleton: ' + ', '.join('%s<-%s' % (m, old[o]['name']) for m, o in found.items() if old[o]['name'] != m) +
          '; pelvis height %.1f (Mario %.1f)' % (pos['JointRoot'][1], mpos['JointRoot'][1]))


# ----------------------------------------------------------------------------------------------
# J3D pieces

def euler_xyz(r):
    """J3D rotation (R = Rz * Ry * Rx) angles in radians."""
    sy = -r[2, 0]
    b = math.asin(max(-1.0, min(1.0, sy)))
    if abs(sy) < 0.9999:
        a = math.atan2(r[2, 1], r[2, 2]); c = math.atan2(r[1, 0], r[0, 0])
    else:
        a = math.atan2(-r[1, 2], r[1, 1]); c = 0.0
    return a, b, c


def rot_xyz(a, b, c):
    ca, sa, cb, sb, cc, sc = math.cos(a), math.sin(a), math.cos(b), math.sin(b), math.cos(c), math.sin(c)
    return np.array([[cb * cc, sa * sb * cc - ca * sc, ca * sb * cc + sa * sc],
                     [cb * sc, sa * sb * sc + ca * cc, ca * sb * sc - sa * cc],
                     [-sb, sa * cb, ca * cb]])


def name_table(names):
    def key(s):
        k = 0
        for ch in s.encode(): k = (k * 3 + ch) & 0xFFFF
        return k
    head = struct.pack('>HH', len(names), 0xFFFF)
    strs = b''; ents = b''
    base = 4 + 4 * len(names)
    for n in names:
        ents += struct.pack('>HH', key(n), base + len(strs)); strs += n.encode() + b'\0'
    return head + ents + strs


def pad(b, a=32, fill=b'\0'):
    return b + fill * ((-len(b)) % a)


def section(tag, body):
    data = pad(body, 32)
    return tag + struct.pack('>I', len(data) + 8) + data if False else pad(tag + struct.pack('>I', 0) + body, 32)


def finish_section(b):
    return b[:4] + struct.pack('>I', len(b)) + b[8:]


def encode_cmpr(img, cut=False):
    # cut: a cut-out texture (alpha 0 or 255): a block with any clear texel uses CMPR's three-colour
    # mode, its fourth index clear. A quarter of RGB5A3's size, so a sharper texture costs no more
    rgba = np.asarray(img.convert('RGBA'), dtype=np.int32)
    a = rgba[:, :, :3]
    clear = rgba[:, :, 3] < 128
    h, w = a.shape[:2]
    out = bytearray()
    def c565(c): return ((c[0] >> 3) << 11) | ((c[1] >> 2) << 5) | (c[2] >> 3)
    def u565(v): return np.array([((v >> 11) & 31) * 255 // 31, ((v >> 5) & 63) * 255 // 63, (v & 31) * 255 // 31])
    for ty in range(0, h, 8):
        for tx in range(0, w, 8):
            for sub in range(4):
                bx, by = tx + (sub & 1) * 4, ty + (sub >> 1) * 4
                blk = a[by:by + 4, bx:bx + 4].reshape(16, 3)
                cb = clear[by:by + 4, bx:bx + 4].reshape(16)
                if cut and cb.any():
                    out += cmpr_cut_block(blk, cb, c565, u565)
                    continue
                lum = blk @ np.array([299, 587, 114])
                c0, c1 = c565(blk[lum.argmax()]), c565(blk[lum.argmin()])
                if c0 == c1:
                    if (c0 & 31) < 31: c0 += 1
                    else: c1 -= 1
                if c0 < c1: c0, c1 = c1, c0
                p0, p1 = u565(c0), u565(c1)
                pal = np.stack([p0, p1, (2 * p0 + p1) // 3, (p0 + 2 * p1) // 3])
                idx = ((blk[:, None, :] - pal[None, :, :]) ** 2).sum(2).argmin(1)
                bits = 0
                for k in range(16): bits |= int(idx[k]) << (30 - 2 * k)
                out += struct.pack('>HHI', c0, c1, bits)
    return bytes(out)


def cmpr_cut_block(blk, cb, c565, u565):
    # three colours (c0 <= c1: c0, c1, their middle) and clear (index 3)
    solid = blk[~cb]
    if len(solid):
        lum = solid @ np.array([299, 587, 114])
        c0, c1 = c565(solid[lum.argmin()]), c565(solid[lum.argmax()])
    else:
        c0 = c1 = 0
    if c0 > c1: c0, c1 = c1, c0
    p0, p1 = u565(c0), u565(c1)
    pal = np.stack([p0, p1, (p0 + p1) // 2])
    idx = ((blk[:, None, :] - pal[None, :, :]) ** 2).sum(2).argmin(1)
    idx[cb] = 3
    bits = 0
    for k in range(16): bits |= int(idx[k]) << (30 - 2 * k)
    return struct.pack('>HHI', c0, c1, bits)


def encode_rgb5a3(img):
    a = np.asarray(img.convert('RGBA'), dtype=np.int32)
    h, w = a.shape[:2]
    out = bytearray()
    for ty in range(0, h, 4):
        for tx in range(0, w, 4):
            for y in range(4):
                for x in range(4):
                    r, g, b, al = a[ty + y, tx + x]
                    if al >= 224: v = 0x8000 | ((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3)
                    else: v = ((al >> 5) << 12) | ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4)
                    out += struct.pack('>H', v)
    return bytes(out)


def fill_outside_uv(img, tris):
    # Texels no triangle uses take the colour of the nearest one that is used, so the shrink and the
    # game's filtering never mix a neighbouring piece's colour (or a ripped texture's blurry halo)
    # into a piece's edge: those mixes showed as pale jagged fringes at seams and outlines.
    from PIL import ImageDraw
    from scipy import ndimage
    w, h = img.size
    mask = Image.new('L', (w, h), 0)
    draw = ImageDraw.Draw(mask)
    for t in tris:
        t = t - np.floor(t.min(0))  # (a repeating texture: the triangle's own tile)
        draw.polygon([(u * w, v * h) for u, v in t], fill=255)
    used = ndimage.binary_dilation(np.asarray(mask) > 0, iterations=2)  # (the pieces' own painted rims)
    if not used.any() or used.all():
        return img
    a = np.asarray(img.convert('RGBA'))
    iy, ix = ndimage.distance_transform_edt(~used, return_indices=True)[1]
    return Image.fromarray(a[iy, ix], 'RGBA')


def pow2(n, cap):
    p = 8
    while p < n and p < cap: p *= 2
    return p


# ----------------------------------------------------------------------------------------------
# Mario's face material, from the player's disc

def yaz0(d):
    if d[:4] != b'Yaz0': return d
    size = struct.unpack_from('>I', d, 4)[0]; out = bytearray(); i = 16
    while len(out) < size:
        code = d[i]; i += 1
        for bit in range(8):
            if len(out) >= size: break
            if code & (0x80 >> bit): out.append(d[i]); i += 1
            else:
                b1, b2 = d[i], d[i + 1]; i += 2
                dist = ((b1 & 15) << 8 | b2) + 1; n = b1 >> 4
                if n == 0: n = d[i] + 0x12; i += 1
                else: n += 2
                s = len(out) - dist
                for k in range(n): out.append(out[s + k])
    return bytes(out)


def rarc_files(d):
    be16 = lambda o: struct.unpack_from('>H', d, o)[0]; be32 = lambda o: struct.unpack_from('>I', d, o)[0]
    data, nodes, ents, strs = be32(12) + 32, be32(36) + 32, be32(44) + 32, be32(52) + 32
    out = {}
    def walk(ni):
        n = nodes + ni * 16
        for k in range(be16(n + 10)):
            e = ents + (be32(n + 12) + k) * 20
            name = d[strs + be16(e + 6):].split(b'\0')[0].decode()
            if name in ('.', '..'): continue
            if d[e + 4] & 2: walk(be32(e + 8))
            else: out[name] = d[data + be32(e + 8): data + be32(e + 8) + be32(e + 12)]
    walk(0)
    return out


def mario_material(files_dir):
    f = rarc_files(yaz0(open(os.path.join(files_dir, 'ObjectData', 'Mario.arc'), 'rb').read()))
    b = f['Mario.bdl']
    o = 0x20
    for _ in range(struct.unpack_from('>I', b, 0x0C)[0]):
        if b[o:o + 4] == b'MAT3': break
        o += struct.unpack_from('>I', b, o + 4)[0]
    size = struct.unpack_from('>I', b, o + 4)[0]
    sec = b[o:o + size]
    offs = list(struct.unpack_from('>30I', sec, 0x0C))
    n = struct.unpack_from('>H', sec, 8)[0]
    remap = struct.unpack_from('>%dH' % n, sec, offs[1])
    # material names
    nt = offs[2]; cnt = struct.unpack_from('>H', sec, nt)[0]
    names = [sec[nt + struct.unpack_from('>H', sec, nt + 4 + 4 * i + 2)[0]:].split(b'\0')[0].decode() for i in range(cnt)]
    face = remap[names.index('Face_v')]
    # each table as raw bytes: from its offset to the next offset (in order) or the section end
    present = sorted(set(x for x in offs if x))
    def blob(k):
        if not offs[k]: return None
        nxt = [x for x in present if x > offs[k]]
        return sec[offs[k]: nxt[0] if nxt else size]
    tables = [blob(k) for k in range(30)]
    entry = sec[offs[0] + face * 0x14C: offs[0] + (face + 1) * 0x14C]
    ind = sec[offs[3] + face * 0x138: offs[3] + (face + 1) * 0x138] if offs[3] else None
    return tables, entry, ind


def build_mat3(tables, entry, ind, mat_names, double_sided=None, cut=None, tex_rim=False):
    n = len(mat_names)
    t = list(tables)
    # Mario's face material: colour = 2 x (C0 (1 + light) + light x alpha0 + C1 (1 - light) + texture x
    # light), alpha0 (stage 0) a rim term from the lit alpha; the last stage's alpha is a constant.
    stages = [struct.unpack_from('>H', entry, 0xE4 + 2 * k)[0] for k in range(16)]
    tev = bytearray(t[20])
    def add_stage(si, edit):
        st = bytearray(t[20][si * 20: si * 20 + 20]); edit(st)
        tev.extend(st); return len(tev) // 20 - 1
    plain, cut_stages, cut_comp, cut_zloc = list(stages), None, None, None
    # tex_rim: the rim (stage 1's light x alpha0) taken times the light x the texture: the light alone
    # lit a black moustache or brows pale blue where they turn from the light (Mario's own dark
    # parts face forward); the texture alone made bright white wedges on white and yellow parts. A
    # stage put in first leaves texture x light in C2, which stage 1 then takes as its colour b.
    rim = tex_rim and stages[1] != 0xFFFF and stages[2] != 0xFFFF and stages[3] == 0xFFFF
    if rim:
        def tex_light(st):
            st[1:9] = bytes([15, 8, 10, 15, 0, 0, 0, 1])  # 0 + TEXC x RASC, no scale, clamped
            st[9] = 3                                    # into C2
            st[10:18] = bytes([7, 7, 7, 0, 0, 0, 0, 1])  # alpha: APREV as it is
            st[18] = 0
        plain[1:4] = [add_stage(stages[2], tex_light), add_stage(stages[1], lambda st: st.__setitem__(2, 6)), stages[2]]  # colour b: C2
        nums = list(t[19])
        if 4 not in nums: nums.append(4)
        four = nums.index(4)  # (the stage count's index)
        t[19] = bytes(nums)
    # cut: materials whose texture is a cut-out (a sheet of round pieces). That material does no
    # alpha test, so a cut-out piece drew as a full square: the last stage's alpha becomes the
    # texture's, alpha >= 128 passes, and the depth test comes after the texture
    if cut and any(cut):
        cut_stages = list(plain)
        last = max(k for k in range(16) if plain[k] != 0xFFFF)
        def alpha_tex(st):
            st[10:14] = bytes([7, 7, 7, 4]); st[14] = 0  # d = TEXA
        cut_stages[last] = add_stage(plain[last], alpha_tex)
        comps = [t[24][k * 8: k * 8 + 8] for k in range(len(t[24]) // 8)]
        want = bytes([6, 0x80, 0, 3, 0xFF, 0xFF, 0xFF, 0xFF])  # GEQUAL 128 AND LEQUAL 255
        if want not in comps: comps.append(want)
        cut_comp = comps.index(want)
        t[24] = b''.join(comps)
        zl = list(t[27])
        if 0 not in zl: zl.append(0)
        cut_zloc = zl.index(0)
        t[27] = bytes(zl)
    t[20] = bytes(tev)
    # double_sided: a regex of material names drawn from both sides (GX_CULL_NONE): a dress is an open
    # shell, and seen from below (Mario's head-first dives and flights) its inside was see-through
    culls = [struct.unpack_from('>I', t[4], k * 4)[0] for k in range(len(t[4]) // 4)] if t[4] else []
    if double_sided:
        if 0 not in culls: culls.append(0)
        t[4] = b''.join(struct.pack('>I', c) for c in culls)
    ents = b''
    for i in range(n):
        e = bytearray(entry)
        struct.pack_into('>8H', e, 0x84, i, *([0xFFFF] * 7))  # texNo: this material's texture only
        if double_sided and re.search(double_sided, mat_names[i]): e[1] = culls.index(0)
        struct.pack_into('>16H', e, 0xE4, *plain)
        if rim:  # the stage put in at 1 takes stage 2's order, swap and constants; the rest move up one
            e[4] = four
            for at, size in ((0x9C, 1), (0xAC, 1), (0xBC, 2), (0x104, 2)):
                vals = e[at:at + 16 * size]
                e[at + size:at + 16 * size] = vals[:15 * size]
                e[at + size:at + 2 * size] = vals[2 * size:3 * size]
        if cut_stages and cut[i]:
            struct.pack_into('>16H', e, 0xE4, *cut_stages)
            e[5] = cut_zloc
            struct.pack_into('>H', e, 0x146, cut_comp)
        ents += bytes(e)
    t[0] = ents
    t[1] = struct.pack('>%dH' % n, *range(n))
    t[2] = name_table(mat_names)
    t[3] = ind * n if ind else None
    t[15] = struct.pack('>%dH' % n, *range(n))
    body = bytearray(b'MAT3' + b'\0' * 4 + struct.pack('>HH', n, 0xFFFF) + b'\0' * 120)
    offs = [0] * 30
    for k in range(30):
        if t[k] is None: continue
        while len(body) % 4: body += b'\0'
        offs[k] = len(body)
        body += t[k]
    struct.pack_into('>30I', body, 0x0C, *offs)
    return finish_section(pad(bytes(body)))


# ----------------------------------------------------------------------------------------------
# The BMD

def build_bmd(mesh, mat3, tex_size, flip_v):
    P, N, UV, F, FM = mesh.P, mesh.N, mesh.UV.copy(), mesh.F, mesh.FM
    if flip_v: UV[:, 1] = 1 - UV[:, 1]
    Nn = N / np.maximum(np.linalg.norm(N, axis=1, keepdims=True), 1e-9)
    J = mesh.joints
    nj = len(J)
    # rest pose as J3D will build it: local = parent^-1 * world, rotation as J3D Euler angles
    locals_, worlds = [], []
    for i, j in enumerate(J):
        pw = worlds[j['parent']] if j['parent'] >= 0 else np.eye(4)
        loc = np.linalg.inv(pw) @ j['world']
        r = loc[:3, :3]
        u, _, vt = np.linalg.svd(r); r = u @ vt  # drop any scale
        a, b, c = euler_xyz(r)
        q = lambda x: int(round(x / math.pi * 32768)) & 0xFFFF
        rot = (q(a), q(b), q(c))
        r2 = rot_xyz(*[((v + 0x8000) % 0x10000 - 0x8000) / 32768 * math.pi for v in rot])
        m = np.eye(4); m[:3, :3] = r2; m[:3, 3] = loc[:3, 3]
        locals_.append((rot, loc[:3, 3]))
        worlds.append(pw @ m)
    # envelopes: every vertex's weight set (single ones too: all draw matrices are weighted, so all
    # positions stay in model space)
    envs, env_of = [], []
    key_of = {}
    for vi in range(len(P)):
        w = mesh.weights[vi] or [(0, 1.0)]
        w = sorted(w, key=lambda x: -x[1])[:4]
        s = sum(x[1] for x in w) or 1
        k = tuple((j, round(x / s, 4)) for j, x in w)
        if k not in key_of: key_of[k] = len(envs); envs.append(k)
        env_of.append(key_of[k])
    env_of = np.array(env_of)
    # VTX1: fixed point like the game's own models (16 bits; normals with 14 fraction bits),
    # every value once; the display lists index each attribute on its own. A
    # model is loaded whole into the stage's heap, so its size is what a stage must spare.
    def fmt(attr, cnt, typ, frac): return struct.pack('>IIIBBBB', attr, cnt, typ, frac, 0xFF, 0xFF, 0xFF)
    def frac_for(a):  # the most fraction bits that keep every value in 16 bits
        m = max(float(np.abs(a).max()) if len(a) else 1.0, 1e-6)
        return max(0, min(14, int(math.floor(math.log2(32767.0 / m)))))
    def quant(a, frac, dt):
        lim = np.iinfo(dt)
        return np.clip(np.round(a * (1 << frac)), lim.min, lim.max).astype(dt)
    fp, fu = frac_for(P), frac_for(UV)
    uniq = []
    for q in (quant(P, fp, np.int16), quant(Nn, 14, np.int16), quant(UV, fu, np.int16)):
        vals, inv = np.unique(q, axis=0, return_inverse=True)
        uniq.append((vals, inv.reshape(-1)))
    (vP, iP), (vN, iN), (vU, iU) = uniq
    formats = fmt(9, 1, 3, fp) + fmt(10, 0, 3, 14) + fmt(13, 1, 3, fu) + fmt(0xFF, 1, 0, 0)
    body = bytearray(b'VTX1' + b'\0' * 4 + struct.pack('>I', 0x40) + b'\0' * 52)
    body += formats
    arrays = {}
    for slot, arr in ((0, vP.astype('>i2')), (1, vN.astype('>i2')), (5, vU.astype('>i2'))):
        body = bytearray(pad(bytes(body)))
        arrays[slot] = len(body)
        body += arr.tobytes()
    offs = [0] * 13
    for k, v in arrays.items(): offs[k] = v
    struct.pack_into('>13I', body, 0x0C, *offs)
    vtx1 = finish_section(pad(bytes(body)))
    # EVP1
    counts = bytes(len(e) for e in envs)
    idxs = b''.join(struct.pack('>H', j) for e in envs for j, _ in e)
    wts = b''.join(struct.pack('>f', w) for e in envs for _, w in e)
    inv = b''.join(np.linalg.inv(worlds[i])[:3, :4].astype('>f4').tobytes() for i in range(nj))
    body = bytearray(b'EVP1' + b'\0' * 4 + struct.pack('>HH', len(envs), 0xFFFF) + b'\0' * 16)
    o1 = len(body); body += counts; body = bytearray(pad(bytes(body), 2))
    o2 = len(body); body += idxs; body = bytearray(pad(bytes(body), 4))
    o3 = len(body); body += wts; body = bytearray(pad(bytes(body), 4))
    o4 = len(body); body += inv
    struct.pack_into('>4I', body, 0x0C, o1, o2, o3, o4)
    evp1 = finish_section(pad(bytes(body)))
    # DRW1: one weighted draw matrix per envelope, then the same list again: J3D sizes its table of
    # each draw matrix's main joint as (draw matrices - envelopes) and fills one entry per envelope
    # (the game's own models list their envelopes twice the same way).
    ndrw = 2 * len(envs)
    body = bytearray(b'DRW1' + b'\0' * 4 + struct.pack('>HH', ndrw, 0xFFFF) + b'\0' * 8)
    o1 = len(body); body += b'\1' * ndrw; body = bytearray(pad(bytes(body), 2))
    o2 = len(body); body += b''.join(struct.pack('>H', i % len(envs)) for i in range(ndrw))
    struct.pack_into('>2I', body, 0x0C, o1, o2)
    drw1 = finish_section(pad(bytes(body)))
    # JNT1
    lo, hi = P.min(0), P.max(0)
    radius = float(np.linalg.norm(hi - lo))
    ent = b''
    for i, (rot, t) in enumerate(locals_):
        ent += struct.pack('>HBB3f3hH3f7f', 0, 0, 0xFF, 1, 1, 1, *[(r + 0x8000) % 0x10000 - 0x8000 for r in rot], 0xFFFF, *t, radius, *lo, *hi)
    body = bytearray(b'JNT1' + b'\0' * 4 + struct.pack('>HH', nj, 0xFFFF) + b'\0' * 12)
    o1 = len(body); body += ent
    o2 = len(body); body += b''.join(struct.pack('>H', i) for i in range(nj)); body = bytearray(pad(bytes(body), 4))
    o3 = len(body); body += name_table([j['name'] for j in J])
    struct.pack_into('>3I', body, 0x0C, o1, o2, o3)
    jnt1 = finish_section(pad(bytes(body)))
    # SHP1: one shape per material, packets of at most 10 draw matrices
    shapes = []  # (packets: list of (slots, dl bytes)), bbox
    for m in range(len(mesh.materials)):
        tris = F[FM == m]
        if not len(tris): shapes.append(None); continue
        packets = []
        cur_slots, cur_tris = [], []
        def flush():
            if not cur_tris: return
            dl = bytearray(struct.pack('>BH', 0x90, len(cur_tris) * 3))
            for tri in cur_tris:
                for v in tri:
                    dl += struct.pack('>BHHH', cur_slots.index(env_of[v]) * 3, iP[v], iN[v], iU[v])
            packets.append((list(cur_slots), pad(bytes(dl), 32)))
        for tri in tris:
            need = [e for e in dict.fromkeys(env_of[tri]) if e not in cur_slots]
            if len(cur_slots) + len(need) > 10:
                flush(); cur_slots, cur_tris = [], []
                need = list(dict.fromkeys(env_of[tri]))
            cur_slots += need; cur_tris.append(tri)
        flush()
        pts = P[np.unique(tris)]
        shapes.append((packets, pts.min(0), pts.max(0)))
    used = [i for i, s in enumerate(shapes) if s]
    attrs = struct.pack('>8I', 0, 1, 9, 3, 10, 3, 13, 3) + struct.pack('>2I', 0xFF, 0)
    mtx_table, mtx_data, prims, locs, ents = b'', b'', b'', b'', b''
    first_md = 0; first_pk = 0; mtx_count = 0
    for si in used:
        packets, smin, smax = shapes[si]
        ents += struct.pack('>BBHHHHH7f', 3, 0xFF, len(packets), 0, first_md, first_pk, 0xFFFF,
                            float(np.linalg.norm(smax - smin) / 2), *smin, *smax)
        for slots, dl in packets:
            mtx_data += struct.pack('>HHI', slots[0], len(slots), mtx_count)
            mtx_table += b''.join(struct.pack('>H', s) for s in slots); mtx_count += len(slots)
            locs += struct.pack('>II', len(dl), len(prims)); prims += dl
        first_md += len(packets); first_pk += len(packets)
    body = bytearray(b'SHP1' + b'\0' * 4 + struct.pack('>HH', len(used), 0xFFFF) + b'\0' * 36)
    def put(blob, align=4):
        nonlocal body
        body = bytearray(pad(bytes(body), align)); o = len(body); body += blob; return o
    o_ent = put(ents); o_remap = put(b''.join(struct.pack('>H', i) for i in range(len(used))))
    o_attr = put(attrs); o_mtx = put(mtx_table); o_prim = put(prims, 32); o_md = put(mtx_data); o_loc = put(locs)
    struct.pack_into('>9I', body, 0x0C, o_ent, o_remap, 0, o_attr, o_mtx, o_prim, o_md, o_loc, 0)
    shp1 = finish_section(pad(bytes(body)))
    # INF1: the joint tree, with every material/shape pair under the root joint
    hier = b''
    children = {i: [k for k, j in enumerate(J) if j['parent'] == i] for i in range(nj)}
    def node(i, first):
        nonlocal hier
        hier += struct.pack('>HH', 0x10, i)
        kids = children[i]
        if first or kids: hier += struct.pack('>HH', 1, 0)
        depth = 0
        if first:  # material/shape pairs nested like the game's own models, the child joints innermost
            for shp, m in enumerate(used):
                hier += struct.pack('>HH', 0x11, shp) + struct.pack('>HH', 1, 0) + struct.pack('>HH', 0x12, shp) + struct.pack('>HH', 1, 0)
                depth += 2
        for k in kids: node(k, False)
        hier += struct.pack('>HH', 2, 0) * depth
        if first or kids: hier += struct.pack('>HH', 2, 0)
    node(0, True)
    hier += struct.pack('>HH', 0, 0)
    body = bytearray(b'INF1' + b'\0' * 4 + struct.pack('>HHIII', 2, 0xFFFF, sum(len(shapes[s][0]) for s in used), len(P), 0x18))
    body += hier
    inf1 = finish_section(pad(bytes(body)))
    # MAT3: materials in shape order
    # TEX1 (first: a cut-out texture changes its material). An opaque texture is CMPR; one whose
    # alpha is only clear or solid (a sheet of round pieces) CMPR with a clear index; any other with
    # alpha RGB5A3
    hdrs, datas, cuts = [], [], []
    for m in used:
        img = fill_outside_uv(mesh.materials[m][1], UV[F[FM == m]])
        w, h = pow2(img.width, tex_size), pow2(img.height, tex_size)
        img = img.resize((w, h), Image.LANCZOS)
        if m in getattr(mesh, 'hard_alpha', ()):  # (a cut-out stays clear or solid once resized)
            rgba = np.asarray(img.convert('RGBA')).copy(); rgba[..., 3] = np.where(rgba[..., 3] >= 128, 255, 0)
            img = Image.fromarray(rgba, 'RGBA')
        al = np.asarray(img.convert('RGBA'))[:, :, 3]
        alpha = al.min() < 250
        cut = alpha and float(((al > 32) & (al < 224)).mean()) < 0.03
        if cut: data, fm = encode_cmpr(img, cut=True), 14
        elif alpha: data, fm = encode_rgb5a3(img), 5
        else: data, fm = encode_cmpr(img), 14
        hdrs.append((fm, w, h)); datas.append(data); cuts.append(cut)
    mat3b = mat3(['%s_v' % mesh.materials[m][0][:20] for m in used], cuts)
    body = bytearray(b'TEX1' + b'\0' * 4 + struct.pack('>HHII', len(used), 0xFFFF, 0x20, 0) + b'\0' * 12)
    hstart = len(body)  # 0x20
    body += b'\0' * (0x20 * len(used))
    # textures named after their materials (PeachSkinMat00, PeachSkirtBodyMat00...): the game's power-up
    # tints leave skin, eyes, hair and metal by name
    tex_names, seen = [], set()
    for i, m in enumerate(used):
        n = re.sub(r'[^A-Za-z0-9_]', '', mesh.materials[m][0])[:24] or 'tex'
        while n in seen: n = n[:21] + '%d' % i
        seen.add(n); tex_names.append(n)
    names_off = len(body); body += name_table(tex_names)
    for i, ((fm, w, h), data) in enumerate(zip(hdrs, datas)):
        body = bytearray(pad(bytes(body), 32))
        dpos = len(body); body += data
        hdr = struct.pack('>BBHHBBBBHIBBBBBBbbBBhI', fm, 0, w, h, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 0, 0,
                          dpos - (hstart + 0x20 * i))
        body[hstart + 0x20 * i: hstart + 0x20 * (i + 1)] = hdr
    struct.pack_into('>I', body, 0x10, names_off)
    tex1 = finish_section(pad(bytes(body)))
    secs = [inf1, vtx1, evp1, drw1, jnt1, shp1, mat3b, tex1]
    total = 0x20 + sum(len(s) for s in secs)
    return b'J3D2bmd3' + struct.pack('>II', total, len(secs)) + b'SVR3' + b'\xff' * 12 + b''.join(secs)


# ----------------------------------------------------------------------------------------------
# RARC

def build_rarc(dirname, files):
    def key(s):
        k = 0
        for ch in s.encode(): k = (k * 3 + ch) & 0xFFFF
        return k
    strs = b'.\0..\0'
    def addstr(s):
        nonlocal strs
        o = len(strs); strs += s.encode() + b'\0'; return o
    root_name = addstr(dirname)
    entries = b''; data = b''
    for i, (name, blob) in enumerate(files):
        no = addstr(name)
        entries += struct.pack('>HHBBHIII', i, key(name), 0x11, 0, no, len(data), len(blob), 0)
        data += pad(blob, 32)
    entries += struct.pack('>HHBBHIII', 0xFFFF, key('.'), 0x02, 0, 0, 0, 0x10, 0)
    entries += struct.pack('>HHBBHIII', 0xFFFF, key('..'), 0x02, 0, 2, 0xFFFFFFFF, 0x10, 0)
    nfiles = len(files)
    nodes = b'ROOT' + struct.pack('>IHHI', root_name, key(dirname), nfiles + 2, 0)
    info_size = 0x20
    node_off = info_size
    ent_off = pad(b'\0' * (node_off + len(nodes)), 32).__len__()
    str_off = pad(b'\0' * (ent_off + len(entries)), 32).__len__()
    strs = pad(strs, 32)
    data_off = str_off + len(strs)
    info = struct.pack('>IIIIIIHBB', 1, node_off, nfiles + 2, ent_off, len(strs), str_off, nfiles, 1, 0) + b'\0' * 4
    block = bytearray(info)
    block += nodes; block = bytearray(pad(bytes(block), 32))
    block += entries; block = bytearray(pad(bytes(block), 32))
    block += strs
    assert len(block) == data_off
    block += data
    header = b'RARC' + struct.pack('>IIIIIII', 0x20 + len(block), 0x20, data_off, len(data), len(data), 0, 0)
    return header + bytes(block)


# ----------------------------------------------------------------------------------------------
# Star.brk: a TEV register animation (J3D1brk1, TRK1) holding each material's own C0 colour, one key
# each, for Galaxy2Coop's Rainbow Star. The game builds its display list patches for the registers a
# model's colour animations touch (MaterialAnmBuffer, at the model's set-up), so once this is played
# (MR::startBrk) the runtime can give C0 other values each frame (J3DAnmTevRegKey::getTevColorReg):
# the costume flashes through the colours as Mario does. Its length, STAR_BRK_FRAMES, is how the
# runtime tells it apart from other colour animations.

STAR_BRK_FRAMES = 1234


def bmd_materials_c0(bmd):
    """Each material's name and its TEV colour register 0 (GXColorS10), from a BMD's MAT3."""
    o = 0x20
    while bmd[o:o + 4] != b'MAT3': o += struct.unpack_from('>I', bmd, o + 4)[0]
    sec = bmd[o:]
    n = struct.unpack_from('>H', sec, 8)[0]
    offs = struct.unpack_from('>30I', sec, 0x0C)
    remap = struct.unpack_from('>%dH' % n, sec, offs[1])
    nt = offs[2]
    names = [sec[nt + struct.unpack_from('>H', sec, nt + 4 + 4 * i + 2)[0]:].split(b'\0')[0].decode() for i in range(n)]
    out = []
    for i in range(n):
        e = sec[offs[0] + remap[i] * 0x14C: offs[0] + (remap[i] + 1) * 0x14C]
        ci = struct.unpack_from('>H', e, 0xDC)[0]
        c0 = struct.unpack_from('>4h', sec, offs[17] + ci * 8) if ci != 0xFFFF and offs[17] else (0, 0, 0, 0)
        out.append((names[i], c0))
    return out


def build_star_brk(materials):
    n = len(materials)
    head = struct.pack('>BBHHH', 2, 0xFF, STAR_BRK_FRAMES, n, 0)  # loop, angle, length, colour / konst anims
    head += struct.pack('>4H', n, n, n, n) + struct.pack('>4H', 0, 0, 0, 0)
    anims = b''
    for i in range(n):
        for _ in range(4): anims += struct.pack('>HHH', 1, i, 0)  # one key, at index i, no tangents
        anims += struct.pack('>B3x', 0)                            # C0
    tables = [b''.join(struct.pack('>h', c0[k]) for _, c0 in materials) for k in range(4)]
    remap = struct.pack('>%dH' % n, *range(n))
    names = name_table([m for m, _ in materials])
    body = bytearray(b'TRK1' + b'\0' * 4 + head + b'\0' * (14 * 4))
    def put(blob):
        nonlocal body
        while len(body) % 4: body += b'\0'
        at = len(body); body += blob; return at
    while len(body) % 32: body += b'\0'
    o_anim = put(anims)
    o_tab = [put(t) for t in tables]
    o_remap = put(remap)
    o_name = put(names)
    o_kname = put(name_table([]))  # (the game's own files keep an empty one for the konst colours)
    struct.pack_into('>14I', body, 0x20, o_anim, 0, o_remap, 0, o_name, o_kname, *o_tab, 0, 0, 0, 0)
    body = bytearray(pad(bytes(body), 32))
    struct.pack_into('>I', body, 4, len(body))
    total = 0x20 + len(body)
    return b'J3D1brk1' + struct.pack('>II', total, 1) + b'SVR1' + b'\xff' * 12 + bytes(body)


def add_star_brk(arc_path):
    """Adds (or replaces) Star.brk in an existing costume archive, for its model's materials."""
    data = yaz0(open(arc_path, 'rb').read())
    files = rarc_files(data)
    bmd = next(v for k, v in files.items() if k.endswith('.bmd') or k.endswith('.bdl'))
    info = 0x20
    node, strs = info + struct.unpack_from('>I', data, info + 4)[0], info + struct.unpack_from('>I', data, info + 0x14)[0]
    dirname = data[strs + struct.unpack_from('>I', data, node + 4)[0]:].split(b'\0')[0].decode()
    files['Star.brk'] = build_star_brk(bmd_materials_c0(bmd))
    order = [k for k in files if k != 'Star.brk'] + ['Star.brk']
    open(arc_path, 'wb').write(build_rarc(dirname, [(k, files[k]) for k in order]))
    print('  %s: Star.brk for %d materials' % (arc_path, len(bmd_materials_c0(bmd))))


def main():
    if len(sys.argv) > 2 and sys.argv[1] == '--add-star-brk':
        for path in sys.argv[2:]: add_star_brk(path)
        return
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('model'); ap.add_argument('name'); ap.add_argument('files'); ap.add_argument('out')
    ap.add_argument('--height', type=float, default=120.0)
    ap.add_argument('--textures', default=None)
    ap.add_argument('--tex-size', type=int, default=256)
    ap.add_argument('--tex-rim', action='store_true', help="the face material's rim light times the texture, not the light (a dark moustache or brows stay dark)")
    ap.add_argument('--flip-v', action='store_true', help='flip texture coordinates (on top of the default: flipped for .dae)')
    ap.add_argument('--dump-rig', default=None, help='write the fitted skeleton (a model without one) as JSON, in the model coordinates, and stop (for tools/blender_rig.py)')
    ap.add_argument('--skip', default=None, help='regex: leave out the meshes whose name matches (Collada; glTF: the mesh or its material)')
    ap.add_argument('--mario-rig', action='store_true', help="rebuild the model on Mario's own skeleton (his joints and rest orientations, the character's proportions), so every one of Mario's animations carries over as it is")
    ap.add_argument('--skirt', default=None, help="with --mario-rig: regex of a dress's own joints; its vertices take a share of the thighs instead of their joints")
    ap.add_argument('--skirt-follow', type=float, default=0.35, help="with --skirt: the thighs' share at the knees and below")
    ap.add_argument('--double-sided', default=None, help='regex of material names drawn from both sides (a dress, a cape: open shells seen from inside)')
    ap.add_argument('--part', default=None, help="cut out a static piece: regex of the materials it is made of (with --part-above), e.g. a crown from 'Metal|Glass'")
    ap.add_argument('--part-above', type=float, default=0.0, help='with --part: only triangles above this share of the whole model height (0..1)')
    ap.add_argument('--tint', action='append', default=None, help='REGEX=R,G,B: the textures of those materials multiplied by that colour (0..255 each; e.g. pale hair that would vanish on a white Boo)')
    ap.add_argument('--clear-skin', action='append', default=None, help="REGEX: the textures of those materials see-through where they are skin (or brown hair): the painted brows or eyes of a face, cut out")
    ap.add_argument('--keep-dark', action='append', default=None, help="REGEX[=SHARE]: the textures of those materials see-through but where they are dark (brows, a moustache); with SHARE only the dark blobs of at least that share of the texture (not the pupils)")
    ap.add_argument('--ghost', default=None, help="REGEX: those materials' textures painted as a Boo's own relief (its white, grey-blue at the edges): Wario's brows and moustache on his Boo, like Mario's")
    ap.add_argument('--part-move', default=None, help='with --part: X,Y,Z: the part moved by that much (finished part units) after it is sized, its pieces not (a crown lifted clear of the hair worn under it)')
    ap.add_argument('--part-skip-hue', default=None, help='with --part: LO,HI: leave out the triangles whose texture colour has a hue in that range (degrees), saturated: the hair round a crown on a one-texture model')
    ap.add_argument('--part-piece', action='append', default=None,
                    help='with --part (may be repeated): JSON of another piece added to the part: the triangles of "materials" (regex, default all) '
                    'whose centre is in "box" [x0, x1, y0, y1, z0, z1] (model units, default all) and, with "joints" (regex), whose vertices hang '
                    'mostly from such joints, and with "hue" [lo, hi] (degrees; "minsat", default 0.45), whose texture colour has such a hue, with "maxval", "minval" (0..1), "maxsat" one that dark, light or grey. Placed either by "anchor" [x, y, z] (model units): scaled by "scale" (a number or [x, y, z]) about it, '
                    'tilted by "pitch" degrees (its front up) and moved so it lands at "at" (the finished part units, as --height makes them); or, '
                    'without "anchor", where it is on the model relative to the part, then scaled by "scale" about "pivot" and moved by "move" '
                    '(finished part units). E.g. a princess hair on her Boo, worn with her crown. With "notjoints" (regex) not the triangles hanging '
                    'mostly from such joints; with "joint" (a name) and "joint_at" (a joint of the model) the piece hangs from a joint of its own at that '
                    'joint\'s place (a long hair the game swings)')
    ap.add_argument('--keep', default=None, help="with --mario-rig: regex of joints kept as joints of their own (long hair: they swing on a spring in Galaxy2Coop)")
    ap.add_argument('--rig-map', default=None, help="with --mario-rig: MarioJoint=joint,... where the automatic match (MARIO_RIG_ALIASES) gets it wrong")
    a = ap.parse_args()
    texdir = a.textures or os.path.join(os.path.dirname(a.model), '..', 'textures')
    if a.model.lower().endswith('.glb'): mesh = load_glb(a.model, a.skip)
    elif a.model.lower().endswith('.dae'): mesh = load_dae(a.model, texdir, a.skip)
    else: sys.exit('give a .glb or .dae model')
    print('  %d vertices, %d triangles, %d materials, %d joints' % (len(mesh.P), len(mesh.F), len(mesh.materials), len(mesh.joints)))
    for t in a.tint or []:
        rx, rgb = t.rsplit('=', 1)
        k = np.array([float(v) for v in rgb.split(',')]) / 255.0
        for i, (n, img) in enumerate(mesh.materials):
            if re.search(rx, n) and hasattr(img, 'convert'):
                arr = np.asarray(img.convert('RGBA'), float); arr[..., :3] *= k
                mesh.materials[i] = (n, Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), 'RGBA'))
                print('  tinted', n)
    def tri_hsv():
        # each triangle's texture colour at its UV centre (as loaded), as hue (degrees), saturation and value
        out = np.zeros((len(mesh.F), 3))
        for k, (_, img) in enumerate(mesh.materials):
            ids = np.where(mesh.FM == k)[0]
            if not len(ids) or not hasattr(img, 'getpixel'): continue
            rgb = np.asarray(img.convert('RGB'), float) / 255.0
            th, tw = rgb.shape[:2]
            uv = mesh.UV[mesh.F[ids]].mean(1)
            if getattr(mesh, 'dae', False) != a.flip_v: uv = np.c_[uv[:, 0], 1 - uv[:, 1]]  # (Collada: the texture's origin at its bottom)
            c = rgb[(np.floor((uv[:, 1] % 1) * th).astype(int)) % th, (np.floor((uv[:, 0] % 1) * tw).astype(int)) % tw]
            mx, mn = c.max(1), c.min(1); d = np.maximum(mx - mn, 1e-9)
            r, g, bb = c[:, 0], c[:, 1], c[:, 2]
            hue = np.where(mx == r, (g - bb) / d % 6, np.where(mx == g, (bb - r) / d + 2, (r - g) / d + 4)) * 60
            out[ids] = np.c_[hue, (mx - mn) / np.maximum(mx, 1e-9), mx]
        return out
    def islands():
        # each triangle's island: the triangles joined through vertices at the same place
        _, inv = np.unique(np.round(mesh.P, 5), axis=0, return_inverse=True)
        inv = inv.ravel(); par = np.arange(inv.max() + 1)
        def find(x):
            r = x
            while par[r] != r: r = par[r]
            while par[x] != r: par[x], x = r, par[x]
            return r
        for t in mesh.F:
            ra = find(inv[t[0]]); par[find(inv[t[1]])] = ra; par[find(inv[t[2]])] = ra
        comp = np.array([find(inv[t[0]]) for t in mesh.F])
        lo = np.full((comp.max() + 1, 3), 1e18); hi = np.full((comp.max() + 1, 3), -1e18)
        for k in range(3):
            np.minimum.at(lo, comp, mesh.P[mesh.F[:, k]]); np.maximum.at(hi, comp, mesh.P[mesh.F[:, k]])
        return comp, lo, hi
    def in_islands(boxes):
        # the triangles of the islands lying wholly in one of these boxes [x0, x1, y0, y1, z0, z1]
        comp, lo, hi = islands()
        if boxes and not isinstance(boxes[0], (list, tuple)): boxes = [boxes]
        ok = np.zeros(len(lo), bool)
        for b in boxes:
            b = np.array(b, float)
            ok |= (lo >= b[0::2]).all(1) & (hi <= b[1::2]).all(1)
        return ok[comp]
    def seen_from_front(skip, W=1024):
        # the triangles seen from the front (+z, looking down -z), the model's texture alpha counted;
        # the triangles in "skip" neither seen nor hiding any
        texs = [np.asarray(img.convert('RGBA'))[:, :, 3] if hasattr(img, 'convert') else None for _, img in mesh.materials]
        x0, y0 = mesh.P[:, 0].min(), mesh.P[:, 1].min()
        sc = (W - 1) / max(mesh.P[:, 0].max() - x0, mesh.P[:, 1].max() - y0)
        H = int((mesh.P[:, 1].max() - y0) * sc) + 2; Wd = int((mesh.P[:, 0].max() - x0) * sc) + 2
        zb = np.full((H, Wd), -1e18); idb = np.full((H, Wd), -1)
        fl = getattr(mesh, 'dae', False) != a.flip_v
        for ti in np.where(~skip)[0]:
            f = mesh.F[ti]; p = mesh.P[f]; X = (p[:, 0] - x0) * sc; Y = (p[:, 1] - y0) * sc; Z = p[:, 2]
            c0, c1 = int(np.floor(X.min())), int(np.ceil(X.max())); r0, r1 = int(np.floor(Y.min())), int(np.ceil(Y.max()))
            den = (Y[1] - Y[2]) * (X[0] - X[2]) + (X[2] - X[1]) * (Y[0] - Y[2])
            if abs(den) < 1e-12: continue
            xs, ys = np.meshgrid(np.arange(c0, c1 + 1) + 0.5, np.arange(r0, r1 + 1) + 0.5)
            l0 = ((Y[1] - Y[2]) * (xs - X[2]) + (X[2] - X[1]) * (ys - Y[2])) / den
            l1 = ((Y[2] - Y[0]) * (xs - X[2]) + (X[0] - X[2]) * (ys - Y[2])) / den
            l2 = 1 - l0 - l1
            ok = (l0 >= 0) & (l1 >= 0) & (l2 >= 0)
            z = l0 * Z[0] + l1 * Z[1] + l2 * Z[2]
            T = texs[mesh.FM[ti]]
            if T is not None:
                uv = mesh.UV[f]; u = l0 * uv[0, 0] + l1 * uv[1, 0] + l2 * uv[2, 0]; v = l0 * uv[0, 1] + l1 * uv[1, 1] + l2 * uv[2, 1]
                if fl: v = 1 - v
                th, tw = T.shape
                ok &= T[np.floor((v % 1) * th).astype(int) % th, np.floor((u % 1) * tw).astype(int) % tw] >= 128
            ok &= z > zb[r0:r1 + 1, c0:c1 + 1]
            zb[r0:r1 + 1, c0:c1 + 1][ok] = z[ok]; idb[r0:r1 + 1, c0:c1 + 1][ok] = ti
        out = np.zeros(len(mesh.F), bool); out[np.unique(idb[idb >= 0])] = True
        return out
    def is_skin(hsv):  # skin, its shading and brown hair: warm, somewhat saturated, not dark
        return ((hsv[..., 0] <= 50) | (hsv[..., 0] >= 340)) & (hsv[..., 1] >= 0.2) & (hsv[..., 2] >= 0.3)
    pieces = []
    for spec in (a.part_piece or []) if a.part else []:
        pc = json.loads(spec)
        x0, x1, y0, y1, z0, z1 = pc.get('box', [-1e9, 1e9, -1e9, 1e9, -1e9, 1e9])
        cen = mesh.P[mesh.F].mean(1)
        sel = np.array([bool(re.search(pc.get('materials', '.'), n)) for n, _ in mesh.materials])[mesh.FM] & \
            (cen[:, 0] >= x0) & (cen[:, 0] <= x1) & (cen[:, 1] >= y0) & (cen[:, 1] <= y1) & (cen[:, 2] >= z0) & (cen[:, 2] <= z1)
        if pc.get('islands'):  # and of the islands (pieces of mesh of their own: a moustache, eyeballs) wholly in these boxes
            sel &= in_islands(pc['islands'])
        skip = in_islands(pc['notislands']) if pc.get('notislands') else np.zeros(len(mesh.F), bool)
        sel &= ~skip  # and not of these (a cap, a nose), which hide nothing either
        if pc.get('visible'):  # and seen from the front (not the eyelids under the skin)
            sel &= seen_from_front(skip)
        if pc.get('notbox'):  # and not in this one
            u0, u1, v0, v1, w0, w1 = pc['notbox']
            sel &= ~((cen[:, 0] >= u0) & (cen[:, 0] <= u1) & (cen[:, 1] >= v0) & (cen[:, 1] <= v1) & (cen[:, 2] >= w0) & (cen[:, 2] <= w1))
        if pc.get('hue'):  # and their texture colour of that hue (degrees), saturated (a hair colour on a one-texture model)
            hsv = tri_hsv(); lo_, hi_ = pc['hue']
            sel &= (hsv[:, 0] >= lo_) & (hsv[:, 0] <= hi_) & (hsv[:, 1] >= pc.get('minsat', 0.45)) & (hsv[:, 2] >= 0.15)
        if any(k in pc for k in ('maxval', 'minval', 'maxsat')):  # and their texture colour this dark / light / grey
            hsv = tri_hsv()
            sel &= (hsv[:, 2] <= pc.get('maxval', 9)) & (hsv[:, 2] >= pc.get('minval', -1)) & (hsv[:, 1] <= pc.get('maxsat', 9))
        for key, want in (('joints', True), ('notjoints', False)):  # and hanging mostly from such joints (or not)
            if pc.get(key):
                jok = np.array([bool(re.search(pc[key], j['name'])) for j in mesh.joints])
                vok = np.array([bool(w) and jok[max(w, key=lambda t: t[1])[0]] for w in mesh.weights])
                sel &= (vok[mesh.F].sum(1) >= 2) == want
        if pc.get('joint_at'):  # its own joint's place: that joint of the model's (a hair's root)
            pc['_pivot'] = next(j['world'][:3, 3].copy() for j in mesh.joints if j['name'] == pc['joint_at'])
        used = np.unique(mesh.F[sel])
        remap = -np.ones(len(mesh.P), int); remap[used] = np.arange(len(used))
        pieces.append((mesh.P[used].copy(), mesh.N[used], mesh.UV[used], remap[mesh.F[sel]], mesh.FM[sel], pc))
        print('  piece: %d vertices, %d triangles' % (len(used), sel.sum()))
    for rx in a.clear_skin or []:  # (after the pieces are chosen: the skin hid what is under it)
        for i, (n, img) in enumerate(mesh.materials):
            if re.search(rx, n) and hasattr(img, 'convert'):
                arr = np.asarray(img.convert('RGBA'), float)
                c = arr[..., :3] / 255.0; mx, mn = c.max(-1), c.min(-1); d = np.maximum(mx - mn, 1e-9)
                hue = np.where(mx == c[..., 0], (c[..., 1] - c[..., 2]) / d % 6,
                               np.where(mx == c[..., 1], (c[..., 2] - c[..., 0]) / d + 2, (c[..., 0] - c[..., 1]) / d + 4)) * 60
                clear = is_skin(np.stack([hue, (mx - mn) / np.maximum(mx, 1e-9), mx], -1))
                arr[..., 3] = np.where(clear | (arr[..., 3] < 128), 0, 255)
                mesh.materials[i] = (n, Image.fromarray(arr.astype(np.uint8), 'RGBA'))
                mesh.hard_alpha = getattr(mesh, 'hard_alpha', set()) | {i}
                print('  skin cleared', n)
    for spec in a.keep_dark or []:  # (after the pieces are chosen, as --clear-skin)
        rx, _, minblob = spec.partition('=')
        for i, (n, img) in enumerate(mesh.materials):
            if re.search(rx, n) and hasattr(img, 'convert'):
                arr = np.asarray(img.convert('RGBA'), float)
                keep = (arr[..., :3].max(-1) <= 0.3 * 255) & (arr[..., 3] >= 128)
                if minblob:  # not the small dark spots (pupils): only the blobs of at least that share of the texture
                    import scipy.ndimage as nd
                    lab, nl = nd.label(keep)
                    big = np.r_[False, nd.sum(keep, lab, range(1, nl + 1)) >= float(minblob) * keep.size]
                    keep = big[lab]
                arr[..., 3] = np.where(keep, 255, 0)
                mesh.materials[i] = (n, Image.fromarray(arr.astype(np.uint8), 'RGBA'))
                mesh.hard_alpha = getattr(mesh, 'hard_alpha', set()) | {i}
                print('  dark kept', n)
    if a.ghost:  # what is left of those textures painted as a Boo's own relief: its white, shaded to a grey-blue at the edges
        from scipy.ndimage import distance_transform_edt
        fill, rim = np.array([153.0, 168, 183]), np.array([100.0, 113, 131])
        for i, (n, img) in enumerate(mesh.materials):
            if re.search(a.ghost, n) and hasattr(img, 'convert'):
                arr = np.asarray(img.convert('RGBA'), float)
                solid = arr[..., 3] >= 128
                t = np.clip(distance_transform_edt(solid) / max(3.0, img.width / 80.0), 0, 1)[..., None]
                arr[..., :3] = np.where(solid[..., None], rim + (fill - rim) * t, arr[..., :3])
                mesh.materials[i] = (n, Image.fromarray(arr.astype(np.uint8), 'RGBA'))
                print('  ghosted', n)
    if a.part:
        # a static piece (a crown): the chosen materials' triangles above the cut, one joint, no skin
        lo0, hi0 = mesh.P.min(0), mesh.P.max(0)
        cut = lo0[1] + (hi0[1] - lo0[1]) * a.part_above
        keepm = np.array([bool(re.search(a.part, n)) for n, _ in mesh.materials])
        sel = keepm[mesh.FM] & (mesh.P[mesh.F][:, :, 1].min(1) >= cut)
        if a.part_skip_hue:  # (not the hair under a crown: its texture colour's hue in that range, saturated)
            lo_, hi_ = map(float, a.part_skip_hue.split(','))
            hsv = tri_hsv()
            sel &= ~((hsv[:, 0] >= lo_) & (hsv[:, 0] <= hi_) & (hsv[:, 1] >= 0.45) & (hsv[:, 2] >= 0.15))
        F, FM = mesh.F[sel], mesh.FM[sel]
        used = np.unique(F)
        remap = -np.ones(len(mesh.P), int); remap[used] = np.arange(len(used))
        mesh.P, mesh.N, mesh.UV = mesh.P[used], mesh.N[used], mesh.UV[used]
        mesh.F, mesh.FM = remap[F], FM
        mesh.joints = [{'name': 'Root', 'parent': -1, 'world': np.eye(4)}]
        mesh.weights = [[(0, 1.0)]] * len(mesh.P)
        print('  part: %d vertices, %d triangles' % (len(mesh.P), len(mesh.F)))
    # stand it on its feet, H tall, centred (a part of pieces alone, --part matching nothing: placed as they say)
    if len(mesh.P):
        lo, hi = mesh.P.min(0), mesh.P.max(0)
        s = a.height / (hi[1] - lo[1])
        shift = np.array([(lo[0] + hi[0]) / 2, lo[1], (lo[2] + hi[2]) / 2])
    else:
        s, shift = 1.0, np.zeros(3)
    mesh.P = (mesh.P - shift) * s
    for j in mesh.joints:
        w = j['world'].copy(); w[:3, 3] = (w[:3, 3] - shift) * s
        j['world'] = w
    if a.part and a.part_move:
        mesh.P = mesh.P + np.array([float(v) for v in a.part_move.split(',')])
    weights = [[(0, 1.0)]] * len(mesh.P)
    for P, N, UV, F, FM, pc in pieces:  # (after the part is sized: the piece's place is in the finished part's units)
        jp = pc.get('_pivot')
        if jp is not None: P = np.vstack([P, jp])  # (its joint's place, moved as the piece is; taken off below)
        if 'anchor' in pc:
            P = (P - np.array(pc['anchor'])) * np.array(pc.get('scale', 1.0))
            t = math.radians(pc.get('pitch', 0.0))  # front (+z) up
            P = np.c_[P[:, 0], P[:, 1] * math.cos(t) + P[:, 2] * math.sin(t), -P[:, 1] * math.sin(t) + P[:, 2] * math.cos(t)]
            N = np.c_[N[:, 0], N[:, 1] * math.cos(t) + N[:, 2] * math.sin(t), -N[:, 1] * math.sin(t) + N[:, 2] * math.cos(t)]
            P = P + np.array(pc['at'])
        else:
            pivot = np.array(pc.get('pivot', [0.0, 0.0, 0.0]))
            P = ((P - shift) * s - pivot) * pc.get('scale', 1.0) + pivot + np.array(pc.get('move', [0.0, 0.0, 0.0]))
        ji = 0
        if jp is not None:
            P, placed = P[:-1], P[-1]
            # a joint of its own (a long hair Galaxy2Coop swings), at that place, under the part's root
            if pc.get('joint') and mesh.joints:
                w = np.eye(4); w[:3, 3] = placed
                mesh.joints.append({'name': pc['joint'], 'parent': 0, 'world': w})
                ji = len(mesh.joints) - 1
        if pc.get('front_normals'):  # normals from its placed shape, all turned to the front (a moustache's pointed backwards: lit white as a rim)
            fn = np.cross(P[F[:, 1]] - P[F[:, 0]], P[F[:, 2]] - P[F[:, 0]])
            fn *= np.where(fn[:, 2:3] < 0, -1.0, 1.0)
            N = np.zeros_like(P)
            for k in range(3): np.add.at(N, F[:, k], fn)
            ln = np.linalg.norm(N, axis=1, keepdims=True)
            N = np.where(ln > 1e-12, N / np.maximum(ln, 1e-12), np.array([0.0, 0.0, 1.0]))
        n0 = len(mesh.P)
        mesh.P = np.concatenate([mesh.P, P]); mesh.N = np.concatenate([mesh.N, N]); mesh.UV = np.concatenate([mesh.UV, UV])
        mesh.F = np.concatenate([mesh.F, F + n0]); mesh.FM = np.concatenate([mesh.FM, FM])
        weights = weights + [[(ji, 1.0)]] * len(P)
        mesh.weights = weights
    if not mesh.joints: auto_rig(mesh)
    if a.mario_rig:
        mario_rig(mesh, a.files, dict(kv.split('=', 1) for kv in a.rig_map.split(',')) if a.rig_map else None, a.skirt, a.skirt_follow, a.keep)
    if a.dump_rig:
        out = [{'name': j['name'], 'parent': j['parent'], 'pos': list(map(float, j['world'][:3, 3] / s + shift))} for j in mesh.joints]
        json.dump({'joints': out, 'height': float(hi[1] - lo[1])}, open(a.dump_rig, 'w'), indent=1)
        print('  wrote', a.dump_rig)
        return
    tables, entry, ind = mario_material(a.files)
    # Collada keeps OpenGL's texture origin (bottom left); the GameCube's is top left, like glTF's.
    flip = a.flip_v != getattr(mesh, 'dae', False)
    bmd = build_bmd(mesh, lambda names, cut=None: build_mat3(tables, entry, ind, names, a.double_sided, cut, a.tex_rim), a.tex_size, flip)
    arc = build_rarc(a.name.lower(), [(a.name + '.bmd', bmd), ('Star.brk', build_star_brk(bmd_materials_c0(bmd)))])
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    open(a.out, 'wb').write(arc)
    print('  wrote %s (%d bytes)' % (a.out, len(arc)))


if __name__ == '__main__':
    main()
