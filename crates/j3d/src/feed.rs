//! Draws placed models by writing GX commands, as the game's own J3D code does: each
//! material's precompiled state (`MDL3`) and each packet's display list are called where they
//! lie in guest memory, with the parts J3D fills in at draw time written around them (texture
//! addresses, matrix indices, the vertex layout, the position, normal and texture matrices).
//!
//! The commands go to a `sb4_gx::CommandStream` with its own guest memory, which holds each
//! model's file at the address it was placed at.

use crate::anim::{ColorReg, TexSrt};
use crate::math::{self, Mtx};
use crate::model::{Model, ShapeKind, TexMatrix};

/// The offset GX adds to scissor and viewport coordinates.
const XY_OFFSET: u32 = 342;
/// GX's identity texture matrix (`GX_IDENTITY`), the one a coordinate set without its own uses.
const IDENTITY_MATRIX: u16 = 60;
/// GX's identity post-transform matrix (`GX_PTIDENTITY`, 125, counted from 64).
const POST_IDENTITY_MATRIX: u16 = 61;

/// The copy filter registers (pixel engine 0x53 and 0x54) for a copy that filters nothing: the
/// seven vertical taps, six bits each, 0, 0, 21, 22 in the first and 21, 0, 0 in the second.
pub const COPY_FILTER_OFF: [u32; 2] = [21 << 12 | 22 << 18, 21];

/// GX commands being written.
#[derive(Default, Clone)]
pub struct Commands {
    pub bytes: Vec<u8>,
}

impl Commands {
    pub fn bp(&mut self, register: u8, value: u32) {
        self.bytes.push(0x61);
        self.bytes.extend(((register as u32) << 24 | value & 0xFF_FFFF).to_be_bytes());
    }

    pub fn cp(&mut self, register: u8, value: u32) {
        self.bytes.extend([0x08, register]);
        self.bytes.extend(value.to_be_bytes());
    }

    pub fn xf(&mut self, address: u16, words: &[u32]) {
        if words.is_empty() {
            return;
        }
        self.bytes.push(0x10);
        self.bytes.extend(((words.len() as u32 - 1) << 16 | address as u32).to_be_bytes());
        for w in words {
            self.bytes.extend(w.to_be_bytes());
        }
    }

    pub fn xf_f32(&mut self, address: u16, values: &[f32]) {
        if values.is_empty() {
            return;
        }
        self.bytes.push(0x10);
        self.bytes.extend(((values.len() as u32 - 1) << 16 | address as u32).to_be_bytes());
        for v in values {
            self.bytes.extend(v.to_be_bytes());
        }
    }

    /// Runs the display list of `len` bytes at guest address `address`.
    pub fn call(&mut self, address: u32, len: u32) {
        self.bytes.push(0x40);
        self.bytes.extend((0x8000_0000 | address).to_be_bytes());
        self.bytes.extend(len.to_be_bytes());
    }

    pub fn extend(&mut self, other: &Commands) {
        self.bytes.extend_from_slice(&other.bytes);
    }
}

/// What one picture is drawn from: where the eye is, how it sees, and the picture's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    /// Room space to eye space. It must not scale: the room's units are the game's, and the
    /// eye space keeps them (looking down -Z, Y up).
    pub view: Mtx,
    /// The GX perspective projection, see [`perspective`].
    pub projection: [f32; 6],
    /// The picture's size in GX units (at most 1024 by 1024); the renderer scales them to the
    /// target's pixels.
    pub width: u32,
    pub height: u32,
}

/// A GX perspective projection for a view whose edges are at the given angles (radians, left
/// and down negative) from straight ahead, between `near` and `far`.
pub fn perspective(left: f32, right: f32, up: f32, down: f32, near: f32, far: f32) -> [f32; 6] {
    let (l, r, t, b) = (left.tan(), right.tan(), up.tan(), down.tan());
    [
        2.0 / (r - l),
        (r + l) / (r - l),
        2.0 / (t - b),
        (t + b) / (t - b),
        -near / (far - near),
        -(far * near) / (far - near),
    ]
}

/// A light as the game sets one for a model: its colour, and where it is, in the room or, when
/// it follows the camera, in the eye's own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub color: [u8; 4],
    pub position: [f32; 3],
    pub follows_eye: bool,
}

/// How the game lights a model (its light data's set for the model's kind): two lights, the
/// alpha of a third at the eye, for the materials that light their alpha by it, and the ambient
/// colour for the materials that do not set their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lighting {
    pub lights: [Light; 2],
    pub alpha2: u8,
    pub ambient: [u8; 4],
}

/// A model placed in the room.
pub struct Instance<'a> {
    pub model: &'a Model,
    /// The guest address the model's file was copied to (32-byte aligned, physical).
    pub base: u32,
    /// Model space to room space.
    pub world: Mtx,
    /// The joints' local matrices (animated, or the rest pose).
    pub pose: &'a [Mtx],
    /// The draw matrices' values for `pose` ([`Model::draw_matrix_values`] of its world
    /// matrices) where the caller has them already, worked out once for both eyes; worked out
    /// here otherwise.
    pub draw_matrices: Option<&'a [Mtx]>,
    /// Animated texture matrices: (material, slot, values).
    pub tex: &'a [(u16, u8, TexSrt)],
    /// Animated TEV colours: (material, register, red, green, blue, alpha).
    pub colors: &'a [(u16, ColorReg, [i16; 4])],
    /// Textures shown in place of the materials' own: (material, texture map, texture), as a
    /// texture pattern animation gives them.
    pub patterns: &'a [(u16, u8, u16)],
    /// Material colours set over the materials' own: (material, red, green, blue, alpha) of the
    /// first colour channel, as a material colour animation gives them.
    pub material_colors: &'a [(u16, [u8; 4])],
    /// The game's lights for the model; without, the picture's one white light.
    pub lighting: Option<&'a Lighting>,
    /// For a skinned model: the guest address of its normal array turned into model space for
    /// this pose ([`Model::posed_normals`]), read in place of the file's. The game skins such a
    /// model's normals on the CPU; with the file's own, each in its joint's space, a highlight
    /// mapped by the normals breaks into patches where the joints are turned differently.
    pub normals: Option<u32>,
    /// Shapes not drawn (the parts the game hides, such as a route's closed look).
    pub hidden: &'a [u16],
    /// A sky: its see-through shapes follow its opaque ones at once, before anything drawn
    /// after it, as the game draws its sky (opaque, then see-through) before everything else.
    pub sky: bool,
}

