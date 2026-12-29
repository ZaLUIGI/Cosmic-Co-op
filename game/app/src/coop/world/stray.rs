//! Silver Stars: each one rescued (its bubble broken) is rescued for everyone, and the last makes the star.

use std::collections::BTreeSet;

use sb4_runtime::Cpu;

use super::events::WorldEvent;
use super::{send, with};
use crate::coop::active;
use crate::coop::puppet::call;

unsafe extern "Rust" {
    /// `StrayTico::startGlad`: the star is rescued and follows the player.
    safe fn orig_fn_8035fae0(c: &mut Cpu);
    safe fn fn_8035fae0(c: &mut Cpu);
    /// `Nigero`'s taking of what its sensor touched `(this, its sensor, the other)`: true when it took it.
    safe fn orig_fn_801d1520(c: &mut Cpu);
    /// `Nigero`'s dropping of what it holds: thrown, told it was dropped, let go.
    safe fn fn_801d1c20(c: &mut Cpu);
}

/// `Nigero`: the sensor of what it holds, and a sensor's actor.
const NIGERO_HELD: u32 = 0xB0;
const SENSOR_HOST: u32 = 0x24;
/// The most Nigeros a scene keeps track of.
const MOST_CARRIERS: usize = 64;

/// Notes a Silver Star as rescued, and says whether it is news: not one already known, nor in no stage.
fn note(rescued: &mut BTreeSet<u32>, id: u32) -> bool {
    rescued.insert(id)
}

#[unsafe(no_mangle)]
pub fn hle_world_nigero_take(c: &mut Cpu) {
    let nigero = c.r[3];
    orig_fn_801d1520(c);
    if c.r[3] != 0 {
        with(|w| {
            if !w.carriers.contains(&nigero) && w.carriers.len() < MOST_CARRIERS {
                w.carriers.push(nigero);
            }
        });
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_stray_rescued(c: &mut Cpu) {
    if active() && !super::applying() {
        let star = c.r[3];
        let news = with(|w| {
            let id = w.placed.actors.get(&star)?.id;
            (w.stage != 0 && note(&mut w.rescued, id)).then_some(id)
        });
        if let Some(id) = news {
            send(WorldEvent::Stray { id });
        }
    }
    orig_fn_8035fae0(c);
}

/// A Silver Star another player rescued is rescued here too.
pub(super) fn apply(c: &mut Cpu, id: u32) {
    let star = with(|w| {
        let star = w.placed.actor(id)?;
        note(&mut w.rescued, id).then_some(star)
    });
    if let Some(star) = star {
        let_go(c, star);
        call(c, fn_8035fae0, &[star]);
    }
}

/// A Nigero here that still holds the star drops it first, as a hit makes it do: it would go on moving the star along with it.
fn let_go(c: &mut Cpu, star: u32) {
    let carriers = with(|w| w.carriers.clone());
    for nigero in carriers {
        let held = c.mem.r32(nigero + NIGERO_HELD);
        if held != 0 && c.mem.r32(held + SENSOR_HOST) == star {
            call(c, fn_801d1c20, &[nigero]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_is_news_once() {
        let mut rescued = BTreeSet::new();
        assert!(note(&mut rescued, 5));
        assert!(!note(&mut rescued, 5));
        assert!(note(&mut rescued, 6));
    }
}
