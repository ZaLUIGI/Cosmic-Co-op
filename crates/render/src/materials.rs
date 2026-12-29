//! What the surfaces of a traced scene are made of beside their colour (see PLAN.md, "Path
//! tracing", and `sb4_hd::materials`): which of a draw's textures is its surface's colour, what
//! the HD pack says of that texture (its maps, how rough and how much of a metal it is), and
//! what the other pictures drawn on it say (a reflection's, a highlight's: it is glossy). And the
//! thread that reads the maps as the surfaces that use them come into a scene.
//!
//! The game's draws are not told materials: each is up to sixteen texture stages over eight
//! texture units. A surface's colour is taken to be the first texture a stage reads by one of
//! the vertices' own texture coordinates (not one made from the direction a surface faces, a
//! reflection's or a highlight's picture; not one a stage bends by another texture, whose maps
//! would not bend with it; not a picture of the screen; not numbers). Two such textures of
//! different surfaces on one draw (ground that turns from grass to rock) are a mix no one map
//! stands for: such a draw has the two's numbers, and no maps.

use sb4_hd::dds::{Format, Texture};
use sb4_hd::materials::{Material, flag};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

/// What a traced draw's material is told by: see the module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    /// The unit whose texture is the surface's colour and the texture coordinate it is read by
    /// (0-7 each), where the draw has one such texture with maps.
    pub base: Option<(u32, u32)>,
    /// [`flag::NORMAL`], [`flag::MATERIAL`] and [`flag::GLOWS`] of that texture.
    pub maps: u32,
    /// Of the whole surface, 0-255 each (see [`Material`]).
    pub roughness: u8,
    pub metallic: u8,
}

/// The roughness of a surface nothing is told of: neither dull nor shiny.
pub const PLAIN_ROUGHNESS: u8 = 178;
/// The most roughness of a surface the game draws a reflection's or a highlight's picture on, and
/// of one whose reflection is a metal's.
const GLOSSY_ROUGHNESS: u8 = 64;
const METAL_ROUGHNESS: u8 = 77;

/// See [`Told`]. `bp` and `xf` read the draw's pixel-side and transform registers, `units` is
/// what the pack says of the texture each unit shows (`None`: nothing, or the unit shows a
/// picture of the screen or reads its texture as numbers).
pub fn told(bp: &dyn Fn(u32) -> u32, xf: &dyn Fn(u32) -> u32, units: &[Option<Material>; 8]) -> Told {
    let stages = (bp(0) >> 10 & 15) + 1;
    let coordinates = xf(0x3F).min(8);
    // The surface textures the stages read, each once, in the stages' order: its unit, the
    // coordinate it is read by, and whether that reading may carry maps.
    // (No more than there are units: a draw's is worked out for every picture traced.)
    let (mut listed, mut count) = ([(0u32, 0u32, false); 8], 0);
    let (mut glossy, mut metal) = (false, false);
    for s in 0..stages {
        let order = bp(0x28 + s / 2) >> (12 * (s & 1)) & 0xFFF;
        let (map, coordinate) = (order & 7, order >> 3 & 7);
        // (Bit 6: the stage reads a texture at all.)
        let Some(material) = units[map as usize].filter(|_| order >> 6 & 1 != 0) else { continue };
        if material.flags & (flag::REFLECTION | flag::HIGHLIGHT) != 0 {
            glossy = true;
            metal |= material.flags & flag::METAL_REFLECTION != 0;
            continue;
        }
        if material.flags & flag::NUMBERS != 0 || listed[..count].iter().any(|(unit, ..)| *unit == map) {
            continue;
        }
        // Read by a coordinate of the vertices' own (kind 0, rows 5 to 12: see `transform` in
        // uber.wgsl), not bent by another texture.
        let info = xf(0x40 + coordinate);
        let own = coordinate < coordinates && info >> 4 & 7 == 0 && (5..=12).contains(&(info >> 7 & 31));
        let bent = bp(0x10 + s) & 0x17_FE00 != 0;
        listed[count] = (map, coordinate, own && !bent);
        count += 1;
    }
    let surfaces = &listed[..count];
    let mut out = Told { base: None, maps: 0, roughness: PLAIN_ROUGHNESS, metallic: 0 };
    match *surfaces {
        [] => {}
        [(unit, coordinate, mapped)] => {
            let m = units[unit as usize].unwrap_or_default();
            (out.roughness, out.metallic) = (m.roughness, m.metallic);
            let maps = m.flags & (flag::NORMAL | flag::MATERIAL);
            if mapped && maps != 0 {
                out.base = Some((unit, coordinate));
                out.maps = maps | m.flags & flag::GLOWS;
            }
        }
        _ => {
            // A mix: the numbers between its textures', and no maps.
            let of = |pick: fn(&Material) -> u8| surfaces.iter().filter_map(|(unit, ..)| units[*unit as usize]).map(|m| u32::from(pick(&m))).sum::<u32>() / surfaces.len() as u32;
            (out.roughness, out.metallic) = (of(|m| m.roughness) as u8, of(|m| m.metallic) as u8);
        }
    }
    if metal {
        (out.metallic, out.roughness) = (255, out.roughness.min(METAL_ROUGHNESS));
    } else if glossy {
        out.roughness = out.roughness.min(GLOSSY_ROUGHNESS);
    }
    out
}