/// A see-through shape kept until the picture is finished.
struct Kept {
    /// How far its model's own origin is from the eye: one value for all of the model's
    /// shapes, which a turn of the head does not change (only moving it does).
    distance: f32,
    /// Which model of the picture it belongs to, counted as they are drawn.
    instance: u32,
    material: u16,
    commands: Commands,
}

/// A picture being written: opaque draws go out at once, see-through ones are kept until it
/// is finished.
///
/// The game never orders see-through shapes by distance. Each model's draw buffer draws them
/// in the model's own material order, whatever the view (the artists name materials to set
/// it: `AWingMat`, `GalaxyMat`, `GlowMat` in a sky; `a_InnerMat`, `b_FaceMat` in a crystal),
/// and many of them write depth, so a later layer counts on the earlier ones being there. A
/// picture keeps that order inside a model and orders only whole models, far to near: the
/// game has one fixed order of models that suits its map camera, and a room is seen from
/// every side. Ordering single shapes by the distance of their middles, as this first did,
/// swapped a model's layers as the head moved: a sky's glow drawn before the swirl it lies
/// on cut a flat disc out of it, and a warp point's backing glow covered its swirl.
pub struct Picture {
    eye: Eye,
    pub commands: Commands,
    translucent: Vec<Kept>,
    instances: u32,
}

impl Picture {
    /// Starts a picture: the pixel engine, viewport, scissor, projection and lights.
    pub fn begin(eye: Eye, light_direction: [f32; 3]) -> Picture {
        let mut c = Commands::default();
        let (w, h) = (eye.width.clamp(1, 1024), eye.height.clamp(1, 1024));
        // RGB8, depth before texturing unless a material says otherwise.
        c.bp(0x43, 0x40);
        c.bp(0x40, 0x17);
        c.bp(0x41, 0x18);
        // The copy filter as the game's start-up leaves it with the vertical filter off: all of
        // a line's weight (64) on the line itself, seven taps of 0, 0, 21, 22, 21, 0, 0. This
        // stream starts from zeroed registers, and a picture copied out with no weight on any
        // line is black.
        c.bp(0x53, COPY_FILTER_OFF[0]);
        c.bp(0x54, COPY_FILTER_OFF[1]);
        c.bp(0x59, (XY_OFFSET / 2) | (XY_OFFSET / 2) << 10);
        c.bp(0x20, XY_OFFSET | XY_OFFSET << 12);
        c.bp(0x21, (XY_OFFSET + h - 1) | (XY_OFFSET + w - 1) << 12);
        let depth = 16_777_215.0;
        c.xf_f32(
            0x101A,
            &[w as f32 / 2.0, -(h as f32) / 2.0, depth, XY_OFFSET as f32 + w as f32 / 2.0, XY_OFFSET as f32 + h as f32 / 2.0, depth],
        );
        c.xf_f32(0x1020, &eye.projection);
        c.xf(0x1026, &[0]);
        // What the game's start-up loads and texture coordinates count on: matrix 60 is the
        // identity, and so is post-transform matrix 61. A texgen that names no matrix of its own
        // uses 60; without this every coordinate came out as the texture's corner.
        let identity = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        c.xf_f32(IDENTITY_MATRIX * 4, &identity);
        c.xf_f32(0x500 + POST_IDENTITY_MATRIX * 4, &identity);
        // One white light far away, the same in every slot: materials pick slots by mask.
        let d = light_direction;
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
        let toward = [-d[0] / len, -d[1] / len, -d[2] / len];
        let rotated = math::transform(&math::rotation_only(&eye.view), toward);
        let far = 1.0e7;
        for slot in 0..8u16 {
            let mut words = [0u32; 16];
            words[3] = 0xDCDC_DCFF;
            words[4] = 1f32.to_bits();
            words[7] = 1f32.to_bits();
            for k in 0..3 {
                words[10 + k] = (rotated[k] * far).to_bits();
                words[13 + k] = (-rotated[k]).to_bits();
            }
            c.xf(0x600 + slot * 16, &words);
        }
        Picture { eye, commands: c, translucent: Vec::new(), instances: 0 }
    }

