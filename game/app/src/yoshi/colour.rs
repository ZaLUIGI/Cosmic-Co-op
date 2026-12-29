//! Yoshi in the player's colour, or in the skin of a power-up. It is that of every Yoshi they ride, whoever they play
//! as. His textures come from several files, some loaded long before he is there, so they are known from the loading of
//! each model.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use sb4_cosmic_ui::cmpr::cmpr_repaint;
use sb4_cosmic_ui::coop_models::{YOSHI_TEXTURES, rainbow_paint, rainbow_place, suit_paint};
use sb4_runtime::{Cpu, Mem};
use sb4_settings::YoshiColour;

use super::{NORMAL, powers, suit};
use crate::coop::{MODEL_DATA, is_ram, ram_word};
use crate::costume::registers;
use crate::costume::textures::{self, Texture};

unsafe extern "Rust" {
    /// `J3DModelLoader::load(file, flags)` and `loadBinaryDisplayList(file, flags)`: the `J3DModelData`.
    safe fn orig_fn_80535ee0(c: &mut Cpu);
    safe fn orig_fn_80536350(c: &mut Cpu);
}

/// The rainbow's steps, and the frames each is shown.
const STEPS: u32 = 12;
const STEP: u32 = 10;

/// `J3DAnmTevRegKey`: the values of its colours' first registers, a table for each channel. In a colour's table, for
/// each channel: how many keys (u16), where the first is, and whether a key has one slope or two.
const ANIMATION_VALUES: u32 = 0x50;
const CHANNEL: u32 = 6;
const MOST_KEYS: u32 = 64;
const GREEN_MATERIALS: [&str; 2] = ["YoshiGreen_v", "YoshiHand_v"];
/// What his texture weighs in the material against its first register.
const TEXTURE_SHARE: f32 = 0.45;

#[derive(Clone, Copy, Default, PartialEq)]
struct Look {
    colour: YoshiColour,
    form: u16,
    /// The step the rainbow of the Star is at.
    step: u32,
}

impl Look {
    fn new(colour: YoshiColour, form: u16) -> Look {
        Look { colour, form, step: if form == powers::STAR { registers::frame() / STEP % STEPS } else { 0 } }
    }
}

/// The models that have his textures, by their data.
static LOADED: Mutex<Vec<(u32, Vec<Texture>)>> = Mutex::new(Vec::new());
static SHOWN: Mutex<Option<Look>> = Mutex::new(None);
/// The number of the colour his green is painted in, for the animations.
static PAINTED: AtomicU8 = AtomicU8::new(0);
/// How the puppets' Yoshis look, by their data.
static OTHERS: Mutex<Option<HashMap<u32, Look>>> = Mutex::new(None);

pub fn forget() {
    *OTHERS.lock().unwrap() = None;
}

fn wanted(mem: Mem) -> Look {
    Look::new(crate::character::yoshi_colour(), suit::form(mem))
}

/// Each frame of the player's.
pub fn follow(mem: Mem) {
    let look = wanted(mem);
    if SHOWN.lock().unwrap().replace(look) == Some(look) {
        return;
    }
    // The skins of the forms are not in the animations.
    PAINTED.store(if look.form == NORMAL { look.colour.number() } else { 0 }, Ordering::Relaxed);
    // A model may be gone since, and its memory something else's.
    let mut loaded = LOADED.lock().unwrap();
    loaded.retain(|(data, known)| yoshis_textures(mem, *data) == *known);
    loaded.iter().for_each(|(_, known)| paint(mem, known, look));
}

fn yoshis_textures(mem: Mem, data: u32) -> Vec<Texture> {
    let mut found = textures::textures_in(mem, data);
    found.retain(|texture| YOSHI_TEXTURES.contains(&texture.name.as_str()));
    found
}

fn paint(mem: Mem, known: &[Texture], look: Look) {
    textures::repaint_all(mem, known, |texture, data| paint_texture(texture, data, look));
}

