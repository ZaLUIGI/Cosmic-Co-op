//! Filter the *base* camera in immersive view. Head motion is applied after
//! filtering, so it always reaches both the eyes and the pointer immediately.
type Vector = [f32; 3];

fn dot(a: Vector, b: Vector) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn unit(v: Vector) -> Option<Vector> {
    let len = dot(v, v).sqrt();
    (len.is_finite() && len > 1e-5).then(|| v.map(|x| x / len))
}
fn mix(a: Vector, b: Vector, t: f32) -> Vector {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

#[derive(Clone, Copy)]
pub struct Base {
    pub eye: Vector,
    pub forward: Vector,
    pub up: Vector,
}

impl Base {
    pub fn follow(inverse: [f32; 12], last: Option<Self>, amount: f32) -> Option<Self> {
        if !inverse.iter().all(|v| v.is_finite()) || !amount.is_finite() {
            return None;
        }
        let eye = [inverse[3], inverse[7], inverse[11]];
        let forward = unit([-inverse[2], -inverse[6], -inverse[10]])?;
        let up = unit([inverse[1], inverse[5], inverse[9]])?;
        let orthogonal = |f: Vector, u: Vector| {
            let p = dot(f, u);
            unit(std::array::from_fn(|k| u[k] - p * f[k]))
        };
        let current = Self { eye, forward, up: orthogonal(forward, up)? };
        let Some(last) = last else { return Some(current) };
        let change = std::array::from_fn(|i| eye[i] - last.eye[i]);
        // Do not drift across a scene cut or interpolate through an antipode.
        if dot(change, change) > 600.0 * 600.0 || amount >= 1.0 {
            return Some(current);
        }
        let follow = amount.clamp(0.0, 1.0);
        let forward = unit(mix(last.forward, forward, follow)).unwrap_or(forward);
        let up = orthogonal(forward, mix(last.up, up, follow)).or_else(|| orthogonal(forward, up))?;
        // Zero locks automatic rotation but still follows the player in space.
        Some(Self { eye: mix(last.eye, eye, 0.16 + 0.84 * follow), forward, up })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: [f32; 12] = [1.,0.,0.,0., 0.,1.,0.,0., 0.,0.,1.,0.];
    const TURN: [f32; 12] = [0.,0.,1.,10., 0.,1.,0.,0., -1.,0.,0.,0.];

    #[test]
    fn auto_turn_can_be_locked_smoothed_or_unfiltered() {
        let first = Base::follow(START, None, 1.).unwrap();
        let locked = Base::follow(TURN, Some(first), 0.).unwrap();
        assert_eq!(locked.forward, first.forward);
        assert!(locked.eye[0] > 0.0 && locked.eye[0] < 10.);
        let half = Base::follow(TURN, Some(first), 0.5).unwrap();
        assert!(half.forward[0] < -0.7 && half.forward[2] < -0.7);
        assert!(dot(half.forward, half.up).abs() < 1e-5);
        let raw = Base::follow(TURN, Some(first), 1.).unwrap();
        assert_eq!(raw.forward, [-1., 0., 0.]);
        assert_eq!(raw.eye[0], 10.);
    }

    #[test]
    fn discontinuities_and_invalid_poses_are_never_interpolated() {
        let old = Base::follow(START, None, 1.);
        let mut cut = TURN;
        cut[3] = 900.;
        assert_eq!(Base::follow(cut, old, 0.).unwrap().eye[0], 900.);
        assert!(Base::follow([0.; 12], old, 0.4).is_none());
        assert!(Base::follow([f32::NAN; 12], old, 0.4).is_none());
    }
}