    /// Draws every shape of a placed model.
    pub fn draw(&mut self, instance: &Instance) {
        let model = instance.model;
        let made: Vec<Mtx>;
        let draw_matrices: &[Mtx] = match instance.draw_matrices {
            Some(values) => values,
            None => {
                made = model.draw_matrix_values(&model.world_matrices(instance.pose));
                &made
            }
        };
        let room_to_eye = math::mul(&self.eye.view, &instance.world);
        let lights = instance.lighting.map(|l| self.lights(l));
        let number = self.instances;
        self.instances += 1;
        let distance = (room_to_eye[0][3].powi(2) + room_to_eye[1][3].powi(2) + room_to_eye[2][3].powi(2)).sqrt();
        let first_kept = self.translucent.len();
        // Posed normals are in model space already: only the model's turn is left.
        let posed_turn = instance.normals.is_some().then(|| math::normal_matrix(&room_to_eye));
        let mut c = Commands::default();
        for &(s, m) in &model.draws {
            if instance.hidden.contains(&s) {
                continue;
            }
            let (shape, material) = (&model.shapes[s as usize], &model.materials[m as usize]);
            c.bytes.clear();
            // The game loads a model's lights before its materials, so a material that sets its
            // own ambient colour keeps it.
            if let Some(lights) = &lights {
                c.extend(lights);
            }
            self.material(&mut c, instance, m as usize);
            vertex_layout(&mut c, instance, shape.attributes.as_slice());
            // With posed normals they are the model's own throughout: every normal is in model
            // space. Else they follow each packet's first matrix (below), and should a shape's
            // first packet name none, the model's own stands in.
            if instance.normals.is_some() || shape.packets.first().is_none_or(|p| p.slots.first().copied().flatten().is_none()) {
                self.texture_matrices(&mut c, instance, m as usize, &room_to_eye, &instance.world, true);
            }
            for packet in &shape.packets {
                for (slot, d) in packet.slots.iter().enumerate() {
                    let Some(d) = d else { continue };
                    let draw = draw_matrices.get(*d as usize).copied().unwrap_or(math::IDENTITY);
                    let mut mv = math::mul(&room_to_eye, &draw);
                    match shape.kind {
                        ShapeKind::Billboard => mv = billboard(&mv),
                        ShapeKind::BillboardY => mv = billboard_y(&mv),
                        _ => {}
                    }
                    // The texture matrices that follow the view or the model are made from
                    // the packet's first matrix, joint and all, as J3D makes them when it
                    // loads that matrix: a highlight mapped by the normals of a part hung on
                    // a turned joint is else looked up as if the joint were not turned.
                    if slot == 0 && instance.normals.is_none() {
                        self.texture_matrices(&mut c, instance, m as usize, &mv, &math::mul(&instance.world, &draw), true);
                    }
                    c.xf_f32(slot as u16 * 12, mv.as_flattened());
                    let n = posed_turn.unwrap_or_else(|| math::normal_matrix(&mv));
                    c.xf_f32(0x400 + slot as u16 * 9, n.as_flattened());
                }
                c.call(instance.base + packet.list.start as u32, packet.list.len() as u32);
            }
            if material.translucent {
                self.translucent.push(Kept { distance, instance: number, material: m, commands: std::mem::take(&mut c) });
            } else {
                self.commands.extend(&c);
            }
        }
        if instance.sky {
            let mut own = self.translucent.split_off(first_kept);
            own.sort_by_key(|kept| kept.material);
            for kept in &own {
                self.commands.extend(&kept.commands);
            }
        }
    }

    /// The game's lights for a model, in this eye's space: lights 0 and 1, light 2 at the eye
    /// with only its alpha, and the ambient colour of the first channel.
    fn lights(&self, lighting: &Lighting) -> Commands {
        let mut c = Commands::default();
        let word = |rgba: [u8; 4]| u32::from_be_bytes(rgba);
        let slot = |c: &mut Commands, n: u16, color: u32, at: [f32; 3]| {
            let mut words = [0u32; 16];
            words[3] = color;
            words[4] = 1f32.to_bits();
            words[7] = 1f32.to_bits();
            for k in 0..3 {
                words[10 + k] = at[k].to_bits();
            }
            words[14] = (-1f32).to_bits();
            c.xf(0x600 + n * 16, &words);
        };
        for (n, light) in lighting.lights.iter().enumerate() {
            let at = if light.follows_eye { light.position } else { math::transform(&self.eye.view, light.position) };
            slot(&mut c, n as u16, word(light.color), at);
        }
        slot(&mut c, 2, word([0, 0, 0, lighting.alpha2]), [0.0; 3]);
        c.xf(0x100A, &[word(lighting.ambient)]);
        c
    }

    /// The material's precompiled state, then what J3D fills in at draw time, but for the
    /// texture matrices that follow the view or the model (see [`Picture::texture_matrices`]).
    fn material(&self, c: &mut Commands, instance: &Instance, m: usize) {
        let model = instance.model;
        let material = &model.materials[m];
        if let Some(list) = &material.display_list {
            c.call(instance.base + list.start as u32, list.len() as u32);
        }
        // Animated colours over the material's own: the colour registers C0 to C2 and the
        // previous-stage one are GX's registers 1, 2, 3 and 0; the constants K0 to K3 the same
        // four places marked as constants.
        for &(_, register, [r, g, b, a]) in instance.colors.iter().filter(|e| e.0 as usize == m) {
            let (place, konst) = match register {
                ColorReg::Register(i) => ((i as u32 + 1) % 4, 0),
                ColorReg::Konst(i) => (i as u32 % 4, 1 << 23),
            };
            let field = |v: i16| v as u32 & 0x7FF;
            c.bp(0xE0 + place as u8 * 2, field(r) | field(a) << 12 | konst);
            c.bp(0xE1 + place as u8 * 2, field(b) | field(g) << 12 | konst);
        }
        // A material colour over the material's own: the first channel's, in the transform unit.
        for &(_, rgba) in instance.material_colors.iter().filter(|e| e.0 as usize == m) {
            c.xf(0x100C, &[u32::from_be_bytes(rgba)]);
        }
        // Texture addresses (the state holds texture numbers in their place) and palettes.
        for (unit, t) in material.textures.iter().enumerate() {
            let shown = instance.patterns.iter().find(|p| p.0 as usize == m && p.1 as usize == unit).map(|p| p.2);
            let Some(t) = shown.or(*t).and_then(|t| model.textures.get(t as usize)) else { continue };
            let bank = if unit < 4 { 0x80 + unit as u8 } else { 0xA0 + unit as u8 - 4 };
            c.bp(bank + 0x14, (instance.base + t.data as u32) >> 5);
            if let Some((format, count, at)) = t.palette {
                let tmem = 0x100 + unit as u32 * 0x40;
                c.bp(0x64, (instance.base + at as u32) >> 5);
                c.bp(0x65, tmem | (count as u32).div_ceil(16) << 10);
                c.bp(bank + 0x18, tmem | (format as u32 & 3) << 10);
            }
        }
        // Which texture matrix each coordinate set uses; the position matrix is slot 0 unless
        // the vertices name theirs.
        let mut ids = [60u32; 8];
        for (i, g) in material.texgens.iter().enumerate() {
            ids[i] = g.matrix as u32;
        }
        let a = ids[0] << 6 | ids[1] << 12 | ids[2] << 18 | ids[3] << 24;
        let b = ids[4] | ids[5] << 6 | ids[6] << 12 | ids[7] << 18;
        c.cp(0x30, a);
        c.cp(0x40, b);
        c.xf(0x1018, &[a, b]);
        // The texture matrices that are the same wherever the model is and however it is seen.
        self.texture_matrices(c, instance, m, &math::IDENTITY, &math::IDENTITY, false);
    }

