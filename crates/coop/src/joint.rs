//! One skeleton joint, packed small enough to send every frame.

/// A joint's local transform: rotation as a quantized unit quaternion, translation and scale per axis.
///
/// Reflections (a negative scale on one axis) are not kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Joint {
    /// Rotation as x, y, z, w, each times 32767.
    pub q: [i16; 4],
    /// Translation times 16.
    pub t: [i16; 3],
    /// Scale along each axis times 4096.
    pub s: [u16; 3],
}

const QUAT_STEP: f32 = 32767.0;
const TRANS_STEP: f32 = 16.0;
const SCALE_STEP: f32 = 4096.0;
// Below this a column has no usable direction.
const MIN_SCALE: f32 = 1e-6;
/// Rotations this far apart (the cosine of half the angle: 120 degrees) have no clear way between them.
const APART: f32 = 0.5;

type Vec3 = [f32; 3];

impl Joint {
    /// Splits a 3x4 row-major matrix into scale, rotation and translation.
    pub fn from_matrix(m: &[f32; 12]) -> Joint {
        let columns = [[m[0], m[4], m[8]], [m[1], m[5], m[9]], [m[2], m[6], m[10]]];
        let scale = columns.map(length);
        let rotation = rotation_columns(&columns, &scale);
        let [x, y, z, w] = quaternion_from_columns(&rotation);
        Joint {
            q: [x, y, z, w].map(|c| (c * QUAT_STEP).round() as i16),
            t: [m[3], m[7], m[11]].map(|c| (c * TRANS_STEP).round().clamp(-32768.0, 32767.0) as i16),
            s: scale.map(|c| (c * SCALE_STEP).round().clamp(0.0, 65535.0) as u16),
        }
    }

    /// Rebuilds the 3x4 row-major matrix: rotation times scale, plus translation.
    pub fn to_matrix(&self) -> [f32; 12] {
        let r = rotation_from_quaternion(self.q.map(|c| f32::from(c) / QUAT_STEP));
        let s = self.s.map(|c| f32::from(c) / SCALE_STEP);
        let t = self.t.map(|c| f32::from(c) / TRANS_STEP);
        let mut m = [0.0; 12];
        for row in 0..3 {
            for col in 0..3 {
                m[row * 4 + col] = r[row][col] * s[col];
            }
            m[row * 4 + 3] = t[row];
        }
        m
    }
}

impl Joint {
    /// The pose `f` of the way from this one to `next`, or the nearer of the two when they are too different.
    pub fn towards(&self, next: &Joint, f: f32) -> Joint {
        let collapsed = |joint: &Joint| joint.s.map(|s| s == 0);
        let q = quaternion_between(self.q.map(f32::from), next.q.map(f32::from), f);
        let (Some(q), true) = (q, collapsed(self) == collapsed(next)) else { return if f < 0.5 { *self } else { *next } };
        let between = |a: f32, b: f32| (a + (b - a) * f).round();
        Joint {
            q: q.map(|c| (c * QUAT_STEP).round() as i16),
            t: std::array::from_fn(|i| between(self.t[i].into(), next.t[i].into()) as i16),
            s: std::array::from_fn(|i| between(self.s[i].into(), next.s[i].into()) as u16),
        }
    }
}

/// The 3x4 matrix `f` of the way from `a` to `b`; `None` when they are turned too far from each other.
pub fn matrix_between(a: &[f32; 12], b: &[f32; 12], f: f32) -> Option<[f32; 12]> {
    let split = |m: &[f32; 12]| {
        let columns = [[m[0], m[4], m[8]], [m[1], m[5], m[9]], [m[2], m[6], m[10]]];
        let scale = columns.map(length);
        (quaternion_from_columns(&rotation_columns(&columns, &scale)), scale)
    };
    let ((qa, sa), (qb, sb)) = (split(a), split(b));
    let r = rotation_from_quaternion(quaternion_between(qa, qb, f)?);
    let between = |a: f32, b: f32| a + (b - a) * f;
    Some(std::array::from_fn(|i| match i % 4 {
        3 => between(a[i], b[i]),
        col => r[i / 4][col] * between(sa[col], sb[col]),
    }))
}

