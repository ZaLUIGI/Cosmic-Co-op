//! The vector maths of the free camera, in double precision.

pub type V = [f64; 3];

pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn mul(a: V, s: f64) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}

pub fn unit(a: V) -> V {
    let l = len(a);
    if l > 1e-9 { mul(a, 1.0 / l) } else { [0.0; 3] }
}

/// `v` turned by `angle` around the unit axis `k`.
pub fn rotate(v: V, k: V, angle: f64) -> V {
    let (s, c) = angle.sin_cos();
    add(add(mul(v, c), mul(cross(k, v), s)), mul(k, dot(k, v) * (1.0 - c)))
}

/// A direction split into its height above the plane of `up` (radians) and its unit part in that plane.
pub fn split(d: V, up: V) -> Option<(f64, V)> {
    let h = dot(d, up).clamp(-1.0, 1.0);
    let flat = unit(sub(d, mul(up, h)));
    (len(flat) > 0.5).then(|| (h.asin(), flat))
}

pub fn join(elevation: f64, flat: V, up: V) -> V {
    add(mul(flat, elevation.cos()), mul(up, elevation.sin()))
}

/// Some direction at right angles to `up`.
pub fn sideways(up: V) -> V {
    unit(cross(up, if up[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] }))
}