    /// A material's texture matrices, animated or not: with `mapped`, the ones whose mapping
    /// mode takes the view or the model in (highlights, reflections, projections), made for a
    /// shape drawn with `model_to_eye` and `model_to_room`; without, the plain ones.
    fn texture_matrices(&self, c: &mut Commands, instance: &Instance, m: usize, model_to_eye: &Mtx, model_to_room: &Mtx, mapped: bool) {
        let material = &instance.model.materials[m];
        for g in &material.texgens {
            let k = (g.matrix as usize).wrapping_sub(30) / 3;
            if g.matrix < 30 || g.matrix >= 60 || (g.matrix - 30) % 3 != 0 {
                continue;
            }
            let Some(tm) = material.tex_matrices.get(k).copied().flatten() else { continue };
            if tm.is_mapped() != mapped {
                continue;
            }
            let animated = instance.tex.iter().find(|(mm, slot, _)| *mm as usize == m && *slot as usize == k).map(|t| t.2);
            let mtx = texture_matrix(&tm, animated, model_to_eye, model_to_room, &self.eye.projection);
            c.xf_f32(g.matrix as u16 * 4, mtx.as_flattened());
        }
    }

    /// The finished commands: the opaque draws (and the skies), the other models' see-through
    /// shapes, model by model from far to near and in material order within each, then the
    /// copy that ends the picture.
    pub fn finish(mut self) -> Commands {
        // Stable: shapes of one material stay in the order the model draws them.
        self.translucent.sort_by(|a, b| b.distance.total_cmp(&a.distance).then(a.instance.cmp(&b.instance)).then(a.material.cmp(&b.material)));
        for kept in &self.translucent {
            self.commands.extend(&kept.commands);
        }
        let (w, h) = (self.eye.width.clamp(1, 1024), self.eye.height.clamp(1, 1024));
        let c = &mut self.commands;
        // The clear that follows the copy writes only what these let through: the last
        // material may have turned depth or colour updates off.
        c.bp(0x40, 0x17);
        c.bp(0x41, 0x18);
        c.bp(0x4F, 0xFF00);
        c.bp(0x50, 0);
        c.bp(0x51, 0xFF_FFFF);
        c.bp(0x49, 0);
        c.bp(0x4A, (w - 1) | (h - 1) << 10);
        c.bp(0x4B, 0);
        c.bp(0x4D, w.div_ceil(16));
        // To the display, then clear for the next picture.
        c.bp(0x52, 1 << 14 | 1 << 11);
        self.commands
    }
}

/// The vertex layout, attribute arrays and their formats for a shape (format 0).
fn vertex_layout(c: &mut Commands, instance: &Instance, attributes: &[(u32, u32)]) {
    let model = instance.model;
    let (mut low, mut high) = (0u32, 0u32);
    let (mut vat_a, mut vat_b, mut vat_c) = (1u32 << 30, 1u32 << 31, 0u32);
    for &(attr, kind) in attributes {
        let kind = kind & 3;
        match attr {
            0 => low |= (kind != 0) as u32,
            1..=8 => low |= ((kind != 0) as u32) << attr,
            9 => low |= kind << 9,
            10 | 25 => low |= kind << 11,
            11 => low |= kind << 13,
            12 => low |= kind << 15,
            13..=20 => high |= kind << ((attr - 13) * 2),
            _ => {}
        }
        // The array and its format.
        let (slot, gx_array) = match attr {
            9 => (0, 0),
            10 => (1, 1),
            25 => (2, 1),
            11 => (3, 2),
            12 => (4, 3),
            13..=20 => (attr as usize - 13 + 5, attr - 13 + 4),
            _ => continue,
        };
        let Some(array) = model.arrays[slot] else { continue };
        let address = match instance.normals {
            Some(posed) if slot == 1 => posed,
            _ => instance.base + array.offset as u32,
        };
        c.cp(0xA0 + gx_array as u8, address);
        c.cp(0xB0 + gx_array as u8, array.stride(slot));
        let (n, f, q) = (array.components & 1, array.kind & 7, array.frac as u32 & 31);
        match attr {
            9 => vat_a |= n | f << 1 | q << 4,
            10 => vat_a |= f << 10,
            25 => vat_a |= 1 << 9 | f << 10,
            11 => vat_a |= n << 13 | f << 14,
            12 => vat_a |= n << 17 | f << 18,
            13 => vat_a |= n << 21 | f << 22 | q << 25,
            14 => vat_b |= n | f << 1 | q << 4,
            15 => vat_b |= n << 9 | f << 10 | q << 13,
            16 => vat_b |= n << 18 | f << 19 | q << 22,
            17 => {
                vat_b |= n << 27 | f << 28;
                vat_c |= q;
            }
            18 => vat_c |= n << 5 | f << 6 | q << 9,
            19 => vat_c |= n << 14 | f << 15 | q << 18,
            20 => vat_c |= n << 23 | f << 24 | q << 27,
            _ => {}
        }
    }
    c.cp(0x50, low);
    c.cp(0x60, high);
    c.cp(0x70, vat_a);
    c.cp(0x80, vat_b);
    c.cp(0x90, vat_c);
}

