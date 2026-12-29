"""Makes costumes/ObjectData/YoshiSuit.arc: what Yoshi wears with a power-up, all of it in one model on his own skeleton.
Each material's name begins with the form it is for; the game shows those of the form he has.

    python yoshi_suit.py <folder of model2arc.py> <the disc's files folder> <out.arc>

model2arc.py writes the model file. Yoshi's skeleton and Mario's material are read from the disc. Needs numpy, scipy and Pillow."""
import math
import os
import random
import struct
import sys

import numpy as np
from PIL import Image

HEAD, SPINE, SHELL, HIP, GROUND = 'Head', 'Spine', 'Shell', 'Hip', 'Root'
# Joints that move nothing of his: the game turns the wings with them. Here they hang from his back, turned as that is.
WINGS = ('MarioPos', 'TonguePos')
WING_ROOTS = ((26, 95, -26), (-26, 95, -26))
# The boulder he rolls in hangs from one of them too, and is made around that joint.
BOULDER = WINGS[0]
BOULDER_RADIUS = 98
CUFFS = (('LegL2', 20.7), ('LegR2', -20.7))
TEXTURE_SIDE = 32


class Suit:
    def __init__(self):
        self.points, self.normals, self.uvs, self.weights = [], [], [], []
        self.faces, self.face_materials, self.materials = [], [], []
        self.boulder = range(0)

    def material(self, name, low, high, speckle=0.0):
        """A colour that goes from `low` at the bottom of a piece to `high` at its top."""
        rng = np.random.default_rng(7)
        up = np.linspace(1, 0, TEXTURE_SIDE)[:, None, None]
        colour = np.array(low) * (1 - up) + np.array(high) * up
        grain = 1 + speckle * rng.uniform(-1, 1, (TEXTURE_SIDE // 4, TEXTURE_SIDE // 4)).repeat(4, 0).repeat(4, 1)
        pixels = np.clip(np.broadcast_to(colour, (TEXTURE_SIDE, TEXTURE_SIDE, 3)) * grain[..., None], 0, 255)
        self.materials.append((name, Image.fromarray(pixels.astype(np.uint8)).convert('RGBA')))
        return len(self.materials) - 1

    def grid(self, material, rows, weights):
        """A skin over rows of points, each row a ring. `weights` is a joint's name, or gives a point's joints and shares."""
        first, wide = len(self.points), len(rows[0])
        rows = np.array(rows, float)
        along = np.gradient(rows, axis=0)
        around = np.roll(rows, -1, 1) - np.roll(rows, 1, 1)
        normals = np.cross(around, along)
        centre = rows.mean((0, 1))
        outward = np.sum(normals * (rows - rows.mean(1, keepdims=True)), -1).sum()
        if abs(outward) < 1e-6:
            outward = np.sum(normals * (rows - centre), -1).sum()
        flip = outward < 0
        normals = -normals if flip else normals
        for i, ring in enumerate(rows):
            for k, point in enumerate(ring):
                n = normals[i, k]
                if np.linalg.norm(n) < 1e-6:
                    n = rows[i].mean(0) - centre
                self.points.append(point)
                self.normals.append(n / max(np.linalg.norm(n), 1e-9))
                self.uvs.append((0.05 + 0.9 * k / wide, 0.95 - 0.9 * i / (len(rows) - 1)))
                self.weights.append([(weights, 1.0)] if isinstance(weights, str) else weights(point))
        for i in range(len(rows) - 1):
            for k in range(wide):
                a, b = first + i * wide + k, first + i * wide + (k + 1) % wide
                c, d = a + wide, b + wide
                for face in ((a, c, b), (b, c, d)):
                    if len({tuple(np.round(self.points[v], 4)) for v in face}) == 3:
                        self.faces.append(face[::-1] if flip else face)
                        self.face_materials.append(material)

    def ball(self, material, centre, radius, joint, size=(1, 1, 1), sides=9, rings=6, turn=None):
        rows = []
        for i in range(rings + 1):
            a = math.pi * i / rings
            ring = [(math.sin(a) * math.cos(b), -math.cos(a), math.sin(a) * math.sin(b)) for b in (2 * math.pi * k / sides for k in range(sides))]
            ring = np.array(ring) * radius * np.array(size)
            rows.append((ring if turn is None else ring @ turn.T) + centre)
        self.grid(material, rows, joint)

    def tube(self, material, path, radius, joint, sides=7):
        """`radius` is a number, or gives it by how far along the path it is."""
        path = np.array(path, float)
        along = np.gradient(path, axis=0)
        side = np.cross(along[0], (0.3, 1.0, 0.2) if abs(along[0][1]) < 0.9 * np.linalg.norm(along[0]) else (1.0, 0.0, 0.2))
        rows = []
        for i, (point, way) in enumerate(zip(path, along)):
            way = way / np.linalg.norm(way)
            side = side - way * np.dot(side, way)
            side /= np.linalg.norm(side)
            up = np.cross(way, side)
            r = radius(i / (len(path) - 1)) if callable(radius) else radius
            rows.append([point + r * (math.cos(b) * side + math.sin(b) * up) for b in (2 * math.pi * k / sides for k in range(sides))])
        cap = lambda row: [np.mean(row, 0)] * sides
        self.grid(material, [cap(rows[0])] + rows + [cap(rows[-1])], joint)

    def spike(self, material, foot, way, length, radius, joint, sides=5):
        way = np.array(way, float) / np.linalg.norm(way)
        foot = np.array(foot, float) - way * length * 0.1
        self.tube(material, [foot, foot + way * length * 0.5, foot + way * length], lambda u: max(0.02, radius * (1 - u)), joint, sides)

    def star(self, material, centre, radius, thickness, joint, points=5):
        ring = [(math.sin(math.pi * i / points), math.cos(math.pi * i / points)) for i in range(2 * points)]
        reach = [radius * (1 if i % 2 == 0 else 0.5) for i in range(2 * points)]
        edge = [(x * r, y * r, 0) for (x, y), r in zip(ring, reach)]
        rows = [[(0, 0, -thickness)] * len(edge), edge, [(0, 0, thickness)] * len(edge)]
        self.grid(material, np.array(rows, float) + centre, joint)

    def flame(self, material, foot, height, joint, ahead=0.0):
        foot = np.array(foot, float) + (0, 0, ahead)
        path = [foot + (0, height * u, -height * 0.35 * math.sin(2.6 * u)) for u in np.linspace(0, 1, 6)]
        self.tube(material, path, lambda u: max(0.05, height * 0.3 * (1 - u) ** 0.8 * (0.6 + 2.2 * u * (1 - u))), joint, 6)

    def ring_of_balls(self, material, centre, radius, count, joint, flat=1.0, size=0.42):
        rng = random.Random(3)
        for i in range(count):
            a = 2 * math.pi * i / count
            at = (centre[0] + radius * math.cos(a), centre[1], centre[2] + flat * radius * math.sin(a))
            self.ball(material, at, radius * size * rng.uniform(0.85, 1.15), joint, sides=7, rings=5)


# Down the back of his head, on the skin: a form that has spikes there has them in place of his own.
CREST = ((158, -4), (146, -12), (133, -22), (119, -27), (104, -21))


def fire(suit):
    outer, inner = suit.material('FireOuter', (255, 60, 10), (255, 140, 20)), suit.material('FireInner', (255, 190, 40), (255, 240, 120))
    for (y, z), height in zip(CREST, (30, 32, 30, 26, 22)):
        suit.flame(outer, (0, y - 6, z - 5), height, HEAD)
        suit.flame(inner, (0, y - 6, z - 5), height * 0.6, HEAD, ahead=-7)


def bee(suit):
    brown, gold = suit.material('BeeBrown', (52, 30, 16), (74, 44, 24)), suit.material('BeeGold', (250, 180, 20), (255, 214, 60))
    fur, wing = suit.material('BeeFur', (250, 232, 190), (255, 250, 232), 0.05), suit.material('BeeWing', (196, 226, 250), (240, 250, 255))
    for side in (-1, 1):
        suit.tube(brown, [(side * 7, 160, -2), (side * 9, 174, -3), (side * 12, 184, 0), (side * 17, 189, 6)], 1.5, HEAD, 5)
        suit.ball(gold, (side * 17, 190, 7), 4.6, HEAD, sides=8)
    for i in range(12):
        a = 2 * math.pi * i / 12
        suit.ball(fur, (22 * math.cos(a), 95, 3 + 17 * math.sin(a)), 6.8, SPINE, sides=7, rings=5)
    for side, joint in zip((1, -1), WINGS):
        for x, y, length, width, tilt in ((44, 112, 34, 15, 28), (36, 86, 24, 11, -14)):
            a = math.radians(side * tilt)
            turn = np.array([[math.cos(a), -math.sin(a), 0], [math.sin(a), math.cos(a), 0], [0, 0, 1]])
            suit.ball(wing, (side * x, y, -32), length, joint, (1, width / length, 0.05), 12, 6, turn)


def boo(suit):
    body = suit.material('BooBody', (174, 168, 226), (212, 206, 246))
    pink = suit.material('BooCheek', (255, 150, 190), (255, 170, 205))
    path = [(0, 64, 2), (0, 54, 2), (0, 44, 1), (0, 34, -3), (0, 25, -9), (0, 17, -17), (0, 11, -26), (0, 8, -36), (0, 8, -46), (0, 11, -55), (0, 17, -63), (0, 25, -68), (0, 34, -70)]
    tail = lambda p: [(HIP, 1.0)] if p[1] > 30 and p[2] > -30 else ([('Tail1', 1.0)] if p[2] > -36 else [('Tail2', 1.0)])
    suit.tube(body, path, lambda u: 27.5 * max(0.03, min(0.75 + 4 * u, 1.0, 1.25 * (1 - u) ** 0.85)), tail, 14)
    for side in (-1, 1):
        suit.ball(pink, (side * 29, 114, 4), 5, HEAD, (0.35, 1, 1), 8)


def spring(suit):
    coil, ring = suit.material('SpringCoil', (28, 78, 190), (70, 140, 240)), suit.material('SpringRing', (245, 180, 20), (255, 224, 60))
    top, turns, steps = 60, 3, 14
    # Between the ground and his chest, so that it is pressed and pulled as he goes down and up.
    share = lambda p: [(SPINE, 1.0)] if p[1] >= top else [(GROUND, 1.0)] if p[1] <= 6 else [(SPINE, round(p[1] / top, 2)), (GROUND, 1 - round(p[1] / top, 2))]
    path = []
    for i in range(turns * steps + 1):
        u = i / (turns * steps)
        a = 2 * math.pi * turns * u
        path.append((32 * math.sin(a), 7 + (top - 7) * u, 4 + 32 * math.cos(a)))
    suit.tube(coil, path, 5.8, share, 7)
    around = lambda r, y: [(r * math.cos(b), y, 4 + r * math.sin(b)) for b in (2 * math.pi * k / 16 for k in range(16))]
    suit.grid(ring, [around(20, 58), around(35, 56), around(38, 61), around(35, 67), around(20, 68)], SPINE)


def cloud(suit):
    puff = suit.material('CloudPuff', (178, 208, 244), (234, 243, 255))
    suit.ring_of_balls(puff, (0, 96, 3), 23, 11, SPINE, 0.75)
    crest = (((0, 163, -17), 12), ((-13, 155, -18), 10), ((13, 155, -18), 10), ((0, 150, -28), 12), ((-9, 140, -27), 9), ((9, 140, -27), 9), ((0, 130, -32), 9), ((0, 119, -34), 7))
    shell = (((0, 82, -27), 15), ((-13, 75, -24), 11), ((13, 75, -24), 11), ((0, 67, -28), 12))
    for joint, balls in ((HEAD, crest), (SHELL, shell)):
        for at, radius in balls:
            suit.ball(puff, at, radius, joint, sides=8, rings=5)
    for joint, x in CUFFS:
        suit.ring_of_balls(puff, (x, 23, -3), 13, 8, joint)


def rock(suit):
    stone = suit.material('RockSpike', (96, 76, 60), (176, 150, 122), 0.12)
    for (y, z), radius in zip(CREST, (9, 11, 11, 10, 8)):
        suit.spike(stone, (0, y, z), (0, 0.35, -1), radius * 2.4, radius, HEAD)
    for x, y, radius in ((0, 86, 9), (-11, 73, 8), (11, 73, 8), (0, 64, 7)):
        suit.spike(stone, (x, y, -26), (x * 0.03, 0.2, -1), radius * 1.8, radius, SHELL)
    boulder(suit)


def boulder(suit):
    ball = suit.material('BoulderBall', (104, 82, 62), (158, 130, 100), 0.2)
    stone = suit.material('BoulderSpike', (78, 60, 46), (138, 112, 88), 0.12)
    first = len(suit.points)
    suit.ball(ball, (0, 0, 0), BOULDER_RADIUS, BOULDER, sides=16, rings=10)
    count = 26
    for i in range(count):
        y = 1 - 2 * (i + 0.5) / count
        around, reach = 2.4 * i, math.sqrt(1 - y * y)
        way = np.array((reach * math.cos(around), y, reach * math.sin(around)))
        # His face is at the front.
        if way[2] < 0.6:
            suit.spike(stone, way * BOULDER_RADIUS * 0.96, way, 38, 20, BOULDER, 6)
    suit.boulder = range(first, len(suit.points))


def ice(suit):
    icicle, snow = suit.material('IceSpike', (120, 200, 250), (224, 246, 255)), suit.material('IceSnow', (222, 236, 250), (255, 255, 255))
    for (y, z), length in zip(CREST, (30, 36, 34, 28, 22)):
        suit.spike(icicle, (0, y, z), (0, 0.45, -1), length, 8, HEAD)
    for x, y, length in ((0, 84, 24), (-10, 74, 18), (10, 74, 18), (0, 66, 17)):
        suit.spike(icicle, (x, y, -28), (x * 0.04, 0.3, -1), length, 6, SHELL)
    for joint, x in CUFFS:
        suit.ring_of_balls(snow, (x, 23, -3), 13, 9, joint)


def flying(suit):
    suit.star(suit.material('FlyingStar', (245, 180, 20), (255, 230, 90)), (0, 77, -35), 12, 4, SHELL)


def yoshis_skeleton(tool, files):
    model = tool.rarc_files(tool.yaz0(open(os.path.join(files, 'ObjectData', 'Yoshi.arc'), 'rb').read()))['Yoshi.bdl']
    u32 = lambda at: struct.unpack_from('>I', model, at)[0]
    u16 = lambda at: struct.unpack_from('>H', model, at)[0]
    at, sections = 0x20, {}
    for _ in range(u32(0x0C)):
        sections[model[at:at + 4]] = at
        at += u32(at + 4)
    joints_at = sections[b'JNT1']
    entries, order, names = (joints_at + u32(joints_at + 12 + 4 * k) for k in range(3))
    joints = []
    for i in range(u16(joints_at + 8)):
        at = entries + 0x40 * u16(order + 2 * i)
        local = np.eye(4)
        local[:3, :3] = tool.rot_xyz(*(a / 32768 * math.pi for a in struct.unpack_from('>3h', model, at + 16)))
        local[:3, 3] = struct.unpack_from('>3f', model, at + 24)
        name = names + u16(names + 4 + 4 * i + 2)
        joints.append({'name': model[name:model.index(b'\0', name)].decode(), 'parent': -1, 'world': local})
    at, stack, last = sections[b'INF1'] + u32(sections[b'INF1'] + 0x14), [-1], -1
    while u16(at):
        kind, index = u16(at), u16(at + 2)
        at += 4
        if kind == 1:
            stack.append(last)
        elif kind == 2:
            last = stack.pop()
        elif kind == 0x10:
            joint, last = joints[index], index
            joint['parent'] = stack[-1]
            if stack[-1] >= 0:
                joint['world'] = joints[stack[-1]]['world'] @ joint['world']
    return joints


def main():
    folder, files, out = sys.argv[1:4]
    sys.path.insert(0, folder)
    import model2arc as tool
    suit = Suit()
    for form in (fire, bee, boo, spring, cloud, rock, ice, flying):
        form(suit)
    mesh = tool.Mesh()
    mesh.joints = yoshis_skeleton(tool, files)
    index = {joint['name']: i for i, joint in enumerate(mesh.joints)}
    back = mesh.joints[index[SPINE]]['world']
    for name, root in zip(WINGS, WING_ROOTS):
        world = back.copy()
        world[:3, 3] = root
        mesh.joints[index[name]]['world'] = world
    mesh.P, mesh.N, mesh.UV = np.array(suit.points), np.array(suit.normals), np.array(suit.uvs)
    hung = mesh.joints[index[BOULDER]]['world']
    mesh.P[suit.boulder] = mesh.P[suit.boulder] @ hung[:3, :3].T + hung[:3, 3]
    mesh.N[suit.boulder] = mesh.N[suit.boulder] @ hung[:3, :3].T
    mesh.F, mesh.FM, mesh.materials = np.array(suit.faces), np.array(suit.face_materials), suit.materials
    mesh.weights = [[(index[joint], share) for joint, share in weights if share > 0] for weights in suit.weights]
    tables, entry, indirect = tool.mario_material(files)
    material = lambda names, cuts: tool.build_mat3(tables, entry, indirect, names, None, cuts)
    model = tool.build_bmd(mesh, material, TEXTURE_SIDE, False)
    with open(out, 'wb') as file:
        file.write(tool.build_rarc('YoshiSuit', [('YoshiSuit.bmd', model)]))
    print(f'{len(suit.points)} points, {len(suit.faces)} faces, {len(suit.materials)} materials, {os.path.getsize(out)} bytes')


if __name__ == '__main__':
    main()
