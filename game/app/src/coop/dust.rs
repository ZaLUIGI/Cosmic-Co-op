//! The other players' dust and sparkles, and the burst of a popped bubble: soft puffs where they land or run, golden sparkles when they
//! spin or ground-pound. They are simulated here, and drawn by `dust_draw.rs`.

use std::sync::Mutex;

use super::bump::V3;
use super::matrix::Mtx;

/// Most particles alive at once.
const MOST: usize = 400;
const GLOW_FRAMES: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Puff,
    Sparkle,
    Glow,
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: V3,
    vel: V3,
    up: V3,
    size: f32,
    grow: f32,
    life: u32,
    max_life: u32,
    kind: Kind,
    rgb: [u8; 3],
}

struct Dust {
    particles: Vec<Particle>,
    rng: u32,
}

static DUST: Mutex<Dust> = Mutex::new(Dust { particles: Vec::new(), rng: 0x2545_F491 });

impl Dust {
    /// 0 up to but not 1.
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng & 0xFF_FFFF) as f32 / 16_777_216.0
    }

    /// A direction at random across the ground (at right angles to `up`).
    fn across(&mut self, up: V3) -> V3 {
        let (a, b) = across_axes(up);
        let angle = self.random() * std::f32::consts::TAU;
        a * angle.cos() + b * angle.sin()
    }

    fn add(&mut self, p: Particle) {
        if self.particles.len() < MOST {
            self.particles.push(p);
        }
    }
}

/// Two directions at right angles to `up` and to each other.
fn across_axes(up: V3) -> (V3, V3) {
    let helper = if up.y.abs() < 0.9 { V3::Y } else { V3 { x: 1.0, y: 0.0, z: 0.0 } };
    let a = (helper - up * helper.dot(up)).norm_or(V3::ZERO);
    let b = V3 { x: up.y * a.z - up.z * a.y, y: up.z * a.x - up.x * a.z, z: up.x * a.y - up.y * a.x };
    (a, b)
}

/// Soft dust at `at`: `n` puffs that spread at about `speed`, `size` big.
pub(super) fn puffs(at: V3, up: V3, n: usize, speed: f32, size: f32) {
    let mut dust = DUST.lock().unwrap();
    for _ in 0..n {
        let pos = at + up * (6.0 + dust.random() * 8.0);
        let vel = dust.across(up) * (speed * (0.6 + dust.random() * 0.8)) + up * (0.4 + dust.random() * 0.8);
        let big = size * (0.7 + dust.random() * 0.6);
        let max_life = 26 + (dust.random() * 14.0) as u32;
        let grey = (205.0 + dust.random() * 35.0) as u8;
        let rgb = [grey, grey - 8, grey - 24];
        dust.add(Particle { pos, vel, up, size: big, grow: size * 0.025, life: max_life, max_life, kind: Kind::Puff, rgb });
    }
}

/// `n` golden sparkles round `at`, up to `height` over it.
pub(super) fn sparkles(at: V3, up: V3, n: usize, height: f32) {
    let mut dust = DUST.lock().unwrap();
    for _ in 0..n {
        let pos = at + up * (height * (0.3 + dust.random() * 0.5)) + dust.across(up) * (20.0 + dust.random() * 30.0);
        let vel = dust.across(up) * (2.0 + dust.random() * 3.0) + up * (dust.random() * 2.0 - 0.5);
        let max_life = 22 + (dust.random() * 14.0) as u32;
        let rgb = [255, (200.0 + dust.random() * 40.0) as u8, (60.0 + dust.random() * 60.0) as u8];
        let size = 9.0 + dust.random() * 8.0;
        dust.add(Particle { pos, vel, up, size, grow: -0.15, life: max_life, max_life, kind: Kind::Sparkle, rgb });
    }
}

/// The light on a flying Yoshi's hand, for each frame anew: white with red round it.
pub(super) fn glow(at: V3) {
    let mut dust = DUST.lock().unwrap();
    for (size, rgb) in [(30.0, [255, 70, 90]), (16.0, [255, 255, 255])] {
        dust.add(Particle { pos: at, vel: V3::ZERO, up: V3::Y, size, grow: -2.0, life: GLOW_FRAMES, max_life: GLOW_FRAMES, kind: Kind::Glow, rgb });
    }
}

/// A popped bubble: a ring of sparkles and soft puffs where it was.
pub(super) fn burst(at: V3, up: V3) {
    const COUNT: u32 = 24;
    let mut dust = DUST.lock().unwrap();
    let (a, b) = across_axes(up);
    for i in 0..COUNT {
        let angle = std::f32::consts::TAU * (i as f32 + dust.random() * 0.5) / COUNT as f32;
        let out = a * angle.cos() + b * angle.sin();
        let sparkle = i % 3 != 0;
        let max_life = 24 + (dust.random() * 14.0) as u32;
        let (size, grow, rgb) = if sparkle { (12.0 + dust.random() * 8.0, -0.2, [200, 240, 255]) } else { (26.0, 0.5, [220, 240, 255]) };
        let vel = out * (3.5 + dust.random() * 2.5) + up * (dust.random() * 2.0 - 0.5);
        let kind = if sparkle { Kind::Sparkle } else { Kind::Puff };
        dust.add(Particle { pos: at + out * 60.0, vel, up, size, grow, life: max_life, max_life, kind, rgb });
    }
}