/// Keeps the translation and each axis's length, and faces the viewer.
fn billboard(m: &Mtx) -> Mtx {
    let len = |j: usize| (m[0][j] * m[0][j] + m[1][j] * m[1][j] + m[2][j] * m[2][j]).sqrt();
    let (sx, sy, sz) = (len(0), len(1), len(2));
    [[sx, 0.0, 0.0, m[0][3]], [0.0, sy, 0.0, m[1][3]], [0.0, 0.0, sz, m[2][3]]]
}

/// Keeps the model's Y axis and turns about it to face the viewer.
fn billboard_y(m: &Mtx) -> Mtx {
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let y = [m[0][1], m[1][1], m[2][1]];
    let (sx, sy, sz) = (len([m[0][0], m[1][0], m[2][0]]), len(y), len([m[0][2], m[1][2], m[2][2]]));
    let yn = y.map(|v| v / sy.max(1e-12));
    // X = Y x (0, 0, 1), Z = X x Y.
    let mut x = [yn[1], -yn[0], 0.0];
    let lx = len(x).max(1e-12);
    x = x.map(|v| v / lx);
    let z = [x[1] * yn[2] - x[2] * yn[1], x[2] * yn[0] - x[0] * yn[2], x[0] * yn[1] - x[1] * yn[0]];
    [
        [x[0] * sx, yn[0] * sy, z[0] * sz, m[0][3]],
        [x[1] * sx, yn[1] * sy, z[1] * sz, m[1][3]],
        [x[2] * sx, yn[2] * sy, z[2] * sz, m[2][3]],
    ]
}