/// [`crate::trace::Record::material`]'s second word, beside the slots of the maps: the sampler's
/// slot (low half), then the texture coordinate the maps are read by (bits 16-19), whether the
/// surface is told at all (bit 24), whether it has a normal map and a material map (bits 25 and
/// 26), whether the maps are laid mirrored across and down as the texture repeats (bits 27 and
/// 28), and whether some of its texels give light of their own (bit 29).
pub mod word {
    /// It has one texture its colour is from: the coordinate it is read by is in bits 16-19 and
    /// its unit in bits 20-22.
    pub const BASE: u32 = 1 << 23;
    pub const TOLD: u32 = 1 << 24;
    pub const NORMAL: u32 = 1 << 25;
    pub const MATERIAL: u32 = 1 << 26;
    pub const MIRRORED_ACROSS: u32 = 1 << 27;
    pub const MIRRORED_DOWN: u32 = 1 << 28;
    pub const GLOWS: u32 = 1 << 29;
}

/// A texture's maps as read from the pack.
pub struct Loaded {
    pub key: u64,
    pub normal: Option<Texture>,
    pub material: Option<Texture>,
    /// The bytes of the two, which [`MapLoader::taken`] is told of once they are dealt with.
    pub bytes: usize,
}

/// The most bytes of maps read and not yet taken: past it the loader waits. (A level's first
/// scene asks for hundreds at once, and a frame puts a few in place.)
const READ_AHEAD: usize = 48 << 20;

/// Reads the maps of the textures asked for, on a thread of its own.
pub struct MapLoader {
    requests: Sender<(u64, u32)>,
    finished: Receiver<Loaded>,
    /// The bytes read that the renderer has not said it has dealt with.
    waiting: Arc<AtomicUsize>,
}