/// The unit quaternion `f` of the way from `a` to `b`, the short way round.
fn quaternion_between(a: [f32; 4], b: [f32; 4], f: f32) -> Option<[f32; 4]> {
    let dot = |a: &[f32; 4], b: &[f32; 4]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    let unit = |q: [f32; 4]| q.map(|c| c / dot(&q, &q).sqrt().max(MIN_SCALE));
    let (a, b) = (unit(a), unit(b));
    let near = dot(&a, &b);
    if near.abs() < APART {
        return None;
    }
    Some(unit(std::array::from_fn(|i| a[i] * (1.0 - f) + b[i] * f * near.signum())))
}

fn length(v: Vec3) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The unit axes of the rotation, with the scale divided out. A collapsed axis is rebuilt from the
/// other two; if more than one is collapsed there is nothing to rebuild from, so it is the identity.
fn rotation_columns(columns: &[Vec3; 3], scale: &[f32; 3]) -> [Vec3; 3] {
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let unit = |i: usize| (scale[i] > MIN_SCALE).then(|| columns[i].map(|c| c / scale[i]));
    match [unit(0), unit(1), unit(2)] {
        [Some(x), Some(y), Some(z)] => [x, y, z],
        [None, Some(y), Some(z)] => [cross(y, z), y, z],
        [Some(x), None, Some(z)] => [x, cross(z, x), z],
        [Some(x), Some(y), None] => [x, y, cross(x, y)],
        _ => identity,
    }
}

/// Unit quaternion (x, y, z, w) with a non-negative w, from the rotation's columns.
fn quaternion_from_columns(c: &[Vec3; 3]) -> [f32; 4] {
    let r = |row: usize, col: usize| c[col][row];
    let trace = r(0, 0) + r(1, 1) + r(2, 2);
    let [x, y, z, w] = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(r(2, 1) - r(1, 2)) / s, (r(0, 2) - r(2, 0)) / s, (r(1, 0) - r(0, 1)) / s, s / 4.0]
    } else if r(0, 0) >= r(1, 1) && r(0, 0) >= r(2, 2) {
        let s = (1.0 + r(0, 0) - r(1, 1) - r(2, 2)).sqrt() * 2.0;
        [s / 4.0, (r(0, 1) + r(1, 0)) / s, (r(0, 2) + r(2, 0)) / s, (r(2, 1) - r(1, 2)) / s]
    } else if r(1, 1) >= r(2, 2) {
        let s = (1.0 + r(1, 1) - r(0, 0) - r(2, 2)).sqrt() * 2.0;
        [(r(0, 1) + r(1, 0)) / s, s / 4.0, (r(1, 2) + r(2, 1)) / s, (r(0, 2) - r(2, 0)) / s]
    } else {
        let s = (1.0 + r(2, 2) - r(0, 0) - r(1, 1)).sqrt() * 2.0;
        [(r(0, 2) + r(2, 0)) / s, (r(1, 2) + r(2, 1)) / s, s / 4.0, (r(1, 0) - r(0, 1)) / s]
    };
    let len = (x * x + y * y + z * z + w * w).sqrt();
    if len < MIN_SCALE {
        return [0.0, 0.0, 0.0, 1.0];
    }
    // q and -q are the same rotation; a fixed sign keeps neighbouring frames close in the packed form.
    let sign = if w < 0.0 { -1.0 } else { 1.0 };
    [x, y, z, w].map(|c| c / len * sign)
}

