//! Which expression of a face and which pose of a hand is drawn, and which shapes of a model its
//! player hides. A shape is shown and hidden by a flag of its own in the model data.
//!
//! The model data of the game's own faces and hands is shared with the player's Mario, whose draws
//! hide all but his pose, so the draws of the puppets' let every shape through and a puppet's
//! collapsed joints leave just its player's. The data of a copy only puppets use gets the shapes
//! its player hides.

use std::sync::Mutex;

use sb4_runtime::{Cpu, Mem};

use super::puppet::{is_ram, ram_word, read_string};

pub use super::dress::joint_named;

unsafe extern "Rust" {
    /// `DrawBufferExecuter::drawOpa(this)` and `drawXlu(this)`.
    safe fn orig_fn_804afdd0(c: &mut Cpu);
    safe fn orig_fn_804afe20(c: &mut Cpu);
}

/// `DrawBufferExecuter`: its draw buffer, whose first word is the model data it draws.
const EXECUTER_BUFFER: u32 = 0x10;
/// `J3DModelData`: the joints, and their count (u16).
pub(super) const DATA_JOINTS: u32 = 0x28;
pub(super) const DATA_JOINT_COUNT: u32 = 0x2C;
/// `J3DJoint`: its first material; `J3DMaterial`: the next one and its shape.
pub(super) const JOINT_MATERIAL: u32 = 0x58;
const MATERIAL_NEXT: u32 = 0x04;
const MATERIAL_SHAPE: u32 = 0x08;
/// `J3DMaterial`: its number (u16). The materials' names in the model data (a `JUTNameTab`), and the table in that.
const MATERIAL_INDEX: u32 = 0x14;
const DATA_MATERIAL_NAMES: u32 = 0x64;
const NAMES_TABLE: u32 = 0x04;
/// `J3DShape`: flags, bit 0 hides it.
const SHAPE_FLAGS: u32 = 0x0C;
const SHAPE_HIDDEN: u32 = 1;
/// Longest material list followed, and most joints and shapes counted.
const MAX_MATERIALS: usize = 32;
const MAX_JOINTS: u32 = 256;
const MAX_SHAPES: usize = 64;

/// The model data of this stage's puppets' faces and hands.
static POSED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The model data only puppets draw, with the shapes of it hidden now (one bit each, in the order of [`shapes_of`]).
static MASKS: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

pub fn add(data: u32) {
    let mut posed = POSED.lock().unwrap();
    if !posed.contains(&data) {
        posed.push(data);
    }
}

pub fn forget() {
    POSED.lock().unwrap().clear();
    MASKS.lock().unwrap().clear();
}

/// Starts the masks of a frame over.
pub fn clear_masks() {
    MASKS.lock().unwrap().clear();
}

/// The first player to say which shapes of `data` are hidden is the one it is drawn for.
pub fn mask(data: u32, hidden: u64) {
    let mut masks = MASKS.lock().unwrap();
    if masks.iter().all(|m| m.0 != data) {
        masks.push((data, hidden));
    }
}

/// Every shape of a model's data: joint by joint, material by material.
pub fn shapes_of(mem: Mem, data: u32) -> Vec<u32> {
    materials_of(mem, data).into_iter().map(|(_, shape)| shape).collect()
}

/// The materials of a model's data, each with the shape it colours.
fn materials_of(mem: Mem, data: u32) -> Vec<(u32, u32)> {
    let Some(joints) = ram_word(mem, data + DATA_JOINTS) else { return Vec::new() };
    let count = u32::from(mem.r16(data + DATA_JOINT_COUNT)).min(MAX_JOINTS);
    let mut found = Vec::new();
    for joint in (0..count).filter_map(|i| ram_word(mem, joints + 4 * i)) {
        let first = ram_word(mem, joint + JOINT_MATERIAL);
        let materials = std::iter::successors(first, |&m| ram_word(mem, m + MATERIAL_NEXT));
        let shaped = materials.take(MAX_MATERIALS).filter_map(|m| Some((m, ram_word(mem, m + MATERIAL_SHAPE)?)));
        found.extend(shaped.filter(|(_, shape)| is_ram(shape + SHAPE_FLAGS, 4)));
    }
    found
}

/// Hides all of a model but what some of its materials colour. Gives the shapes that were not hidden yet; none if it has no such material.
pub fn leave_only(mem: Mem, data: u32, materials: &[&str]) -> Vec<u32> {
    let is_it = |at: u32| material_name(mem, data, at).is_some_and(|name| materials.contains(&name.as_str()));
    let (kept, others): (Vec<_>, Vec<_>) = materials_of(mem, data).into_iter().partition(|&(at, _)| is_it(at));
    let shown = others.into_iter().map(|(_, shape)| shape).filter(|shape| mem.r32(shape + SHAPE_FLAGS) & SHAPE_HIDDEN == 0);
    let hidden: Vec<u32> = if kept.is_empty() { Vec::new() } else { shown.collect() };
    hidden.iter().for_each(|shape| mem.w32(shape + SHAPE_FLAGS, mem.r32(shape + SHAPE_FLAGS) | SHAPE_HIDDEN));
    hidden
}