/// One frame on: puffs spread, slow and rise a little; sparkles burst and slow.
pub(super) fn step() {
    let mut dust = DUST.lock().unwrap();
    for p in &mut dust.particles {
        p.pos = p.pos + p.vel;
        p.vel = match p.kind {
            Kind::Puff => p.vel * 0.90 + p.up * 0.06,
            Kind::Sparkle | Kind::Glow => p.vel * 0.88,
        };
        p.size += p.grow;
        p.life -= 1;
    }
    dust.particles.retain(|p| p.life > 0);
}

pub(super) fn clear() {
    DUST.lock().unwrap().particles.clear();
}

/// A particle as a quad that faces the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sprite {
    /// In the world, from the top left round.
    pub corners: [V3; 4],
    /// How far in front of the camera its middle is.
    pub depth: f32,
    pub rgba: [u8; 4],
    pub kind: Kind,
}

pub(super) fn any() -> bool {
    !DUST.lock().unwrap().particles.is_empty()
}

/// Every particle as a quad, for the camera whose view matrix this is.
pub(super) fn sprites(view: &Mtx) -> Vec<Sprite> {
    let dust = DUST.lock().unwrap();
    dust.particles.iter().map(|p| sprite_of(p, view)).collect()
}

fn sprite_of(p: &Particle, view: &Mtx) -> Sprite {
    let axis = |row: usize| V3 { x: view[row * 4], y: view[row * 4 + 1], z: view[row * 4 + 2] };
    let (right, above) = (axis(0) * p.size.max(1.0), axis(1) * p.size.max(1.0));
    let age = (p.max_life - p.life) as f32;
    // In fast, out slowly.
    let fade = (age / 3.0 + 0.2).min(p.life as f32 / 10.0).min(1.0);
    let alpha = match p.kind {
        Kind::Puff => fade * 150.0,
        Kind::Sparkle => fade * 255.0,
        Kind::Glow => 255.0 * p.life as f32 / p.max_life as f32,
    };
    Sprite {
        corners: [p.pos - right + above, p.pos + right + above, p.pos + right - above, p.pos - right - above],
        depth: -(axis(2).dot(p.pos) + view[11]),
        rgba: [p.rgb[0], p.rgb[1], p.rgb[2], alpha.clamp(0.0, 255.0) as u8],
        kind: p.kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dust is shared: one test at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn count() -> usize {
        DUST.lock().unwrap().particles.len()
    }

    #[test]
    fn a_burst_is_a_ring_of_twenty_four_that_is_gone_in_under_forty_frames() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        clear();
        burst(V3::ZERO, V3::Y);
        assert_eq!(count(), 24);
        for _ in 0..40 {
            step();
        }
        assert_eq!(count(), 0);
    }

    #[test]
    fn puffs_rise_and_spread_and_never_pass_the_limit() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        clear();
        puffs(V3::ZERO, V3::Y, 1000, 3.0, 20.0);
        assert_eq!(count(), MOST);
        clear();
        puffs(V3::ZERO, V3::Y, 1, 3.0, 20.0);
        let before = DUST.lock().unwrap().particles[0];
        step();
        let after = DUST.lock().unwrap().particles[0];
        assert!(after.pos.y > before.pos.y && after.size > before.size);
        clear();
    }

    #[test]
    fn across_the_ground_is_at_right_angles_to_up() {
        let up = V3 { x: 0.0, y: 0.6, z: 0.8 };
        let (a, b) = across_axes(up);
        assert!(a.dot(up).abs() < 1e-5 && b.dot(up).abs() < 1e-5 && a.dot(b).abs() < 1e-5);
        assert!((a.len() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_sprite_faces_the_camera_and_fades_in_and_out() {
        let view: Mtx = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -100.0];
        let mut p = Particle {
            pos: V3 { x: 1.0, y: 2.0, z: 3.0 },
            vel: V3::ZERO,
            up: V3::Y,
            size: 10.0,
            grow: 0.0,
            life: 20,
            max_life: 20,
            kind: Kind::Sparkle,
            rgb: [255, 200, 60],
        };
        let new = sprite_of(&p, &view);
        assert_eq!((new.corners[0].x, new.corners[0].y, new.corners[0].z), (-9.0, 12.0, 3.0));
        assert_eq!(new.depth, 97.0);
        assert!(new.rgba[3] < 80, "just born: faint");
        p.life = 10;
        assert_eq!(sprite_of(&p, &view).rgba[3], 255);
        p.life = 2;
        assert!(sprite_of(&p, &view).rgba[3] < 80, "nearly gone");
    }
}
