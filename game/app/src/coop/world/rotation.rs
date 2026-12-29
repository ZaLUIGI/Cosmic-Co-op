//! An enemy's turn as it goes over the wire: a unit quaternion (x, y, z, w) in four bytes, the way the game's base matrices hold it as a
//! 3 by 3 block.

pub type Quaternion = [f32; 4];
pub type Matrix3 = [[f32; 3]; 3];

pub const NONE: Quaternion = [0.0, 0.0, 0.0, 1.0];
const SMALLEST_THREE_SCALE: f32 = std::f32::consts::FRAC_1_SQRT_2;
const TEN_BITS: f32 = 1023.0;

/// The turn a matrix makes, its columns taken as unit length so a scaled model gives the same turn.
pub fn from_matrix(mut m: Matrix3) -> Quaternion {
    for j in 0..3 {
        let length = (m[0][j] * m[0][j] + m[1][j] * m[1][j] + m[2][j] * m[2][j]).sqrt();
        if length > 1e-6 {
            (0..3).for_each(|i| m[i][j] /= length);
        }
    }
    let trace = m[0][0] + m[1][1] + m[2][2];
    let mut q = if trace > 0.0 {
        let k = (trace + 1.0).sqrt() * 2.0;
        [(m[2][1] - m[1][2]) / k, (m[0][2] - m[2][0]) / k, (m[1][0] - m[0][1]) / k, k / 4.0]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let k = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [k / 4.0, (m[0][1] + m[1][0]) / k, (m[0][2] + m[2][0]) / k, (m[2][1] - m[1][2]) / k]
    } else if m[1][1] > m[2][2] {
        let k = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [(m[0][1] + m[1][0]) / k, k / 4.0, (m[1][2] + m[2][1]) / k, (m[0][2] - m[2][0]) / k]
    } else {
        let k = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [(m[0][2] + m[2][0]) / k, (m[1][2] + m[2][1]) / k, k / 4.0, (m[1][0] - m[0][1]) / k]
    };
    let length = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if length > 1e-6 {
        q.iter_mut().for_each(|v| *v /= length);
    }
    q
}

pub fn to_matrix(q: Quaternion) -> Matrix3 {
    let [x, y, z, w] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// The largest part's index in the top two bits, then the three others in ten bits each: the largest follows from them.
pub fn pack(q: Quaternion) -> u32 {
    let big = (1..4).fold(0, |big, i| if q[i].abs() > q[big].abs() { i } else { big });
    let sign = if q[big] < 0.0 { -1.0 } else { 1.0 };
    let mut packed = (big as u32) << 30;
    for (j, part) in (0..4).filter(|&i| i != big).enumerate() {
        let v = (q[part] * sign / SMALLEST_THREE_SCALE).clamp(-1.0, 1.0);
        packed |= (((v + 1.0) / 2.0 * TEN_BITS).round() as u32) << (20 - j * 10);
    }
    packed
}

pub fn unpack(packed: u32) -> Quaternion {
    let big = (packed >> 30) as usize;
    let mut q = NONE;
    let mut sum = 0.0;
    for (j, part) in (0..4).filter(|&i| i != big).enumerate() {
        let v = ((packed >> (20 - j * 10) & 0x3FF) as f32 / TEN_BITS * 2.0 - 1.0) * SMALLEST_THREE_SCALE;
        q[part] = v;
        sum += v * v;
    }
    q[big] = (1.0 - sum).max(0.0).sqrt();
    q
}

/// The turn between two, a straight blend of the closer way round, made unit length again. `f` is 0 for `a` and 1 for `b`.
pub fn blend(a: Quaternion, b: Quaternion, f: f32) -> Quaternion {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let mut q = [0.0; 4];
    for i in 0..4 {
        q[i] = a[i] * (1.0 - f) + b[i] * sign * f;
    }
    let length = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if length > 1e-6 {
        q.iter_mut().for_each(|v| *v /= length);
    }
    q
}

/// How alike two turns are: 1 for the same, whichever way round each is written.
pub fn likeness(a: Quaternion, b: Quaternion) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>().abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about_equal(a: Quaternion, b: Quaternion) -> bool {
        likeness(a, b) > 0.999
    }

    fn turn(axis: [f32; 3], angle: f32) -> Quaternion {
        let (s, c) = (angle / 2.0).sin_cos();
        [axis[0] * s, axis[1] * s, axis[2] * s, c]
    }

    #[test]
    fn a_turn_comes_back_from_its_four_bytes() {
        for q in [NONE, turn([0.0, 1.0, 0.0], 2.0), turn([1.0, 0.0, 0.0], -2.5), turn([0.0, 0.0, 1.0], 3.0), [0.5, 0.5, 0.5, 0.5], [-0.5, 0.5, -0.5, 0.5]] {
            assert!(about_equal(unpack(pack(q)), q), "{q:?}");
        }
    }

    #[test]
    fn a_turn_comes_back_from_its_matrix() {
        for q in [NONE, turn([0.0, 1.0, 0.0], 2.0), turn([1.0, 0.0, 0.0], 3.0), turn([0.0, 0.0, 1.0], 3.0), turn([0.6, 0.0, 0.8], 1.0)] {
            assert!(about_equal(from_matrix(to_matrix(q)), q), "{q:?}");
        }
    }

    #[test]
    fn a_scaled_matrix_gives_the_same_turn() {
        let q = turn([0.0, 1.0, 0.0], 1.2);
        let mut m = to_matrix(q);
        m.iter_mut().for_each(|row| row.iter_mut().for_each(|v| *v *= 2.5));
        assert!(about_equal(from_matrix(m), q));
    }

    #[test]
    fn the_blend_halfway_between_two_turns_is_the_turn_between() {
        let (a, b) = (turn([0.0, 1.0, 0.0], 0.0), turn([0.0, 1.0, 0.0], 1.0));
        assert!(about_equal(blend(a, b, 0.5), turn([0.0, 1.0, 0.0], 0.5)));
        assert_eq!(blend(a, b, 0.0), a);
        let flipped = b.map(|v| -v);
        assert!(about_equal(blend(a, flipped, 1.0), b), "the same turn written the other way is not a long way round");
    }
}