impl MapLoader {
    /// Reads from the pack folder `pack`; a map larger than `max_side` a side is not taken.
    pub fn new(pack: PathBuf, max_side: u32) -> MapLoader {
        let (requests, queue) = channel::<(u64, u32)>();
        let (done, finished) = channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let ahead = waiting.clone();
        let spawned = std::thread::Builder::new().name("material-maps".into()).spawn(move || {
            while let Ok((key, flags)) = queue.recv() {
                // (Until the renderer has taken what was read, or is gone.)
                while ahead.load(Ordering::Relaxed) > READ_AHEAD {
                    if Arc::strong_count(&ahead) == 1 {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
                let read = |path: PathBuf, format: Format| {
                    let texture = std::fs::read(&path).ok().and_then(|bytes| sb4_hd::dds::read(&bytes));
                    let texture = texture.filter(|t| t.format == format && t.width.max(t.height) <= max_side && !t.levels.is_empty());
                    if texture.is_none() {
                        eprintln!("[hd] could not read {}", path.display());
                    }
                    texture
                };
                let normal = (flags & flag::NORMAL != 0).then(|| read(sb4_hd::materials::normal_file(&pack, key), Format::Bc5)).flatten();
                let material = (flags & flag::MATERIAL != 0).then(|| read(sb4_hd::materials::material_file(&pack, key), Format::Bc7)).flatten();
                let bytes: usize = [&normal, &material].into_iter().flatten().flat_map(|t| &t.levels).map(Vec::len).sum();
                ahead.fetch_add(bytes, Ordering::Relaxed);
                if done.send(Loaded { key, normal, material, bytes }).is_err() {
                    return;
                }
            }
        });
        if spawned.is_err() {
            eprintln!("[hd] could not start the thread that reads the materials' maps");
        }
        MapLoader { requests, finished, waiting }
    }

    /// The renderer has dealt with `loaded` (put it in place, or let it go): the loader may read
    /// as much more.
    pub fn taken(&self, loaded: &Loaded) {
        self.waiting.fetch_sub(loaded.bytes.min(self.waiting.load(Ordering::Relaxed)), Ordering::Relaxed);
    }

    /// Starts reading the maps of the texture `key` that `flags` says it has.
    pub fn request(&self, key: u64, flags: u32) {
        let _ = self.requests.send((key, flags));
    }

    /// The maps read since last asked.
    pub fn finished(&self) -> impl Iterator<Item = Loaded> + '_ {
        self.finished.try_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers of a draw with these stages (unit, coordinate, bent by another texture) and
    /// these coordinates (made from the vertices' own or not).
    fn registers(stages: &[(u32, u32, bool)], own: &[bool]) -> (impl Fn(u32) -> u32, impl Fn(u32) -> u32) {
        let mut bp = [0u32; 256];
        bp[0] = (stages.len() as u32 - 1) << 10;
        for (s, &(unit, coordinate, bent)) in stages.iter().enumerate() {
            bp[0x28 + s / 2] |= (unit | coordinate << 3 | 1 << 6) << (12 * (s & 1));
            bp[0x10 + s] = if bent { 1 << 9 } else { 0 };
        }
        let mut xf = [0u32; 0x58];
        xf[0x3F] = own.len() as u32;
        for (i, &own) in own.iter().enumerate() {
            // (Row 5 + i: texture coordinate i; row 1: the normal.)
            xf[0x40 + i] = if own { (5 + i as u32) << 7 } else { 1 << 7 };
        }
        (move |r: u32| bp[r as usize], move |r: u32| xf[r as usize])
    }

    fn of(flags: u32, roughness: u8, metallic: u8) -> Option<Material> {
        Some(Material { flags, roughness, metallic })
    }

    const ROCK: Option<Material> = Some(Material { flags: flag::NORMAL | flag::MATERIAL, roughness: 217, metallic: 0 });

    #[test]
    fn the_first_texture_read_by_the_vertices_own_coordinate_is_the_surface() {
        let (bp, xf) = registers(&[(0, 0, false)], &[true]);
        let mut units = [None; 8];
        units[0] = ROCK;
        assert_eq!(told(&bp, &xf, &units), Told { base: Some((0, 0)), maps: flag::NORMAL | flag::MATERIAL, roughness: 217, metallic: 0 });
        // A draw nothing is told of is a plain surface.
        assert_eq!(told(&bp, &xf, &[None; 8]), Told { base: None, maps: 0, roughness: PLAIN_ROUGHNESS, metallic: 0 });
        // A texture with numbers alone (no maps) gives them, and no maps.
        units[0] = of(0, 140, 0);
        assert_eq!(told(&bp, &xf, &units), Told { base: None, maps: 0, roughness: 140, metallic: 0 });
    }

    #[test]
    fn a_reflections_picture_makes_the_surface_glossy_and_a_metals_makes_it_a_metal() {
        // Stage 0 reads the reflection (by the normal), stage 1 the surface's colour.
        let (bp, xf) = registers(&[(1, 1, false), (0, 0, false)], &[true, false]);
        let mut units = [None; 8];
        units[0] = ROCK;
        units[1] = of(flag::REFLECTION, 178, 0);
        let glossy = told(&bp, &xf, &units);
        assert_eq!((glossy.base, glossy.roughness, glossy.metallic), (Some((0, 0)), GLOSSY_ROUGHNESS, 0));
        units[1] = of(flag::REFLECTION | flag::METAL_REFLECTION, 178, 0);
        let metal = told(&bp, &xf, &units);
        assert_eq!((metal.base, metal.roughness, metal.metallic), (Some((0, 0)), METAL_ROUGHNESS, 255));
        units[1] = of(flag::HIGHLIGHT, 178, 0);
        assert_eq!(told(&bp, &xf, &units).roughness, GLOSSY_ROUGHNESS);
        // A smooth surface stays as smooth as it is.
        units[0] = of(flag::MATERIAL, 30, 0);
        assert_eq!(told(&bp, &xf, &units).roughness, 30);
    }

    #[test]
    fn what_is_bent_made_from_the_normal_or_read_as_numbers_carries_no_maps() {
        let mut units = [None; 8];
        units[0] = ROCK;
        // Bent by another texture: its numbers, no maps.
        let (bp, xf) = registers(&[(0, 0, true)], &[true]);
        assert_eq!(told(&bp, &xf, &units), Told { base: None, maps: 0, roughness: 217, metallic: 0 });
        // Read by a coordinate made from the normal: the same.
        let (bp, xf) = registers(&[(0, 0, false)], &[false]);
        assert_eq!(told(&bp, &xf, &units).base, None);
        // Numbers say nothing, and the surface texture after them is the base.
        let (bp, xf) = registers(&[(2, 0, false), (0, 0, false)], &[true]);
        units[2] = of(flag::NUMBERS, 178, 0);
        assert_eq!(told(&bp, &xf, &units).base, Some((0, 0)));
        // A stage that reads no texture (bit 6 clear) names a unit all the same: not read.
        let bp_off = |r: u32| if r == 0x28 { bp(r) & !(1 << 6) } else { bp(r) };
        assert_eq!(told(&bp_off, &xf, &units).base, Some((0, 0)));
    }

    #[test]
    fn two_surface_textures_on_one_draw_are_a_mix_with_no_maps() {
        let (bp, xf) = registers(&[(0, 0, false), (1, 1, false), (0, 0, false)], &[true, true]);
        let mut units = [None; 8];
        units[0] = ROCK;
        units[1] = of(flag::NORMAL | flag::MATERIAL, 97, 255);
        assert_eq!(told(&bp, &xf, &units), Told { base: None, maps: 0, roughness: 157, metallic: 127 });
        // The same texture read by two stages is one surface.
        units[1] = None;
        assert_eq!(told(&bp, &xf, &units).base, Some((0, 0)));
    }
}