fn paint_texture(texture: &Texture, data: &mut [u8], look: Look) {
    if look == Look::default() {
        return;
    }
    let (width, height) = texture.size;
    cmpr_repaint(data, width, height, |x, y, px| {
        match rainbow_place(&texture.name, (x, y)).filter(|_| look.form == powers::STAR) {
            Some(along) => rainbow_paint(px, look.step as f32 / STEPS as f32 + along),
            None => suit_paint(&texture.name, look.colour, look.form, (x, y), px),
        }
    });
}

fn model_loaded(mem: Mem, data: u32) {
    if !is_ram(data, 4) {
        return;
    }
    let known = yoshis_textures(mem, data);
    let mut loaded = LOADED.lock().unwrap();
    loaded.retain(|&(old, _)| old != data);
    if !known.is_empty() {
        paint(mem, &known, wanted(mem));
        loaded.push((data, known));
    }
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_model_loaded(c: &mut Cpu) {
    orig_fn_80535ee0(c);
    model_loaded(c.mem, c.r[3]);
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_model_unpacked(c: &mut Cpu) {
    orig_fn_80536350(c);
    model_loaded(c.mem, c.r[3]);
}

/// The Yoshi of a puppet in its player's colour and form.
pub fn show_other(mem: Mem, model: u32, colour: YoshiColour, form: u16) {
    let look = Look::new(colour, form);
    let Some(data) = ram_word(mem, model + MODEL_DATA) else { return };
    if OTHERS.lock().unwrap().get_or_insert_default().insert(data, look) == Some(look) {
        return;
    }
    textures::repaint(mem, model, |texture, data| {
        // The copies' textures begin with a small letter.
        let is_his = YOSHI_TEXTURES.iter().any(|name| texture.name.eq_ignore_ascii_case(name));
        if is_his {
            paint_texture(texture, data, look);
        }
    });
}

/// A fruit's colour is an animation that adds to his green's first register, by as much as takes green there. Painted
/// another colour he needs the difference from green too, in the share the animation has reached.
pub fn shift_form(mem: Mem, animation: u32, index: u32, colour: u32) {
    let painted = YoshiColour::numbered(PAINTED.load(Ordering::Relaxed));
    if painted == YoshiColour::Green {
        return;
    }
    let his = |material: String| GREEN_MATERIALS.iter().any(|name| material.starts_with(name));
    if !registers::first_register_of(mem, animation, index).is_some_and(his) {
        return;
    }
    let now: [i16; 3] = std::array::from_fn(|i| mem.r16(colour + 2 * i as u32) as i16);
    let share = (0..3).filter_map(|i| Some((now[i], farthest(mem, animation, index, i as u32)?)));
    let share = share.filter(|(_, far)| far.unsigned_abs() >= 8).map(|(now, far)| (f32::from(now) / f32::from(far)).clamp(0.0, 1.0)).fold(0.0, f32::max);
    if share == 0.0 {
        return;
    }
    let (green, painted) = (YoshiColour::Green.rgb(), painted.rgb());
    for i in 0..3 {
        let more = (f32::from(green[i]) - f32::from(painted[i])) * TEXTURE_SHARE * share;
        mem.w16(colour + 2 * i as u32, (now[i] + more.round() as i16).clamp(-1024, 1023) as u16);
    }
}

/// The value of a channel's keys that is the farthest from none.
fn farthest(mem: Mem, animation: u32, index: u32, channel: u32) -> Option<i16> {
    let keys = registers::table_of(mem, animation, index)? + CHANNEL * channel;
    let values = ram_word(mem, animation + ANIMATION_VALUES + 4 * channel)?;
    let [count, first, slopes] = [0, 2, 4].map(|at| u32::from(mem.r16(keys + at)));
    let size = if slopes == 0 { 3 } else { 4 };
    let value = |i: u32| {
        let at = values + 2 * if count <= 1 { first } else { first + i * size + 1 };
        is_ram(at, 2).then(|| mem.r16(at) as i16)
    };
    (0..count.clamp(1, MOST_KEYS)).filter_map(value).max_by_key(|value| value.unsigned_abs())
}