/// A texture matrix as J3D computes it each frame: its scale, rotation and translation (from
/// the material or its animation), then, for the mapping modes, the view or model matrix.
pub fn texture_matrix(tm: &TexMatrix, animated: Option<TexSrt>, model_to_eye: &Mtx, model_to_room: &Mtx, projection: &[f32; 6]) -> Mtx {
    let srt = animated.unwrap_or(TexSrt { center: tm.center, scale: tm.scale, rotation: tm.rotation, translation: tm.translation });
    let (s, c) = srt.rotation.sin_cos();
    let [ss, st] = srt.scale;
    let [ts, tt] = srt.translation;
    let [cs, ct, _] = srt.center;
    let (m00, m01, m03, m10, m11, m13) = if tm.maya {
        (ss * c, ss * s, ss * (-0.5 * c - (0.5 * s - 0.5) - ts), -st * s, st * c, st * (-0.5 * c + (0.5 * s - 0.5) + tt) + 1.0)
    } else {
        let (m00, m01, m10, m11) = (ss * c, -ss * s, st * s, st * c);
        (m00, m01, ts + cs - (m00 * cs + m01 * ct), m10, m11, tt + ct - (m10 * cs + m11 * ct))
    };
    // The plain form, translation in the last column, and the projective form, translation in
    // the third.
    let plain: Mtx = [[m00, m01, 0.0, m03], [m10, m11, 0.0, m13], [0.0, 0.0, 1.0, 0.0]];
    let projective: Mtx = [[m00, m01, m03, 0.0], [m10, m11, m13, 0.0], [0.0, 0.0, 1.0, 0.0]];
    const ENV_OLD: Mtx = [[0.5, 0.0, 0.0, 0.5], [0.0, -0.5, 0.0, 0.5], [0.0, 0.0, 1.0, 0.0]];
    const ENV: Mtx = [[0.5, 0.0, 0.5, 0.0], [0.0, -0.5, 0.5, 0.0], [0.0, 0.0, 1.0, 0.0]];
    let effect: Mtx = [tm.effect[0], tm.effect[1], tm.effect[2]];
    let view_rotation = math::rotation_only(model_to_eye);
    match tm.mode {
        1 => math::mul(&plain, &view_rotation),
        6 => math::mul(&math::mul(&plain, &ENV_OLD), &view_rotation),
        7 => math::mul(&math::mul(&projective, &ENV), &view_rotation),
        2 => math::mul(&plain, model_to_room),
        8 => math::mul(&math::mul(&projective, &ENV), &effect),
        3 => math::mul(&plain, model_to_eye),
        9 => {
            let p = projection;
            let camera: Mtx = [[p[0], 0.0, p[1], 0.0], [0.0, p[2], p[3], 0.0], [0.0, 0.0, -1.0, 0.0]];
            math::mul(&math::mul(&math::mul(&projective, &ENV), &camera), model_to_eye)
        }
        5 | 10 => math::mul(&math::mul(&plain, &ENV_OLD), &math::rotation_only(model_to_room)),
        11 => math::mul(&math::mul(&math::mul(&projective, &ENV), &effect), &view_rotation),
        _ => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_encode_as_gx_does() {
        let mut c = Commands::default();
        c.bp(0x41, 0x1234);
        c.cp(0x50, 0x0200);
        c.xf(0x1020, &[1, 2]);
        c.call(0x10_0000, 64);
        assert_eq!(
            c.bytes,
            [
                0x61, 0x41, 0x00, 0x12, 0x34, //
                0x08, 0x50, 0x00, 0x00, 0x02, 0x00, //
                0x10, 0x00, 0x01, 0x10, 0x20, 0, 0, 0, 1, 0, 0, 0, 2, //
                0x40, 0x80, 0x10, 0x00, 0x00, 0, 0, 0, 64,
            ]
        );
    }

    /// The transform unit's memory after the commands' writes to it.
    fn xf_after(bytes: &[u8]) -> Vec<u32> {
        let mut xf = vec![0u32; 0x1100];
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                0x61 => at += 5,
                0x08 => at += 6,
                0x40 => at += 9,
                0x10 => {
                    let head = u32::from_be_bytes(bytes[at + 1..at + 5].try_into().unwrap());
                    let (count, address) = ((head >> 16) as usize + 1, (head & 0xFFFF) as usize);
                    for k in 0..count {
                        let o = at + 5 + 4 * k;
                        xf[address + k] = u32::from_be_bytes(bytes[o..o + 4].try_into().unwrap());
                    }
                    at += 5 + 4 * count;
                }
                other => panic!("unexpected command {other:#x} at {at}"),
            }
        }
        xf
    }

    #[test]
    fn coordinate_sets_without_a_matrix_of_their_own_are_left_as_they_are() {
        let eye = Eye { view: math::IDENTITY, projection: perspective(-0.5, 0.5, 0.5, -0.5, 1.0, 100.0), width: 640, height: 480 };
        let xf = xf_after(&Picture::begin(eye, [0.0, -1.0, 0.0]).finish().bytes);
        let identity: Vec<u32> = [1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0].iter().map(|v| v.to_bits()).collect();
        assert_eq!(xf[60 * 4..60 * 4 + 12], identity[..], "texture matrix 60");
        assert_eq!(xf[0x500 + 61 * 4..0x500 + 61 * 4 + 12], identity[..], "post-transform matrix 61");
    }

    /// The display lists the commands call, in order, as addresses.
    fn calls(bytes: &[u8]) -> Vec<u32> {
        let (mut at, mut out) = (0, Vec::new());
        while at < bytes.len() {
            match bytes[at] {
                0x61 => at += 5,
                0x08 => at += 6,
                0x10 => at += 5 + 4 * (u16::from_be_bytes([bytes[at + 1], bytes[at + 2]]) as usize + 1),
                0x40 => {
                    out.push(u32::from_be_bytes(bytes[at + 1..at + 5].try_into().unwrap()) & 0x7FFF_FFFF);
                    at += 9;
                }
                other => panic!("unexpected command {other:#x} at {at}"),
            }
        }
        out
    }

    /// A model of one joint whose shape `i` is drawn with material `draws[i].0` and has its
    /// middle at `draws[i].1`; `translucent[m]` says which materials are see-through. Shape
    /// `i`'s display list is at file offset `0x100 * (i + 1)`.
    fn layered(translucent: &[bool], draws: &[(u16, [f32; 3])]) -> Model {
        use crate::model::{DrawMatrix, Joint, Material, Packet, Shape};
        Model {
            bytes: Vec::new(),
            joints: vec![Joint { name: "root".into(), scale: [1.0; 3], rotation: [0.0; 3], translation: [0.0; 3] }],
            parents: vec![None],
            draw_matrices: vec![DrawMatrix::Joint(0)],
            envelopes: Vec::new(),
            inverse_binds: vec![math::IDENTITY],
            shapes: draws
                .iter()
                .enumerate()
                .map(|(i, &(_, center))| Shape {
                    kind: ShapeKind::Normal,
                    attributes: Vec::new(),
                    packets: vec![Packet { slots: vec![Some(0)], list: 0x100 * (i + 1)..0x100 * (i + 1) + 0x20 }],
                    center,
                    bounds: [center, center],
                })
                .collect(),
            materials: translucent
                .iter()
                .enumerate()
                .map(|(i, &translucent)| Material {
                    name: format!("m{i}"),
                    translucent,
                    display_list: None,
                    textures: [None; 8],
                    texgens: Vec::new(),
                    tex_matrices: [None; 10],
                })
                .collect(),
            textures: Vec::new(),
            arrays: [None; 13],
            draws: draws.iter().enumerate().map(|(i, &(m, _))| (i as u16, m)).collect(),
        }
    }

    fn instance<'a>(model: &'a Model, base: u32, world: Mtx, pose: &'a [Mtx], sky: bool) -> Instance<'a> {
        Instance {
            model,
            base,
            world,
            pose,
            draw_matrices: None,
            tex: &[],
            colors: &[],
            patterns: &[],
            material_colors: &[],
            lighting: None,
            normals: None,
            hidden: &[],
            sky,
        }
    }

    fn eye_turned(yaw: f32) -> Eye {
        Eye { view: math::rotation_y(yaw), projection: perspective(-0.8, 0.8, 0.8, -0.8, 1.0, 1.0e6), width: 640, height: 480 }
    }

    #[test]
    fn a_material_colour_is_written_for_its_material_only() {
        let model = layered(&[false, false], &[(0, [0.0; 3]), (1, [0.0; 3])]);
        let pose = model.rest_pose();
        let mut picture = Picture::begin(eye_turned(0.0), [0.0, -1.0, 0.0]);
        let before = picture.commands.bytes.len();
        picture.draw(&Instance { material_colors: &[(1, [161, 83, 117, 255])], ..instance(&model, 0x10_0000, math::IDENTITY, &pose, false) });
        // The first channel's material colour (XF 0x100C), once: for the second shape's material.
        let bytes = &picture.commands.bytes[before..];
        let write = [0x10, 0x00, 0x00, 0x10, 0x0C, 161, 83, 117, 255];
        let found: Vec<usize> = (0..bytes.len().saturating_sub(write.len())).filter(|&at| bytes[at..at + write.len()] == write).collect();
        assert_eq!(found.len(), 1);
        let second_shape = (0..bytes.len() - 5).find(|&at| bytes[at] == 0x40 && bytes[at + 1..at + 5] == 0x8010_0200u32.to_be_bytes()).unwrap();
        let first_shape = (0..bytes.len() - 5).find(|&at| bytes[at] == 0x40 && bytes[at + 1..at + 5] == 0x8010_0100u32.to_be_bytes()).unwrap();
        assert!(first_shape < found[0] && found[0] < second_shape);
    }

    /// The last write of `count` words to XF address `address` in the commands, as floats.
    fn xf_written(bytes: &[u8], address: u16, count: usize) -> Option<Vec<f32>> {
        let (mut at, mut found) = (0, None);
        while at < bytes.len() {
            match bytes[at] {
                0x61 => at += 5,
                0x08 => at += 6,
                0x40 => at += 9,
                0x10 => {
                    let n = u16::from_be_bytes([bytes[at + 1], bytes[at + 2]]) as usize + 1;
                    if u16::from_be_bytes([bytes[at + 3], bytes[at + 4]]) == address && n == count {
                        found = Some((0..n).map(|k| f32::from_be_bytes(bytes[at + 5 + 4 * k..at + 9 + 4 * k].try_into().unwrap())).collect());
                    }
                    at += 5 + 4 * n;
                }
                other => panic!("unexpected command {other:#x} at {at}"),
            }
        }
        found
    }

    /// One shape on a second joint turned a quarter about X, its material with a highlight
    /// mapped by the normals (texture matrix 0, the old environment mapping).
    fn jointed_with_a_highlight() -> Model {
        use crate::model::{DrawMatrix, Joint, TexGen, VertexArray};
        let mut model = layered(&[false], &[(0, [0.0; 3])]);
        model.joints.push(Joint { name: "turned".into(), scale: [1.0; 3], rotation: [std::f32::consts::FRAC_PI_2, 0.0, 0.0], translation: [0.0, 50.0, 0.0] });
        model.parents.push(Some(0));
        model.inverse_binds.push(math::IDENTITY);
        model.draw_matrices = vec![DrawMatrix::Joint(1)];
        model.shapes[0].attributes = vec![(9, 3), (10, 3)];
        model.arrays[0] = Some(VertexArray { offset: 0x400, components: 1, kind: 4, frac: 0 });
        model.arrays[1] = Some(VertexArray { offset: 0x800, components: 0, kind: 4, frac: 0 });
        model.materials[0].texgens = vec![TexGen { kind: 1, source: 1, matrix: 30 }];
        model.materials[0].tex_matrices[0] =
            Some(TexMatrix { projection: 1, mode: 6, maya: false, center: [0.5; 3], scale: [1.0; 2], rotation: 0.0, translation: [0.0; 2], effect: [[0.0; 4]; 4] });
        model
    }

    #[test]
    fn a_highlight_follows_the_joint_its_shape_hangs_on() {
        let model = jointed_with_a_highlight();
        let pose = model.rest_pose();
        let joint = model.world_matrices(&pose)[1];
        let eye = eye_turned(0.7);
        let world = math::translation([10.0, 0.0, -300.0]);
        let tm = model.materials[0].tex_matrices[0].unwrap();
        let mut picture = Picture::begin(eye, [0.0, -1.0, 0.0]);
        picture.draw(&instance(&model, 0x10_0000, world, &pose, false));
        let bytes = picture.finish().bytes;
        // The texture matrix is made from the joint's matrix, turn and all: the file keeps
        // the shape's normals in the joint's space.
        let with_joint = texture_matrix(&tm, None, &math::mul(&math::mul(&eye.view, &world), &joint), &math::mul(&world, &joint), &eye.projection);
        let without = texture_matrix(&tm, None, &math::mul(&eye.view, &world), &world, &eye.projection);
        let written = xf_written(&bytes, 30 * 4, 12).expect("texture matrix 0");
        let flat = |m: &Mtx| m.iter().flatten().copied().collect::<Vec<f32>>();
        assert_eq!(written, flat(&with_joint));
        assert_ne!(written, flat(&without));
        // And the normals are read from the file.
        assert!(bytes.windows(6).any(|w| w == [0x08, 0xA1, 0x00, 0x10, 0x08, 0x00]));
    }

    #[test]
    fn posed_normals_are_read_in_place_of_the_files_and_turned_by_the_model_alone() {
        let model = jointed_with_a_highlight();
        let pose = model.rest_pose();
        let eye = eye_turned(0.7);
        let world = math::translation([10.0, 0.0, -300.0]);
        let tm = model.materials[0].tex_matrices[0].unwrap();
        let mut picture = Picture::begin(eye, [0.0, -1.0, 0.0]);
        picture.draw(&Instance { normals: Some(0x30_0000), ..instance(&model, 0x10_0000, world, &pose, false) });
        let bytes = picture.finish().bytes;
        // The normal array is the posed one; the positions are still the file's.
        assert!(bytes.windows(6).any(|w| w == [0x08, 0xA1, 0x00, 0x30, 0x00, 0x00]));
        assert!(bytes.windows(6).any(|w| w == [0x08, 0xA0, 0x00, 0x10, 0x04, 0x00]));
        // Posed normals are in model space: the highlight's matrix and the normal matrix are
        // the model's, without the joint's turn, while positions keep the joint's matrix.
        let model_to_eye = math::mul(&eye.view, &world);
        let flat = |m: &Mtx| m.iter().flatten().copied().collect::<Vec<f32>>();
        assert_eq!(xf_written(&bytes, 30 * 4, 12).unwrap(), flat(&texture_matrix(&tm, None, &model_to_eye, &world, &eye.projection)));
        let normal: Vec<f32> = math::normal_matrix(&model_to_eye).iter().flatten().copied().collect();
        assert_eq!(xf_written(&bytes, 0x400, 9).unwrap(), normal);
        let joint = model.world_matrices(&pose)[1];
        assert_eq!(xf_written(&bytes, 0, 12).unwrap(), flat(&math::mul(&model_to_eye, &joint)));
    }

    #[test]
    fn a_texture_pattern_shows_its_texture_in_place_of_the_materials() {
        use crate::model::Texture;
        let mut model = layered(&[false], &[(0, [0.0; 3])]);
        let texture = |data: usize| Texture { name: String::new(), format: 14, width: 32, height: 32, wrap_s: 0, wrap_t: 0, palette: None, min_filter: 1, mag_filter: 1, min_lod: 0, max_lod: 0, levels: 1, lod_bias: 0, data };
        model.textures = vec![texture(0x1000), texture(0x2000)];
        model.materials[0].textures[0] = Some(0);
        let pose = model.rest_pose();
        let address = |patterns: &[(u16, u8, u16)]| {
            let mut picture = Picture::begin(eye_turned(0.0), [0.0, -1.0, 0.0]);
            picture.draw(&Instance { patterns, ..instance(&model, 0x10_0000, math::IDENTITY, &pose, false) });
            // The first texture unit's image address register (BP 0x94), in 32-byte units.
            let bytes = picture.finish().bytes;
            let at = bytes.windows(2).rposition(|w| w == [0x61, 0x94]).expect("a texture address");
            u32::from_be_bytes([0, bytes[at + 2], bytes[at + 3], bytes[at + 4]]) << 5
        };
        assert_eq!(address(&[]), 0x10_1000);
        assert_eq!(address(&[(0, 0, 1)]), 0x10_2000);
        // Another material's or another map's pattern leaves it alone.
        assert_eq!(address(&[(1, 0, 1), (0, 1, 1)]), 0x10_1000);
    }

    #[test]
    fn a_models_see_through_shapes_keep_its_material_order_whatever_the_view() {
        // A sky's layers as the game has them: a far wing, the swirl, and a glow nearer than
        // both that must come last (it writes depth; drawn first it cuts a hole in the swirl).
        // The scene graph lists the glow's shape first, to show the order is the materials'.
        let model = layered(&[true, true, true], &[(2, [0.0, 0.0, -100.0]), (0, [0.0, 0.0, -900.0]), (1, [300.0, 0.0, -500.0])]);
        let pose = model.rest_pose();
        for step in 0..24 {
            let mut picture = Picture::begin(eye_turned(step as f32 * 0.3), [0.0, -1.0, 0.0]);
            picture.draw(&instance(&model, 0x10_0000, math::IDENTITY, &pose, false));
            assert_eq!(calls(&picture.finish().bytes), [0x10_0200, 0x10_0300, 0x10_0100], "turned {step} steps");
        }
    }

    #[test]
    fn whole_models_are_ordered_far_to_near_and_a_turn_of_the_head_changes_nothing() {
        // Two see-through shapes each; the near model is drawn first.
        let model = layered(&[true, true], &[(0, [0.0, 0.0, 50.0]), (1, [0.0, 0.0, -50.0])]);
        let pose = model.rest_pose();
        let (near, far) = (math::translation([100.0, 0.0, -1000.0]), math::translation([-100.0, 0.0, -1100.0]));
        for step in 0..24 {
            let mut picture = Picture::begin(eye_turned(step as f32 * 0.3), [0.0, -1.0, 0.0]);
            picture.draw(&instance(&model, 0x10_0000, near, &pose, false));
            picture.draw(&instance(&model, 0x20_0000, far, &pose, false));
            // The far one whole, then the near one whole: never shape by shape.
            assert_eq!(calls(&picture.finish().bytes), [0x20_0100, 0x20_0200, 0x10_0100, 0x10_0200], "turned {step} steps");
        }
        // Models at one distance (a ship's parts about one origin) stay in the order drawn.
        let mut picture = Picture::begin(eye_turned(0.0), [0.0, -1.0, 0.0]);
        picture.draw(&instance(&model, 0x10_0000, near, &pose, false));
        picture.draw(&instance(&model, 0x20_0000, near, &pose, false));
        assert_eq!(calls(&picture.finish().bytes), [0x10_0100, 0x10_0200, 0x20_0100, 0x20_0200]);
    }

    #[test]
    fn a_sky_is_drawn_whole_before_what_follows_it() {
        // An opaque dome (material 1) under two see-through layers, then an opaque model with a
        // see-through part, far beyond the sky's origin.
        let sky = layered(&[true, false, true], &[(2, [0.0; 3]), (1, [0.0; 3]), (0, [0.0; 3])]);
        let thing = layered(&[true, false], &[(0, [0.0; 3]), (1, [0.0; 3])]);
        let (sky_pose, thing_pose) = (sky.rest_pose(), thing.rest_pose());
        let mut picture = Picture::begin(eye_turned(0.4), [0.0, -1.0, 0.0]);
        picture.draw(&instance(&sky, 0x10_0000, math::IDENTITY, &sky_pose, true));
        picture.draw(&instance(&thing, 0x20_0000, math::translation([0.0, 0.0, -5000.0]), &thing_pose, false));
        assert_eq!(
            calls(&picture.finish().bytes),
            // The sky's dome, its layers in material order; the thing's opaque shape; its glow.
            [0x10_0200, 0x10_0300, 0x10_0100, 0x20_0200, 0x20_0100]
        );
    }

    #[test]
    fn projections_map_the_view_edges_to_the_picture_edges() {
        let p = perspective(-0.9, 0.7, 0.8, -0.6, 0.1, 1000.0);
        // A point on the right edge, 5 units ahead.
        let z = -5.0f32;
        let x = 0.7f32.tan() * 5.0;
        let ndc = (p[0] * x + p[1] * z) / -z;
        assert!((ndc - 1.0).abs() < 1e-5, "{ndc}");
        let y = (-0.6f32).tan() * 5.0;
        let ndc = (p[2] * y + p[3] * z) / -z;
        assert!((ndc + 1.0).abs() < 1e-5, "{ndc}");
    }

    #[test]
    fn plain_texture_matrices_pivot_about_their_center() {
        // The game's PlanetMat_v: scale (1, 1.3) about the middle, moved by -0.2627 along S.
        let tm = TexMatrix {
            projection: 1,
            mode: 0,
            maya: false,
            center: [0.5, 0.5, 0.5],
            scale: [1.0, 1.3],
            rotation: 0.0,
            translation: [-0.2627, 0.0],
            effect: [[0.0; 4]; 4],
        };
        let m = texture_matrix(&tm, None, &math::IDENTITY, &math::IDENTITY, &[0.0; 6]);
        assert!((m[0][3] + 0.2627).abs() < 1e-6 && (m[1][1] - 1.3).abs() < 1e-6 && (m[1][3] + 0.15).abs() < 1e-6, "{m:?}");
    }

    #[test]
    fn billboards_face_the_viewer() {
        let m = math::mul(&math::rotation_y(1.0), &math::scale(2.0));
        let b = billboard(&m);
        assert!((b[0][0] - 2.0).abs() < 1e-5 && b[0][2].abs() < 1e-6 && (b[2][2] - 2.0).abs() < 1e-5);
    }
}
