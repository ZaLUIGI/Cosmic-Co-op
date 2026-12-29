//! Models that show no one are hidden the way the game hides a model: not entered into its draw
//! list and not animated, so they cost nothing. The other players' models follow Mario, so the
//! game would never leave them out by itself.

use sb4_runtime::Cpu;

use super::matrix::Mtx;
use super::puppet::call;

unsafe extern "Rust" {
    /// `MR::showModel(actor)` and `MR::hideModel(actor)`.
    safe fn fn_800342c0(c: &mut Cpu);
    safe fn fn_80034350(c: &mut Cpu);
}

/// How far over a figure's feet its head is, at Mario's size.
const HEIGHT: f32 = 150.0;
/// How much more than half its height around its middle a figure reaches.
const REACH: f32 = 250.0;

/// Shows or hides each actor, as asked.
pub fn apply(c: &mut Cpu, changes: &[(u32, bool)]) {
    for &(actor, show) in changes {
        call(c, if show { fn_800342c0 } else { fn_80034350 }, &[actor]);
    }
}

/// Whether a figure standing at `base` is not wholly behind the camera whose view matrix is `view`: its middle against the eye's plane.
pub fn in_front(view: &Mtx, base: &Mtx) -> bool {
    let up = [base[1], base[5], base[9]];
    let middle: [f32; 3] = std::array::from_fn(|i| base[i * 4 + 3] + up[i] * HEIGHT / 2.0);
    let radius = up.iter().map(|v| v * v).sum::<f32>().sqrt() * HEIGHT / 2.0 + REACH;
    let depth = (0..3).map(|i| view[8 + i] * middle[i]).sum::<f32>() + view[11];
    depth < radius
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: Mtx = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

    fn at(x: f32, y: f32, z: f32) -> Mtx {
        let mut m = IDENTITY;
        (m[3], m[7], m[11]) = (x, y, z);
        m
    }

    #[test]
    fn a_figure_in_front_of_the_camera_is_seen() {
        assert!(in_front(&IDENTITY, &at(0.0, 0.0, -500.0)));
        assert!(in_front(&IDENTITY, &at(0.0, 0.0, 100.0)));
    }

    #[test]
    fn a_figure_far_behind_the_camera_is_not() {
        assert!(!in_front(&IDENTITY, &at(0.0, 0.0, 2000.0)));
    }
}
