//! What a material needs to be shaded and that `sb4_j3d` leaves in the file: its colours, TEV stages,
//! alpha test and blending (MAT3), and the colours a register animation (.brk) sets.

use super::read::{be16, be32, byte, section, string};
use sb4_j3d::{Material, Model, TexGen, TexMatrix};

pub type Rgba = [f32; 4];

const ENTRY_SIZE: usize = 0x14C;
const MAX_STAGES: usize = 16;
const NONE: u16 = 0xFFFF;

/// One TEV stage: the colour and alpha formulas are (a, b, c, d, op, bias, scale, clamp, out register).
#[derive(Clone, Copy)]
pub struct Stage {
    pub coord: u8,
    pub map: u8,
    pub channel: u8,
    pub color: [u8; 9],
    pub alpha: [u8; 9],
    pub konst_color: u8,
    pub konst_alpha: u8,
    pub ras_swap: usize,
    pub tex_swap: usize,
}

#[derive(Clone, Copy)]
pub struct AlphaTest {
    pub compare: [u8; 2],
    pub reference: [u8; 2],
    pub op: u8,
}

pub struct Shading {
    pub name: String,
    pub maps: [Option<usize>; 8],
    pub gens: Vec<TexGen>,
    pub tex_matrices: [Option<TexMatrix>; 10],
    pub stages: Vec<Stage>,
    pub mat_color: Rgba,
    pub amb_color: Rgba,
    pub lit: bool,
    pub vtx_color: bool,
    pub lit_alpha: bool,
    pub vtx_alpha: bool,
    /// TEV registers C0 to C2, then the previous-stage register.
    pub regs: [Rgba; 4],
    pub konst: [Rgba; 4],
    pub swap: [[u8; 4]; 4],
    pub alpha_test: AlphaTest,
    pub blend: bool,
    pub z_write: bool,
    /// A stage reads the screen-behind dummy: drawn as chrome.
    pub mirror: bool,
}

impl Shading {
    fn new(m: &Material) -> Self {
        Shading {
            name: m.name.clone(),
            maps: m.textures.map(|t| t.map(usize::from)),
            gens: m.texgens.clone(),
            tex_matrices: m.tex_matrices,
            stages: Vec::new(),
            mat_color: [1.0; 4],
            amb_color: [0.0; 4],
            lit: false,
            vtx_color: false,
            lit_alpha: false,
            vtx_alpha: false,
            regs: [[0.0; 4]; 4],
            konst: [[0.0; 4]; 4],
            swap: [[0, 1, 2, 3]; 4],
            alpha_test: AlphaTest { compare: [7, 7], reference: [0, 0], op: 0 },
            blend: false,
            z_write: true,
            mirror: false,
        }
    }
}

fn rgba8(d: &[u8], o: usize) -> Option<Rgba> {
    let b = d.get(o..o + 4)?;
    Some([0, 1, 2, 3].map(|k| b[k] as f32 / 255.0))
}

fn rgba16(d: &[u8], o: usize) -> Option<Rgba> {
    let mut c = [0.0; 4];
    for (k, v) in c.iter_mut().enumerate() {
        *v = be16(d, o + k * 2)? as i16 as f32 / 255.0;
    }
    Some(c)
}

/// (lit, takes the vertex colour) from a colour channel control.
fn channel(d: &[u8], o: usize) -> Option<(bool, bool)> {
    Some((byte(d, o)? != 0, byte(d, o + 1)? == 1))
}

fn nine(d: &[u8], o: usize) -> Option<[u8; 9]> {
    d.get(o..o + 9)?.try_into().ok()
}

/// The shading of every material of the model, in the model's order.
pub fn read(model: &Model) -> Option<Vec<Shading>> {
    let mat = section(&model.bytes, b"MAT3")?;
    let table = |k: usize| be32(mat, 0x0C + k * 4).map(|v| v as usize).filter(|&v| v != 0);
    let (inits, remap) = (table(0)?, table(1)?);
    let mut out = Vec::with_capacity(model.materials.len());
    for (i, m) in model.materials.iter().enumerate() {
        let entry = inits + be16(mat, remap + i * 2)? as usize * ENTRY_SIZE;
        out.push(read_one(mat, entry, &table, m)?);
    }
    Some(out)
}

