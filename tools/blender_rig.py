"""blender_rig.py: skins a model without a skeleton in Blender, for model2arc.py.

    python model2arc.py <model.glb> <Name> <files> unused.arc --height H --dump-rig rig.json
    blender -b --factory-startup -P blender_rig.py -- <model.glb> rig.json <out.glb> [smoothing passes]
    python model2arc.py <out.glb> <Name> <files> <out.arc> --height H --mario-rig

model2arc fits a skeleton with Mario's joint names to a T-posed mesh (--dump-rig writes it, in the
model's own coordinates). This script builds that skeleton as a Blender armature (each bone from its
joint to its first child, or on along its parent's direction for an end joint) and parents every
mesh to it with Blender's automatic weights (bone heat), which follow the shape of the body far
better than model2arc's own weights by distance; a mesh bone heat can't solve gets envelope weights.
The result is written as a skinned glTF. Nothing is read or written but the given files.
"""
import json
import sys

import bpy
from mathutils import Vector

a = sys.argv[sys.argv.index('--') + 1:]
src, rig_path, out = a[0], a[1], a[2]
rig = json.load(open(rig_path))
joints = rig['joints']

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=src)
meshes = [o for o in bpy.context.scene.objects if o.type == 'MESH']
# Every mesh in world space (a file may scale or move its nodes): the voxel grid below is sized from
# the mesh's real size, so it can't blow up.
for o in bpy.context.scene.objects:
    o.select_set(o.type == 'MESH')
bpy.context.view_layer.objects.active = meshes[0]
for m in meshes:
    world = m.matrix_world.copy()
    m.parent = None
    m.matrix_world = world  # detached from its node, kept where it is (a node may scale it by 0.001)
bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
# The glTF importer turns Y-up into Blender's Z-up: (x, y, z) -> (x, -z, y). The rig is in the
# model's own (Y-up) coordinates.
to_blender = lambda p: Vector((p[0], -p[2], p[1]))

arm_data = bpy.data.armatures.new('Rig')
arm = bpy.data.objects.new('Rig', arm_data)
bpy.context.scene.collection.objects.link(arm)
bpy.context.view_layer.objects.active = arm
bpy.ops.object.mode_set(mode='EDIT')
children = {i: [k for k, j in enumerate(joints) if j['parent'] == i] for i in range(len(joints))}
size = max(abs(c) for j in joints for c in j['pos']) or 1.0
bones = []
for i, j in enumerate(joints):
    b = arm_data.edit_bones.new(j['name'])
    head = to_blender(j['pos'])
    kids = [k for k in children[i] if (to_blender(joints[k]['pos']) - head).length > 1e-4 * size]
    if kids:
        tail = to_blender(joints[kids[0]]['pos'])
    elif j['parent'] >= 0 and (head - to_blender(joints[j['parent']]['pos'])).length > 1e-4 * size:
        tail = head + (head - to_blender(joints[j['parent']]['pos'])) * 0.5
    else:
        tail = head + Vector((0, 0, 0.05 * size))
    b.head, b.tail = head, tail
    bones.append(b)
for i, j in enumerate(joints):
    if j['parent'] >= 0: bones[i].parent = bones[j['parent']]
bpy.ops.object.mode_set(mode='OBJECT')
# Only the bones that move a part of the body deform (the roots and Mario's cap, eye and face
# anchors would only steal weight).
for b in arm_data.bones:
    b.use_deform = b.name not in ('All_Root', 'Center', 'JointRoot', 'PartsControl') and not b.name.endswith('Position') and not b.name.endswith('0')

