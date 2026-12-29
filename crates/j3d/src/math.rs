//! The 3x4 matrices GX works with: three rows, the translation in the last column, and an
//! implied bottom row of (0, 0, 0, 1). Points are column vectors.

pub type Mtx = [[f32; 4]; 3];

pub const IDENTITY: Mtx = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

/// `a * b`.
pub fn mul(a: &Mtx, b: &Mtx) -> Mtx {
    let mut m = [[0.0; 4]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
        row[3] += a[i][3];
    }
    m
}

/// Scale, then rotation about X, then Y, then Z, then translation (`T * Rz * Ry * Rx * S`):
/// a J3D joint's local matrix. Angles are in radians.
pub fn from_srt(s: [f32; 3], r: [f32; 3], t: [f32; 3]) -> Mtx {
    let (sx, cx) = r[0].sin_cos();
    let (sy, cy) = r[1].sin_cos();
    let (sz, cz) = r[2].sin_cos();
    let rot = [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ];
    let mut m = [[0.0; 4]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = rot[i][j] * s[j];
        }
        m[i][3] = t[i];
    }
    m
}

pub fn translation(t: [f32; 3]) -> Mtx {
    let mut m = IDENTITY;
    for i in 0..3 {
        m[i][3] = t[i];
    }
    m
}

pub fn scale(s: f32) -> Mtx {
    let mut m = IDENTITY;
    for (i, row) in m.iter_mut().enumerate() {
        row[i] = s;
    }
    m
}

/// A rotation by `angle` radians about the Y axis.
pub fn rotation_y(angle: f32) -> Mtx {
    let (s, c) = angle.sin_cos();
    [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]]
}

/// The rotation a unit quaternion `(x, y, z, w)` makes, then the translation `t`.
pub fn from_pose(q: [f32; 4], t: [f32; 3]) -> Mtx {
    let [x, y, z, w] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), t[0]],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), t[1]],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), t[2]],
    ]
}

pub fn scaled(m: &Mtx, k: f32) -> Mtx {
    m.map(|row| row.map(|v| v * k))
}

pub fn add(a: &Mtx, b: &Mtx) -> Mtx {
    let mut m = *a;
    for i in 0..3 {
        for j in 0..4 {
            m[i][j] += b[i][j];
        }
    }
    m
}

fn det3(m: &Mtx) -> f32 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// The inverse, or `None` when the matrix flattens space.
pub fn inverse(m: &Mtx) -> Option<Mtx> {
    let det = det3(m);
    if det.abs() < 1e-20 || !det.is_finite() {
        return None;
    }
    let k = 1.0 / det;
    let mut r = [[0.0; 4]; 3];
    r[0][0] = (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * k;
    r[0][1] = (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * k;
    r[0][2] = (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * k;
    r[1][0] = (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * k;
    r[1][1] = (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * k;
    r[1][2] = (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * k;
    r[2][0] = (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * k;
    r[2][1] = (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * k;
    r[2][2] = (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * k;
    for i in 0..3 {
        r[i][3] = -(r[i][0] * m[0][3] + r[i][1] * m[1][3] + r[i][2] * m[2][3]);
    }
    Some(r)
}

/// The matrix that carries normals along with `m`: the inverse transpose of its 3x3 part.
pub fn normal_matrix(m: &Mtx) -> [[f32; 3]; 3] {
    match inverse(m) {
        Some(inv) => [
            [inv[0][0], inv[1][0], inv[2][0]],
            [inv[0][1], inv[1][1], inv[2][1]],
            [inv[0][2], inv[1][2], inv[2][2]],
        ],
        None => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    }
}

pub fn transform(m: &Mtx, p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3])
}

/// `m` without its translation.
pub fn rotation_only(m: &Mtx) -> Mtx {
    let mut r = *m;
    for row in &mut r {
        row[3] = 0.0;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Mtx, b: &Mtx) -> bool {
        a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn srt_rotates_x_then_y_then_z() {
        let m = from_srt([2.0, 1.0, 1.0], [0.0, 0.0, std::f32::consts::FRAC_PI_2], [1.0, 2.0, 3.0]);
        // X scaled by 2, turned a quarter about Z onto +Y, then moved.
        let p = transform(&m, [1.0, 0.0, 0.0]);
        assert!((p[0] - 1.0).abs() < 1e-5 && (p[1] - 4.0).abs() < 1e-5 && (p[2] - 3.0).abs() < 1e-5, "{p:?}");
    }

    #[test]
    fn inverse_undoes() {
        let m = from_srt([1.5, 0.5, 2.0], [0.3, -1.1, 2.0], [10.0, -4.0, 7.0]);
        let inv = inverse(&m).unwrap();
        assert!(close(&mul(&m, &inv), &IDENTITY));
        assert!(close(&mul(&inv, &m), &IDENTITY));
        assert!(inverse(&scale(0.0)).is_none());
    }

    #[test]
    fn poses_match_rotations() {
        let half = std::f32::consts::FRAC_PI_4;
        let q = [0.0, half.sin(), 0.0, half.cos()];
        assert!(close(&from_pose(q, [0.0; 3]), &rotation_y(std::f32::consts::FRAC_PI_2)));
    }
}
