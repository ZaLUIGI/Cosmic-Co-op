//! The game's 3x4 matrices (`Mtx`: three rows of x, y, z and the translation), as read from and
//! written to guest memory.

use sb4_runtime::Mem;

pub type Mtx = [f32; 12];

pub fn read(mem: Mem, at: u32) -> Mtx {
    std::array::from_fn(|i| mem.rf32(at + 4 * i as u32))
}

pub fn write(mem: Mem, at: u32, m: &Mtx) {
    for (i, v) in m.iter().enumerate() {
        mem.wf32(at + 4 * i as u32, *v);
    }
}

pub fn mul(a: &Mtx, b: &Mtx) -> Mtx {
    let mut out = [0.0; 12];
    for row in 0..3 {
        for col in 0..4 {
            let mut sum = (0..3).map(|k| a[row * 4 + k] * b[k * 4 + col]).sum::<f32>();
            if col == 3 {
                sum += a[row * 4 + 3];
            }
            out[row * 4 + col] = sum;
        }
    }
    out
}

/// The inverse of an affine matrix; `None` when it has no inverse (a collapsed one).
pub fn inverse(m: &Mtx) -> Option<Mtx> {
    let a = |r: usize, c: usize| m[r * 4 + c];
    let cof = |r0: usize, r1: usize, c0: usize, c1: usize| a(r0, c0) * a(r1, c1) - a(r0, c1) * a(r1, c0);
    let det = a(0, 0) * cof(1, 2, 1, 2) - a(0, 1) * cof(1, 2, 0, 2) + a(0, 2) * cof(1, 2, 0, 1);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let r = [
        [cof(1, 2, 1, 2) * inv, -cof(0, 2, 1, 2) * inv, cof(0, 1, 1, 2) * inv],
        [-cof(1, 2, 0, 2) * inv, cof(0, 2, 0, 2) * inv, -cof(0, 1, 0, 2) * inv],
        [cof(1, 2, 0, 1) * inv, -cof(0, 2, 0, 1) * inv, cof(0, 1, 0, 1) * inv],
    ];
    let t = [a(0, 3), a(1, 3), a(2, 3)];
    let mut out = [0.0; 12];
    for row in 0..3 {
        out[row * 4..row * 4 + 3].copy_from_slice(&r[row]);
        out[row * 4 + 3] = -(r[row][0] * t[0] + r[row][1] * t[1] + r[row][2] * t[2]);
    }
    Some(out)
}

/// The matrix shrunk to a point where it stands: J3D draws nothing with it.
pub fn collapsed(m: &Mtx) -> Mtx {
    let mut out = [0.0; 12];
    for row in 0..3 {
        out[row * 4 + 3] = m[row * 4 + 3];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes_a_matrix() {
        let m: Mtx = [0.0, -2.0, 0.0, 10.0, 2.0, 0.0, 0.0, -5.0, 0.0, 0.0, 0.5, 3.0];
        let id = mul(&inverse(&m).unwrap(), &m);
        let want: Mtx = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        assert!(id.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5), "{id:?}");
        assert!(inverse(&collapsed(&m)).is_none());
    }
}