for m in meshes:
    bpy.ops.object.select_all(action='DESELECT')
    m.select_set(True)
    arm.select_set(True)
    bpy.context.view_layer.objects.active = arm
    try:
        bpy.ops.object.parent_set(type='ARMATURE_AUTO')
        solved = any(len(v.groups) for v in m.data.vertices)
    except RuntimeError:
        solved = False
    if not solved:
        # Bone heat needs a closed surface, which rips often aren't (holes, split seams, loose parts):
        # solved on a watertight copy (vertices merged, then voxel-remeshed), the weights then copied
        # back to the real mesh from the nearest point of the copy.
        print('  %s: bone heat failed on the mesh itself; solving it on a watertight copy' % m.name)
        for g in list(m.vertex_groups): m.vertex_groups.remove(g)
        for mod in list(m.modifiers):
            if mod.type == 'ARMATURE': m.modifiers.remove(mod)
        proxy = m.copy(); proxy.data = m.data.copy()
        bpy.context.scene.collection.objects.link(proxy)
        def heat():
            bpy.ops.object.select_all(action='DESELECT')
            proxy.select_set(True)
            arm.select_set(True)
            bpy.context.view_layer.objects.active = arm
            try:
                bpy.ops.object.parent_set(type='ARMATURE_AUTO')
            except RuntimeError:
                pass
            return any(len(v.groups) for v in proxy.data.vertices)
        def edit(fn):
            bpy.ops.object.select_all(action='DESELECT')
            bpy.context.view_layer.objects.active = proxy
            proxy.select_set(True)
            fn()
        # first the cheap fix: split seams welded
        def weld():
            bpy.ops.object.mode_set(mode='EDIT')
            bpy.ops.mesh.select_all(action='SELECT')
            bpy.ops.mesh.remove_doubles(threshold=max(proxy.dimensions) / 2000.0)
            bpy.ops.object.mode_set(mode='OBJECT')
        edit(weld)
        if not heat():
            # then a closed copy: voxel-remeshed, the grid capped at about 2 million cells
            for g in list(proxy.vertex_groups): proxy.vertex_groups.remove(g)
            for mod in list(proxy.modifiers): proxy.modifiers.remove(mod)
            proxy.parent = None
            dims = proxy.dimensions
            vol = max(dims.x, 1e-6) * max(dims.y, 1e-6) * max(dims.z, 1e-6)
            voxel = max(max(dims) / 150.0, (vol / 2.0e6) ** (1.0 / 3.0))
            print('  remeshing a copy of %s: voxel %.5f for a %.3f x %.3f x %.3f mesh' % (m.name, voxel, dims.x, dims.y, dims.z))
            def remesh():
                rm = proxy.modifiers.new('remesh', 'REMESH')
                rm.mode = 'VOXEL'
                rm.voxel_size = voxel
                bpy.ops.object.modifier_apply(modifier='remesh')
            edit(remesh)
            heat()
        if not any(len(v.groups) for v in proxy.data.vertices):
            print('  %s: no solution on the copy either, envelope weights' % m.name)
            bpy.ops.object.select_all(action='DESELECT')
            m.select_set(True); arm.select_set(True)
            bpy.context.view_layer.objects.active = arm
            bpy.ops.object.parent_set(type='ARMATURE_ENVELOPE')
        else:
            for g in proxy.vertex_groups: m.vertex_groups.new(name=g.name)
            dt = m.modifiers.new('weights', 'DATA_TRANSFER')
            dt.object = proxy
            dt.use_vert_data = True
            dt.data_types_verts = {'VGROUP_WEIGHTS'}
            dt.vert_mapping = 'POLYINTERP_NEAREST'
            dt.layers_vgroup_select_src = 'ALL'
            dt.layers_vgroup_select_dst = 'NAME'
            bpy.ops.object.select_all(action='DESELECT')
            bpy.context.view_layer.objects.active = m
            m.select_set(True)
            bpy.ops.object.modifier_apply(modifier='weights')
            m.parent = arm
            am = m.modifiers.new('Armature', 'ARMATURE')
            am.object = arm
        bpy.data.objects.remove(proxy, do_unlink=True)
    # Vertices bone heat left without any weight (loose bits it can't reach): the nearest bone.
    segs = [(b.name, arm.matrix_world @ b.head_local, arm.matrix_world @ b.tail_local) for b in arm_data.bones if b.use_deform]
    loose = 0
    for v in m.data.vertices:
        if any(g.weight > 1e-4 for g in v.groups): continue
        p = m.matrix_world @ v.co
        best, bd = None, 1e30
        for name, h, tl in segs:
            ab = tl - h
            t = max(0.0, min(1.0, (p - h).dot(ab) / max(ab.length_squared, 1e-12)))
            d = (p - (h + ab * t)).length
            if d < bd: best, bd = name, d
        g = m.vertex_groups.get(best) or m.vertex_groups.new(name=best)
        g.add([v.index], 1.0, 'REPLACE')
        loose += 1
    print('  %s skinned (%d vertices, %d given to their nearest bone)' % (m.name, len(m.data.vertices), loose))

# Small separate parts (eyes, teeth, a moustache) are rigid: bone heat spreads them over the head
# and the chest, so they lag behind or come out of the face when the head turns. Each mesh with far
# fewer vertices than the body goes wholly to the bone holding most of its weight.
biggest = max(len(m.data.vertices) for m in meshes)
for m in meshes:
    if len(m.data.vertices) * 3 > biggest: continue
    total = {}
    for v in m.data.vertices:
        for g in v.groups:
            name = m.vertex_groups[g.group].name
            total[name] = total.get(name, 0.0) + g.weight
    if not total: continue
    main = max(total, key=total.get)
    for g in list(m.vertex_groups):
        if g.name != main: m.vertex_groups.remove(g)
    m.vertex_groups[main].add([v.index for v in m.data.vertices], 1.0, 'REPLACE')
    print('  %s: rigid on %s' % (m.name, main))