fn read_one(mat: &[u8], e: usize, table: &dyn Fn(usize) -> Option<usize>, m: &Material) -> Option<Shading> {
    let index = |o: usize| be16(mat, e + o).filter(|&v| v != NONE).map(usize::from);
    let mut s = Shading::new(m);
    if let (Some(c), Some(t)) = (index(0x08), table(5)) {
        s.mat_color = rgba8(mat, t + c * 4)?;
    }
    if let (Some(c), Some(t)) = (index(0x14), table(8)) {
        s.amb_color = rgba8(mat, t + c * 4)?;
    }
    if let (Some(c), Some(t)) = (index(0x0C), table(7)) {
        (s.lit, s.vtx_color) = channel(mat, t + c * 8)?;
    }
    if let (Some(c), Some(t)) = (index(0x0E), table(7)) {
        (s.lit_alpha, s.vtx_alpha) = channel(mat, t + c * 8)?;
    }
    for k in 0..4 {
        if let (Some(c), Some(t)) = (index(0xDC + k * 2), table(17)) {
            s.regs[k] = rgba16(mat, t + c * 8)?;
        }
        if let (Some(c), Some(t)) = (index(0x94 + k * 2), table(18)) {
            s.konst[k] = rgba8(mat, t + c * 4)?;
        }
    }
    read_stages(mat, e, table, &mut s)?;
    for k in 0..4 {
        if let (Some(c), Some(t)) = (index(0x124 + k * 2), table(22)) {
            s.swap[k] = mat.get(t + c * 4..t + c * 4 + 4)?.try_into().ok()?;
        }
    }
    if let (Some(c), Some(t)) = (index(0x146), table(24)) {
        let q = t + c * 8;
        s.alpha_test =
            AlphaTest { compare: [byte(mat, q)?, byte(mat, q + 3)?], reference: [byte(mat, q + 1)?, byte(mat, q + 4)?], op: byte(mat, q + 2)? };
    }
    if let (Some(c), Some(t)) = (index(0x148), table(25)) {
        s.blend = byte(mat, t + c * 4)? == 1;
    }
    if let (Some(z), Some(t)) = (byte(mat, e + 6).filter(|&v| v != 0xFF), table(26)) {
        s.z_write = byte(mat, t + z as usize * 4 + 2)? != 0;
    }
    Some(s)
}

fn read_stages(mat: &[u8], e: usize, table: &dyn Fn(usize) -> Option<usize>, s: &mut Shading) -> Option<()> {
    let index = |o: usize| be16(mat, e + o).filter(|&v| v != NONE).map(usize::from);
    let count = match (byte(mat, e + 4)?, table(19)) {
        (0xFF, _) | (_, None) => 1,
        (n, Some(t)) => byte(mat, t + n as usize)? as usize,
    };
    for k in 0..count.min(MAX_STAGES) {
        let mut st = Stage {
            coord: 0xFF,
            map: 0xFF,
            channel: 0xFF,
            color: [0; 9],
            alpha: [0; 9],
            konst_color: 0x0C,
            konst_alpha: 0x1C,
            ras_swap: 0,
            tex_swap: 0,
        };
        if let (Some(o), Some(t)) = (index(0xBC + k * 2), table(16)) {
            let q = t + o * 4;
            (st.coord, st.map, st.channel) = (byte(mat, q)?, byte(mat, q + 1)?, byte(mat, q + 2)?);
        }
        let (Some(c), Some(t)) = (index(0xE4 + k * 2), table(20)) else { break };
        let q = t + c * 20;
        st.color = nine(mat, q + 1)?;
        st.alpha = nine(mat, q + 10)?;
        st.konst_color = byte(mat, e + 0x9C + k)?;
        st.konst_alpha = byte(mat, e + 0xAC + k)?;
        if let (Some(w), Some(t)) = (index(0x104 + k * 2), table(21)) {
            st.ras_swap = (byte(mat, t + w * 4)? & 3) as usize;
            st.tex_swap = (byte(mat, t + w * 4 + 1)? & 3) as usize;
        }
        s.stages.push(st);
    }
    Some(())
}

/// Puts the first frame of a register animation's colours into the materials it names.
pub fn apply_register_animation(d: &[u8], shadings: &mut [Shading]) -> Option<()> {
    if d.len() < 0x78 || &d[4..8] != b"brk1" || &d[0x20..0x24] != b"TRK1" {
        return None;
    }
    let t = &d[0x20..];
    let area = |k: usize| be32(t, 0x20 + k * 4).map(|v| v as usize);
    for kind in 0..2 {
        let count = be16(t, 0x0C + kind * 2)? as usize;
        let (entries, names) = (area(kind)?, area(4 + kind)?);
        for i in 0..count.min(be16(t, names)? as usize) {
            let name = string(t, names + be16(t, names + 4 + i * 4 + 2)? as usize, 64)?;
            let e = entries + i * 28;
            let mut c = [0.0; 4];
            for (ch, v) in c.iter_mut().enumerate() {
                *v = first_frame_value(t, e + ch * 6, area(6 + kind * 4 + ch)?)? / 255.0;
            }
            let reg = (byte(t, e + 24)? & 3) as usize;
            for s in shadings.iter_mut().filter(|s| s.name == name) {
                *(if kind == 0 { &mut s.regs[reg] } else { &mut s.konst[reg] }) = c;
            }
        }
    }
    Some(())
}

/// One channel's value at frame 0: the only key, or the last key at or before it. A key is its
/// time, value and one or two tangents.
fn first_frame_value(t: &[u8], at: usize, values: usize) -> Option<f32> {
    let (n, first) = (be16(t, at)? as usize, be16(t, at + 2)? as usize);
    let stride = if be16(t, at + 4)? != 0 { 4 } else { 3 };
    let word = |k: usize| be16(t, values + (first + k) * 2).map(|v| v as i16);
    let mut v = if n <= 1 { word(0)? } else { word(1)? };
    if n > 1 {
        for k in 0..n {
            if word(k * stride)? <= 0 {
                v = word(k * stride + 1)?;
            }
        }
    }
    Some(v as f32)
}
