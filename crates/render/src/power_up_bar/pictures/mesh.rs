//! A model's triangles in its rest pose. Skinned vertices are stored in that pose already, so only
//! rigid ones are moved by their joint.

use super::norm;
use super::read::{Cursor, be16, byte, float};
use sb4_j3d::math::{self, IDENTITY, Mtx};
use sb4_j3d::{DrawMatrix, Model, Shape, VertexArray};

#[derive(Clone, Copy)]
pub struct Vert {
    pub p: [f32; 3],
    pub n: [f32; 3],
    pub u: [f32; 3],
    pub v: [f32; 3],
    pub c: [u8; 4],
}

pub struct Tri {
    pub v: [Vert; 3],
    pub material: Option<usize>,
}

const SLOTS: usize = 10;
const TRIANGLES: u8 = 0x90;
const STRIP: u8 = 0x98;
const FAN: u8 = 0xA0;

pub fn triangles(model: &Model) -> Option<Vec<Tri>> {
    let draws = model.draw_matrix_values(&model.world_matrices(&model.rest_pose()));
    let matrix = |i: usize| match model.draw_matrices.get(i) {
        Some(DrawMatrix::Joint(_)) => draws[i],
        _ => IDENTITY,
    };
    let mut material_of = vec![None; model.shapes.len()];
    for &(shape, material) in &model.draws {
        material_of[shape as usize] = Some(material as usize);
    }
    let mut out = Vec::new();
    for (shape, material) in model.shapes.iter().zip(material_of) {
        let mut slots = [0u16; SLOTS];
        for packet in &shape.packets {
            for (slot, v) in slots.iter_mut().zip(&packet.slots) {
                if let Some(v) = v {
                    *slot = *v;
                }
            }
            let list = model.bytes.get(packet.list.clone())?;
            read_list(model, shape, list, &|slot| matrix(slots.get(slot).copied().unwrap_or(0) as usize), material, &mut out)?;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn read_list(model: &Model, shape: &Shape, list: &[u8], matrix: &dyn Fn(usize) -> Mtx, material: Option<usize>, out: &mut Vec<Tri>) -> Option<()> {
    let mut r = Cursor::new(list);
    while let Some(op) = r.u8() {
        if !matches!(op, TRIANGLES | STRIP | FAN) {
            break;
        }
        let count = r.u16()? as usize;
        let mut vs = Vec::with_capacity(count);
        for _ in 0..count {
            vs.push(vertex(model, shape, &mut r, matrix)?);
        }
        let mut add = |a: usize, b: usize, c: usize| out.push(Tri { v: [vs[a], vs[b], vs[c]], material });
        match op {
            TRIANGLES => (0..count.saturating_sub(2)).step_by(3).for_each(|i| add(i, i + 1, i + 2)),
            STRIP => (0..count.saturating_sub(2)).for_each(|i| if i % 2 == 1 { add(i + 1, i, i + 2) } else { add(i, i + 1, i + 2) }),
            _ => (1..count.saturating_sub(1)).for_each(|i| add(0, i, i + 1)),
        }
    }
    Some(())
}

fn vertex(model: &Model, shape: &Shape, r: &mut Cursor, matrix: &dyn Fn(usize) -> Mtx) -> Option<Vert> {
    let mut slot = 0;
    let (mut position, mut normal, mut color) = (0, None, None);
    let mut coords = [None; 3];
    for &(attr, kind) in &shape.attributes {
        let value = match kind {
            1 | 2 => r.u8()? as usize,
            3 => r.u16()? as usize,
            _ => 0,
        };
        match attr {
            0 => slot = value / 3,
            9 => position = value,
            10 => normal = Some(value),
            11 => color = Some(value),
            13..=15 => coords[attr as usize - 13] = Some(value),
            _ => {}
        }
    }
    let m = matrix(slot);
    let mut v = Vert { p: [0.0; 3], n: [0.0; 3], u: [0.0; 3], v: [0.0; 3], c: [255; 4] };
    if let Some(a) = &model.arrays[0] {
        v.p = math::transform(&m, vec3(model, a, position * 3)?);
    }
    if let (Some(a), Some(i)) = (&model.arrays[1], normal) {
        let n = math::transform(&math::rotation_only(&m), vec3(model, a, i * 3)?);
        v.n = norm(n);
    }
    if let (Some(a), Some(i)) = (&model.arrays[3], color) {
        v.c = vertex_color(model, a, i)?;
    }
    for (k, c) in coords.iter().enumerate() {
        if let (Some(a), Some(i)) = (&model.arrays[5 + k], c) {
            v.u[k] = component(model, a, i * 2)?;
            v.v[k] = component(model, a, i * 2 + 1)?;
        }
    }
    Some(v)
}

fn vec3(model: &Model, a: &VertexArray, first: usize) -> Option<[f32; 3]> {
    Some([component(model, a, first)?, component(model, a, first + 1)?, component(model, a, first + 2)?])
}

/// Element `i` of a vertex array, as a number.
fn component(model: &Model, a: &VertexArray, i: usize) -> Option<f32> {
    let d = &model.bytes;
    let scale = 1.0 / (1u32 << a.frac.min(31)) as f32;
    Some(match a.kind {
        0 => byte(d, a.offset + i)? as f32 * scale,
        1 => byte(d, a.offset + i)? as i8 as f32 * scale,
        2 => be16(d, a.offset + i * 2)? as f32 * scale,
        3 => be16(d, a.offset + i * 2)? as i16 as f32 * scale,
        _ => float(d, a.offset + i * 4)?,
    })
}

fn vertex_color(model: &Model, a: &VertexArray, i: usize) -> Option<[u8; 4]> {
    let d = &model.bytes;
    let at = a.offset;
    let rgb = |o: usize| Some([byte(d, o)?, byte(d, o + 1)?, byte(d, o + 2)?]);
    Some(match a.kind {
        0 => {
            let v = be16(d, at + i * 2)? as u32;
            [((v >> 11) & 31) * 255 / 31, ((v >> 5) & 63) * 255 / 63, (v & 31) * 255 / 31, 255].map(|c| c as u8)
        }
        1 => {
            let [r, g, b] = rgb(at + i * 3)?;
            [r, g, b, 255]
        }
        2 => {
            let [r, g, b] = rgb(at + i * 4)?;
            [r, g, b, 255]
        }
        3 => {
            let v = be16(d, at + i * 2)? as u32;
            [v >> 12, (v >> 8) & 15, (v >> 4) & 15, v & 15].map(|c| (c * 17) as u8)
        }
        4 => {
            let [a, b, c] = rgb(at + i * 3)?;
            let v = (a as u32) << 16 | (b as u32) << 8 | c as u32;
            [v >> 18, (v >> 12) & 63, (v >> 6) & 63, v & 63].map(|c| (c * 255 / 63) as u8)
        }
        _ => {
            let [r, g, b] = rgb(at + i * 4)?;
            [r, g, b, byte(d, at + i * 4 + 3)?]
        }
    })
}
