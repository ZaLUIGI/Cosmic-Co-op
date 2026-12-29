//! The World Map: each other player's head over the galaxy they are in, two side by side when they share one.

use std::sync::atomic::{AtomicBool, Ordering};

use sb4_render::coop_panel::{self, MapHead};
use sb4_runtime::Cpu;
use sb4_settings::Portrait;

use super::puppet::call;
use super::COOP;

unsafe extern "Rust" {
    /// `MR::calcScreenPosition(TVec2f*, const TVec3f&)`: whether the point is in front of the camera.
    safe fn fn_8001c600(c: &mut Cpu);
    /// `MR::getScreenWidth()` and `MR::getScreenHeight()`.
    safe fn fn_80058560(c: &mut Cpu);
    safe fn fn_8001c5f0(c: &mut Cpu);
}

const WORLD_MAP: &str = "WorldMap";
/// How far two heads over one galaxy are apart, across the picture's width of 2.
const SIDE_BY_SIDE: f32 = 0.07;
/// What a projection puts on the stack: the point (three floats), then where it falls on the screen (two).
const SCRATCH: u32 = 48;
const POINT: u32 = 8;
const SCREEN: u32 = POINT + 12;

/// Heads are on show.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// The game's frame, while Mario updates.
pub(super) fn frame(c: &mut Cpu, stage: &str) {
    if !stage.starts_with(WORLD_MAP) {
        clear();
        return;
    }
    coop_panel::want_points(stage);
    let Some(places) = coop_panel::points(stage) else { return };
    let others = others();
    let mut over = Vec::new();
    let (width, height) = (call(c, fn_80058560, &[]) as f32, call(c, fn_8001c5f0, &[]) as f32);
    for (galaxy, face) in others {
        let Some(spot) = places.get(&galaxy) else { continue };
        if let Some(at) = on_screen(c, spot, width, height) {
            over.push(Over { key: spot.map(f32::to_bits), at, face });
        }
    }
    coop_panel::set_heads(spread(over));
    SHOWN.store(true, Ordering::Relaxed);
}

/// The heads go: the session is over, or this is not the map.
pub(super) fn clear() {
    if SHOWN.swap(false, Ordering::Relaxed) {
        coop_panel::set_heads(Vec::new());
    }
}

/// Where each other player is, and who they play as.
fn others() -> Vec<(String, Portrait)> {
    let guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_ref() else { return Vec::new() };
    let mut ids: Vec<_> = coop.infos.keys().copied().filter(|id| coop.names.contains_key(id)).collect();
    ids.sort();
    ids.iter().map(|id| (coop.infos[id].stage.clone(), super::place::face(&coop.infos[id]))).collect()
}

/// Where `point` is on the picture (-1 to 1 across and down), if it is in front of the camera.
fn on_screen(c: &mut Cpu, point: &[f32; 3], width: f32, height: f32) -> Option<[f32; 2]> {
    c.r[1] -= SCRATCH;
    let (at, screen) = (c.r[1] + POINT, c.r[1] + SCREEN);
    for (i, v) in point.iter().enumerate() {
        c.mem.wf32(at + 4 * i as u32, *v);
    }
    let in_front = call(c, fn_8001c600, &[screen, at]) & 0xFF != 0;
    let on = [c.mem.rf32(screen) / width * 2.0 - 1.0, c.mem.rf32(screen + 4) / height * 2.0 - 1.0];
    c.r[1] += SCRATCH;
    (in_front && on.iter().all(|v| v.is_finite())).then_some(on)
}

/// A head over a galaxy: the galaxy's place tells which galaxy.
struct Over {
    key: [u32; 3],
    at: [f32; 2],
    face: Portrait,
}

/// Heads over the same galaxy go side by side, in the order they come.
fn spread(over: Vec<Over>) -> Vec<MapHead> {
    let mut seen: Vec<[u32; 3]> = Vec::new();
    over.into_iter()
        .map(|head| {
            let before = seen.iter().filter(|key| **key == head.key).count();
            seen.push(head.key);
            MapHead { at: [head.at[0] + SIDE_BY_SIDE * before as f32, head.at[1]], face: head.face }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use sb4_settings::Character;

    use super::*;

    fn over(key: u32, x: f32) -> Over {
        Over { key: [key, 0, 0], at: [x, 0.25], face: Character::Peach.into() }
    }

    #[test]
    fn heads_over_one_galaxy_stand_side_by_side_and_others_stay_put() {
        let heads = spread(vec![over(1, 0.5), over(2, -0.5), over(1, 0.5), over(1, 0.5)]);
        let across: Vec<f32> = heads.iter().map(|head| head.at[0]).collect();
        assert_eq!(across, [0.5, -0.5, 0.5 + SIDE_BY_SIDE, 0.5 + 2.0 * SIDE_BY_SIDE]);
        assert!(heads.iter().all(|head| head.at[1] == 0.25 && head.face == Character::Peach.into()));
    }
}