/// Row-major 3x3 rotation matrix from a quaternion (x, y, z, w), normalized first.
fn rotation_from_quaternion(q: [f32; 4]) -> [[f32; 3]; 3] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let [x, y, z, w] = if len < MIN_SCALE { [0.0, 0.0, 0.0, 1.0] } else { q.map(|c| c / len) };
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u32);

    impl Rng {
        fn next(&mut self, low: f32, high: f32) -> f32 {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            low + (self.0 >> 8) as f32 / (1u32 << 24) as f32 * (high - low)
        }
    }

    fn euler(rx: f32, ry: f32, rz: f32) -> [[f32; 3]; 3] {
        let (sx, cx, sy, cy, sz, cz) = (rx.sin(), rx.cos(), ry.sin(), ry.cos(), rz.sin(), rz.cos());
        // Rz * Ry * Rx
        [
            [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
            [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
            [-sy, cy * sx, cy * cx],
        ]
    }

    fn build(r: &[[f32; 3]; 3], s: [f32; 3], t: [f32; 3]) -> [f32; 12] {
        let mut m = [0.0; 12];
        for row in 0..3 {
            for col in 0..3 {
                m[row * 4 + col] = r[row][col] * s[col];
            }
            m[row * 4 + 3] = t[row];
        }
        m
    }

    #[test]
    fn random_transforms_come_back_close() {
        let mut rng = Rng(7);
        for _ in 0..500 {
            let pi = std::f32::consts::PI;
            let r = euler(rng.next(-pi, pi), rng.next(-pi, pi), rng.next(-pi, pi));
            let s = [rng.next(0.1, 3.0), rng.next(0.1, 3.0), rng.next(0.1, 3.0)];
            let t = [rng.next(-500.0, 500.0), rng.next(-500.0, 500.0), rng.next(-500.0, 500.0)];
            let m = build(&r, s, t);
            let back = Joint::from_matrix(&m).to_matrix();
            for i in 0..12 {
                let tolerance = if i % 4 == 3 { 1.0 / 16.0 } else { 0.001 };
                assert!((m[i] - back[i]).abs() <= tolerance, "entry {i}: {} vs {}", m[i], back[i]);
            }
            let joint = Joint::from_matrix(&m);
            for axis in 0..3 {
                assert!((f32::from(joint.s[axis]) / 4096.0 - s[axis]).abs() <= 1.0 / 2048.0);
            }
        }
    }

    #[test]
    fn identity_is_exact_enough() {
        let m = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, -2.0, 0.0, 0.0, 1.0, 0.25];
        assert_eq!(Joint::from_matrix(&m).to_matrix(), m);
    }

    #[test]
    fn a_pose_between_two_is_between_them() {
        let zero = [0.0; 3];
        let (a, b) = (build(&euler(0.0, 0.2, 0.0), [1.0; 3], zero), build(&euler(0.0, 1.0, 0.0), [2.0; 3], [8.0, 0.0, -4.0]));
        let want = build(&euler(0.0, 0.6, 0.0), [1.5; 3], [4.0, 0.0, -2.0]);
        let joint = Joint::from_matrix(&a).towards(&Joint::from_matrix(&b), 0.5).to_matrix();
        let matrix = matrix_between(&a, &b, 0.5).unwrap();
        for i in 0..12 {
            assert!((joint[i] - want[i]).abs() < 0.07 && (matrix[i] - want[i]).abs() < 0.001, "entry {i}");
        }
    }

    #[test]
    fn poses_turned_too_far_apart_are_not_mixed() {
        let (a, b) = (build(&euler(0.0, 0.0, 0.0), [1.0; 3], [0.0; 3]), build(&euler(0.0, 3.0, 0.0), [1.0; 3], [8.0, 0.0, 0.0]));
        assert_eq!(matrix_between(&a, &b, 0.5), None);
        let (a, b) = (Joint::from_matrix(&a), Joint::from_matrix(&b));
        assert_eq!((a.towards(&b, 0.4), a.towards(&b, 0.6)), (a, b));
    }

    #[test]
    fn zero_scale_joint_survives() {
        let m = [0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, -4.5, 0.0, 0.0, 0.0, 10.0];
        let joint = Joint::from_matrix(&m);
        assert_eq!(joint.s, [0, 0, 0]);
        assert_eq!(joint.q, [0, 0, 0, 32767]);
        assert_eq!(joint.to_matrix(), m);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let m = [100.0, 0.0, 0.0, 1.0e6, 0.0, 1.0, 0.0, -1.0e6, 0.0, 0.0, 1.0, 0.0];
        let joint = Joint::from_matrix(&m);
        assert_eq!(joint.s[0], 65535);
        assert_eq!(joint.t[0], 32767);
        assert_eq!(joint.t[1], -32768);
    }
}