fn material_name(mem: Mem, data: u32, material: u32) -> Option<String> {
    let names = ram_word(mem, ram_word(mem, data + DATA_MATERIAL_NAMES)? + NAMES_TABLE)?;
    Some(read_string(mem, names + u32::from(mem.r16(names + 4 + 4 * u32::from(mem.r16(material + MATERIAL_INDEX)) + 2)), 31))
}

/// The shape that a model's material colours.
pub fn shape_of(mem: Mem, data: u32, material: &str) -> Option<u32> {
    materials_of(mem, data).into_iter().find(|&(at, _)| material_name(mem, data, at).as_deref() == Some(material)).map(|(_, shape)| shape)
}

pub fn unhide(mem: Mem, shapes: impl IntoIterator<Item = u32>) {
    shapes.into_iter().for_each(|shape| mem.w32(shape + SHAPE_FLAGS, mem.r32(shape + SHAPE_FLAGS) & !SHAPE_HIDDEN));
}

/// The shapes of a model's data that are hidden now.
pub fn hidden_mask(mem: Mem, data: u32) -> u64 {
    let hidden = |shape: &u32| mem.r32(shape + SHAPE_FLAGS) & SHAPE_HIDDEN != 0;
    shapes_of(mem, data).iter().take(MAX_SHAPES).enumerate().filter(|(_, s)| hidden(s)).fold(0, |mask, (i, _)| mask | 1 << i)
}

#[unsafe(no_mangle)]
pub fn hle_coop_draw_opa(c: &mut Cpu) {
    draw_every_pose(c, orig_fn_804afdd0);
}

#[unsafe(no_mangle)]
pub fn hle_coop_draw_xlu(c: &mut Cpu) {
    draw_every_pose(c, orig_fn_804afe20);
}

fn draw_every_pose(c: &mut Cpu, draw: fn(&mut Cpu)) {
    let mem = c.mem;
    let data = ram_word(mem, c.r[3] + EXECUTER_BUFFER).and_then(|buffer| ram_word(mem, buffer));
    let changed = data.map(|data| flags_for_draw(mem, data)).unwrap_or_default();
    for &(shape, _, flags) in &changed {
        mem.w32(shape + SHAPE_FLAGS, flags);
    }
    draw(c);
    for &(shape, before, _) in &changed {
        mem.w32(shape + SHAPE_FLAGS, before);
    }
}

/// The shapes to draw differently from how they are, each with its flags as they are and as they should be for this draw.
fn flags_for_draw(mem: Mem, data: u32) -> Vec<(u32, u32, u32)> {
    let mask = MASKS.lock().unwrap().iter().find(|m| m.0 == data).map(|m| m.1);
    if let Some(mask) = mask {
        let with = |shape: u32, hidden: bool| {
            let flags = mem.r32(shape + SHAPE_FLAGS);
            (shape, flags, if hidden { flags | SHAPE_HIDDEN } else { flags & !SHAPE_HIDDEN })
        };
        return shapes_of(mem, data).into_iter().take(MAX_SHAPES).enumerate().map(|(i, shape)| with(shape, mask >> i & 1 != 0)).collect();
    }
    if !POSED.lock().unwrap().contains(&data) {
        return Vec::new();
    }
    let expressions = hidden_expression_shapes(mem, data);
    expressions.into_iter().map(|shape| (shape, mem.r32(shape + SHAPE_FLAGS), mem.r32(shape + SHAPE_FLAGS) & !SHAPE_HIDDEN)).collect()
}

/// The shapes of the joints after the first that are hidden now.
fn hidden_expression_shapes(mem: Mem, data: u32) -> Vec<u32> {
    let Some(joints) = ram_word(mem, data + DATA_JOINTS) else { return Vec::new() };
    let count = u32::from(mem.r16(data + DATA_JOINT_COUNT));
    let mut hidden = Vec::new();
    for joint in (1..count).filter_map(|i| ram_word(mem, joints + 4 * i)) {
        let first = ram_word(mem, joint + JOINT_MATERIAL);
        let materials = std::iter::successors(first, |&m| ram_word(mem, m + MATERIAL_NEXT));
        for shape in materials.take(MAX_MATERIALS).filter_map(|m| ram_word(mem, m + MATERIAL_SHAPE)) {
            if is_ram(shape + SHAPE_FLAGS, 4) && mem.r32(shape + SHAPE_FLAGS) & SHAPE_HIDDEN != 0 {
                hidden.push(shape);
            }
        }
    }
    hidden
}
