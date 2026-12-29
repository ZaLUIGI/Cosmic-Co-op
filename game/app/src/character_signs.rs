//! Where the game says who is playing: the player's name in its messages and the emblem on a checkpoint's flag. It has
//! both for Mario and Luigi alone.

use sb4_cosmic_ui::flag::Flag;
use sb4_runtime::Cpu;
use sb4_settings::Character;

use crate::character;
use crate::character_icons::ICONS;
use crate::coop::model_of;
use crate::costume::textures;

unsafe extern "Rust" {
    /// `RestartObj::init(this, placement)`.
    safe fn orig_fn_802f1750(c: &mut Cpu);
    /// `ReplaceTagProcessor::exeLocalizeGroupPlayerName(out, kind)`: gives the length of the 16-bit text.
    safe fn orig_fn_8048cd50(c: &mut Cpu);
}

#[unsafe(no_mangle)]
pub fn hle_player_name(c: &mut Cpu) {
    let who = character::chosen();
    if matches!(who, Character::Mario | Character::Luigi) {
        return orig_fn_8048cd50(c);
    }
    let (out, name) = (c.r[3], who.label());
    for (i, letter) in name.bytes().chain([0]).enumerate() {
        c.mem.w16(out + 2 * i as u32, letter.into());
    }
    c.r[3] = name.len() as u32;
}

/// All flags of a stage share their textures.
#[unsafe(no_mangle)]
pub fn hle_flag_placed(c: &mut Cpu) {
    let actor = c.r[3];
    orig_fn_802f1750(c);
    let flag = Flag::of(character::portrait(), ICONS.get());
    if let Some(model) = model_of(c.mem, actor) {
        textures::repaint(c.mem, model, |texture, data| {
            if let Some(flag) = &flag {
                flag.paint(&texture.name, texture.size, data);
            }
        });
    }
}
