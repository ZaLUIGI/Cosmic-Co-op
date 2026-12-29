//! Turns: the 3x3 part of the game's 3x4 matrices.

use crate::coop::matrix::{self, Mtx};

pub const NONE: Mtx = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

pub fn length(v: [f32; 3]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

pub fn between(from: [f32; 3], to: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| to[i] - from[i])
}

/// Where a matrix puts its origin.
pub fn place(m: &Mtx) -> [f32; 3] {
    [m[3], m[7], m[11]]
}

/// One of its three axes.
pub fn axis(m: &Mtx, i: usize) -> [f32; 3] {
    [m[i], m[4 + i], m[8 + i]]
}

/// `v` turned and sized as `m` does, not moved.
pub fn applied(m: &Mtx, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| (0..3).map(|i| m[row * 4 + i] * v[i]).sum())
}

/// The place of `m` with the turn and size of `turn`.
pub fn at_place(m: &Mtx, turn: &Mtx) -> Mtx {
    let mut out = *turn;
    (0..3).for_each(|row| out[row * 4 + 3] = m[row * 4 + 3]);
    out
}

/// The turn of a matrix alone: its size and place taken out.
pub fn of(m: &Mtx) -> Mtx {
    let mut out = NONE;
    for i in 0..3 {
        let size = length(axis(m, i));
        if size > 1e-6 {
            (0..3).for_each(|row| out[row * 4 + i] = m[row * 4 + i] / size);
        }
    }
    out
}

/// The turn that undoes a turn.
pub fn back(m: &Mtx) -> Mtx {
    let mut out = NONE;
    for row in 0..3 {
        (0..3).for_each(|col| out[row * 4 + col] = m[col * 4 + row]);
    }
    out
}

/// The shortest turn that takes the direction `from` to `to`, by at most `most` radians.
pub fn towards(from: [f32; 3], to: [f32; 3], most: f32) -> Mtx {
    let (a, b) = (length(from), length(to));
    if a < 1e-5 || b < 1e-5 {
        return NONE;
    }
    let (a, b) = (from.map(|v| v / a), to.map(|v| v / b));
    let cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let sine = length(cross);
    if sine < 1e-6 {
        return NONE;
    }
    about(cross.map(|v| v / sine), sine.atan2(dot(a, b)).min(most))
}

/// A turn by `angle` radians about `axis`, which is one unit long.
pub fn about(axis: [f32; 3], angle: f32) -> Mtx {
    let (sin, cos) = angle.sin_cos();
    let [x, y, z] = axis;
    let rest = 1.0 - cos;
    [
        rest * x * x + cos, rest * x * y - sin * z, rest * x * z + sin * y, 0.0,
        rest * x * y + sin * z, rest * y * y + cos, rest * y * z - sin * x, 0.0,
        rest * x * z - sin * y, rest * y * z + sin * x, rest * z * z + cos, 0.0,
    ]
}

/// A share of a turn: all of it at 1, none at 0.
pub fn share(turn: &Mtx, share: f32) -> Mtx {
    if share >= 1.0 {
        return *turn;
    }
    let mut q = quaternion(turn);
    if q[3] < 0.0 {
        q = q.map(|v| -v);
    }
    let mut part = [q[0] * share, q[1] * share, q[2] * share, 1.0 - share + q[3] * share];
    let size = part.iter().map(|v| v * v).sum::<f32>().sqrt();
    part = part.map(|v| v / size);
    let [x, y, z, w] = part;
    [
        1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0,
        2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0,
        2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0,
    ]
}

fn quaternion(m: &Mtx) -> [f32; 4] {
    let at = |row: usize, col: usize| m[row * 4 + col];
    let trace = at(0, 0) + at(1, 1) + at(2, 2);
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        return [(at(2, 1) - at(1, 2)) / s, (at(0, 2) - at(2, 0)) / s, (at(1, 0) - at(0, 1)) / s, 0.25 * s];
    }
    // The largest of the three on the diagonal, and the two after it.
    let i = (0..3).max_by(|&a, &b| at(a, a).total_cmp(&at(b, b))).unwrap_or(0);
    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
    let s = (1.0 + at(i, i) - at(j, j) - at(k, k)).sqrt() * 2.0;
    let mut q = [0.0; 4];
    q[i] = 0.25 * s;
    q[j] = (at(i, j) + at(j, i)) / s;
    q[k] = (at(i, k) + at(k, i)) / s;
    q[3] = (at(k, j) - at(j, k)) / s;
    q
}

/// `m` made `size` times as large around the point `centre`.
pub fn grown(m: &Mtx, size: f32, centre: [f32; 3]) -> Mtx {
    let mut out = m.map(|v| v * size);
    (0..3).for_each(|row| out[row * 4 + 3] += centre[row] * (1.0 - size));
    out
}

/// Several, applied last to first.
pub fn chain(turns: &[&Mtx]) -> Mtx {
    turns.iter().fold(NONE, |all, turn| matrix::mul(&all, turn))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Mtx, b: &Mtx) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn a_turn_takes_one_direction_to_another_and_stops_at_its_limit() {
        let whole = towards([2.0, 0.0, 0.0], [0.0, 5.0, 0.0], 9.0);
        let to = applied(&whole, [1.0, 0.0, 0.0]);
        assert!(length(between(to, [0.0, 1.0, 0.0])) < 1e-5, "{to:?}");
        let short = applied(&towards([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.5), [1.0, 0.0, 0.0]);
        assert!((short[0] - 0.5f32.cos()).abs() < 1e-5 && (short[1] - 0.5f32.sin()).abs() < 1e-5);
    }

    #[test]
    fn a_share_of_a_turn_is_about_the_same_axis() {
        for angle in [0.8, 3.0] {
            let turn = about([0.0, 0.0, 1.0], angle);
            assert!(close(&share(&turn, 1.0), &turn) && close(&share(&turn, 0.0), &NONE));
            let half = share(&turn, 0.5);
            assert!(close(&chain(&[&half, &half]), &turn), "{angle}: {half:?}");
        }
    }

    #[test]
    fn a_turn_back_undoes_a_turn() {
        let turn = about([0.6, 0.0, 0.8], 1.1);
        assert!(close(&chain(&[&back(&turn), &turn]), &NONE));
        assert!(close(&of(&turn.map(|v| v * 3.0)), &turn));
    }
}