# The same for small loose pieces inside a big mesh: Wario's moustache is part of his body mesh,
# and its tips, level with his shoulders, took some of the shoulder bones, so one half hung down
# whenever his arm moved. A piece with under a twentieth of its mesh's vertices that is mostly on
# one bone (half its weight or more) goes wholly to that bone
fixed = {}  # mesh name: vertices of the pieces made rigid (left as they are by the smoothing below)
for m in meshes:
    nv = len(m.data.vertices)
    if nv * 3 <= biggest: continue
    parent = list(range(nv))
    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]; x = parent[x]
        return x
    for e in m.data.edges:
        x, y = find(e.vertices[0]), find(e.vertices[1])
        if x != y: parent[x] = y
    # (and vertices at one spot: a glTF mesh is split along its texture seams, its UV islands
    # separate by edges though one surface)
    eps = max(m.dimensions) / 5000.0 or 1e-6
    spot = {}
    for v in m.data.vertices:
        k = (round(v.co.x / eps), round(v.co.y / eps), round(v.co.z / eps))
        if k in spot:
            x, y = find(v.index), find(spot[k])
            if x != y: parent[x] = y
        else: spot[k] = v.index
    pieces = {}
    for v in range(nv): pieces.setdefault(find(v), []).append(v)
    made = 0
    for vs in pieces.values():
        if len(vs) * 20 >= nv: continue
        total = {}
        for vi in vs:
            for g in m.data.vertices[vi].groups:
                name = m.vertex_groups[g.group].name
                total[name] = total.get(name, 0.0) + g.weight
        if not total: continue
        main = max(total, key=total.get)
        if total[main] * 2 < sum(total.values()): continue
        for g in m.vertex_groups:
            if g.name != main: g.remove(vs)
        m.vertex_groups[main].add(vs, 1.0, 'REPLACE')
        fixed.setdefault(m.name, set()).update(vs)
        made += 1
    print('  %s: %d small loose pieces made rigid' % (m.name, made))

# Optional 4th argument: passes of weight smoothing. Bone heat changes bones sharply where the legs
# meet the hips; Mario's stance bends there, and Wario's seat folded into creases that caught the
# light as streaks. Smoothing runs per mesh, then vertices at one spot (a texture seam splits them)
# get their average, so the seams can't open. The rigid parts above stay as they are (a strap's
# button smoothed onto the shoulder stretched into a streak)
smooth = int(a[3]) if len(a) > 3 else 0
if smooth:
    for m in meshes:
        if not m.vertex_groups or len(m.data.vertices) * 3 <= biggest: continue
        nv = len(m.data.vertices)
        keep = fixed.get(m.name, set())
        nb = [set() for _ in range(nv)]
        for e in m.data.edges:
            i, j = e.vertices[0], e.vertices[1]
            nb[i].add(j); nb[j].add(i)
        eps = max(m.dimensions) / 5000.0 or 1e-6
        spots = {}
        for v in m.data.vertices:
            spots.setdefault((round(v.co.x / eps), round(v.co.y / eps), round(v.co.z / eps)), []).append(v.index)
        for vs in spots.values():  # vertices at one spot: one vertex
            for i in vs:
                for j in vs:
                    if i != j: nb[i] |= nb[j]
        W = [{g.group: g.weight for g in v.groups} for v in m.data.vertices]
        for _ in range(smooth):
            new = []
            for i in range(nv):
                if not nb[i] or i in keep: new.append(W[i]); continue
                acc = {}
                for j in nb[i]:
                    for g, w in W[j].items(): acc[g] = acc.get(g, 0.0) + w / len(nb[i])
                mix = {g: 0.5 * W[i].get(g, 0.0) + 0.5 * acc.get(g, 0.0) for g in set(W[i]) | set(acc)}
                t = sum(mix.values()) or 1.0
                new.append({g: w / t for g, w in mix.items() if w / t > 1e-3})
            W = new
        for vs in spots.values():  # (the same weights at one spot)
            if len(vs) < 2 or any(i in keep for i in vs): continue
            avg = {}
            for i in vs:
                for g, w in W[i].items(): avg[g] = avg.get(g, 0.0) + w / len(vs)
            for i in vs: W[i] = dict(avg)
        for g in m.vertex_groups: g.remove(list(range(nv)))
        for i in range(nv):
            for g, w in W[i].items(): m.vertex_groups[g].add([i], w, 'REPLACE')
        print('  %s: weights smoothed (%d passes)' % (m.name, smooth))

bpy.ops.export_scene.gltf(filepath=out, export_format='GLB', export_skins=True, export_animations=False, export_yup=True)
print('  wrote', out)
