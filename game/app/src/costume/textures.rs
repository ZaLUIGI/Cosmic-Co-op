//! Repainting a model's textures where the game keeps them. What was there is kept by its address, so
//! that every change starts from the colours the model came with; the game may keep a model's file
//! from one stage to the next.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use sb4_formats::gxtex;
use sb4_runtime::Mem;

use crate::coop::{MODEL_DATA, is_ram, ram_word, read_string};

/// `J3DModelData`: its textures and their names. Those: a count (u16) and the headers; the names' table.
const DATA_TEXTURES: u32 = 0x6C;
const DATA_TEXTURE_NAMES: u32 = 0x70;
const TEXTURES_HEADERS: u32 = 0x04;
const NAMES_TABLE: u32 = 0x04;
/// A texture's header: its format (u8), width and height (u16), and where its pixels are from the header's start.
const HEADER_SIZE: u32 = 0x20;
const HEADER_WIDTH: u32 = 0x02;
const HEADER_HEIGHT: u32 = 0x04;
const HEADER_PIXELS: u32 = 0x1C;
const MOST_TEXTURES: u32 = 64;
const LARGEST: usize = 1024;

struct Kept {
    games: Vec<u8>,
    painted: Vec<u8>,
}

static KEPT: Mutex<Option<HashMap<u32, Kept>>> = Mutex::new(None);

/// A CMPR texture of a model.
#[derive(PartialEq)]
pub struct Texture {
    pub name: String,
    pub size: (usize, usize),
    pixels: u32,
}

impl Texture {
    pub fn read(&self, mem: Mem) -> Vec<u8> {
        let words = (self.size.0 * self.size.1 / 8) as u32;
        (0..words).flat_map(|i| mem.r32(self.pixels + 4 * i).to_be_bytes()).collect()
    }

    fn write(&self, mem: Mem, bytes: &[u8]) {
        for (i, word) in bytes.chunks_exact(4).enumerate() {
            mem.w32(self.pixels + 4 * i as u32, u32::from_be_bytes(word.try_into().unwrap()));
        }
    }
}

pub fn textures_of(mem: Mem, model: u32) -> Vec<Texture> {
    ram_word(mem, model + MODEL_DATA).map(|data| textures_in(mem, data)).unwrap_or_default()
}

/// The textures of a `J3DModelData`.
pub fn textures_in(mem: Mem, data: u32) -> Vec<Texture> {
    let found = || {
        let textures = ram_word(mem, data + DATA_TEXTURES)?;
        let headers = ram_word(mem, textures + TEXTURES_HEADERS)?;
        let names = ram_word(mem, ram_word(mem, data + DATA_TEXTURE_NAMES)? + NAMES_TABLE)?;
        let mut seen = HashSet::new();
        let count = u32::from(mem.r16(textures)).min(MOST_TEXTURES);
        Some((0..count).filter_map(|i| texture_at(mem, headers + HEADER_SIZE * i, names, i)).filter(|t| seen.insert(t.pixels)).collect())
    };
    found().unwrap_or_default()
}

fn texture_at(mem: Mem, header: u32, names: u32, index: u32) -> Option<Texture> {
    if !is_ram(header, HEADER_SIZE) || u32::from(mem.r8(header)) != gxtex::CMPR {
        return None;
    }
    let size = [HEADER_WIDTH, HEADER_HEIGHT].map(|at| usize::from(mem.r16(header + at)));
    let pixels = header.wrapping_add(mem.r32(header + HEADER_PIXELS));
    let fits = size.iter().all(|&side| side % 8 == 0 && (8..=LARGEST).contains(&side));
    if !fits || !is_ram(pixels, (size[0] * size[1] / 2) as u32) {
        return None;
    }
    let name = read_string(mem, names + u32::from(mem.r16(names + 4 + 4 * index + 2)), 31);
    Some(Texture { name, size: (size[0], size[1]), pixels })
}

/// Paints a model's textures anew: `paint` gets each as the game has it.
pub fn repaint(mem: Mem, model: u32, paint: impl Fn(&Texture, &mut [u8])) {
    repaint_all(mem, &textures_of(mem, model), paint);
}

pub fn repaint_all(mem: Mem, textures: &[Texture], paint: impl Fn(&Texture, &mut [u8])) {
    let mut kept = KEPT.lock().unwrap();
    let kept = kept.get_or_insert_default();
    for texture in textures {
        let now = texture.read(mem);
        let known = kept.remove(&texture.pixels).filter(|kept| kept.painted == now || kept.games == now);
        let games = known.map_or_else(|| now.clone(), |kept| kept.games);
        let mut painted = games.clone();
        paint(texture, &mut painted);
        if painted != now {
            texture.write(mem, &painted);
        }
        if painted != games {
            kept.insert(texture.pixels, Kept { games, painted });
        }
    }
}
