//! The water cannon's bubble in a character's colour. Its look is a grey environment picture times
//! the materials' TEV colours, so those colours are what gets tinted.

use sb4_assets::be;

use super::paint::{section, sections};

const MATERIAL_COLOURS_TABLE: usize = 17;
const MATERIAL_TABLES: usize = 30;
const MATERIAL_HEADER: usize = 0x0C;
const TEV_COLOUR_SIZE: usize = 8;
const MDL3_HEADER: usize = 0x24;
/// Display list commands.
const BP_LOAD: u8 = 0x61;
const XF_LOAD: u8 = 0x10;
const CP_LOAD: u8 = 0x08;
const NOP: u8 = 0;
const INDEXED_XF_LOADS: [u8; 4] = [0x20, 0x28, 0x30, 0x38];
/// The BP registers that hold the TEV colours, and the bit that marks a constant colour instead.
const TEV_COLOUR_REGISTERS: std::ops::RangeInclusive<u8> = 0xE0..=0xE7;
const CONSTANT_COLOUR: u32 = 0x80_0000;

/// A colour channel tinted. A value below zero is the water's blue cast, subtracted: it becomes a
/// cast toward the colour. Others are taken toward it.
pub fn tint_channel(value: i32, colour: u8, cast: bool) -> i32 {
    if cast { ((i32::from(colour) - 255) as f32 * 0.45) as i32 } else { (value as f32 * (0.3 + 0.7 * f32::from(colour) / 255.0)) as i32 }
}

fn signed_11(x: u32) -> i32 {
    let x = (x & 0x7FF) as i32;
    if x & 0x400 != 0 { x - 0x800 } else { x }
}

fn unsigned_11(x: i32) -> u32 {
    x.clamp(-1024, 1023) as u32 & 0x7FF
}

/// Every TEV colour register load in the model's material display lists, tinted: red and alpha
/// first, then blue and green. Returns how many there were.
fn tint_lists(model: &mut [u8], section_at: usize, size: usize, rgb: [u8; 3]) -> usize {
    let count = be::u16(model, section_at + 8).unwrap_or(0) as usize;
    let table = be::u32(model, section_at + 0x0C).unwrap_or(0) as usize;
    let mut done = 0;
    for i in 0..count {
        let entry = section_at + table + i * 8;
        if entry + 8 > section_at + size {
            break;
        }
        let mut at = entry + be::u32(model, entry).unwrap_or(0) as usize;
        let end = (at + be::u32(model, entry + 4).unwrap_or(0) as usize).min(section_at + size);
        let mut cast = false;
        while at < end {
            let command = model[at];
            if command == BP_LOAD && at + 5 <= end {
                let register = model[at + 1];
                let mut v = u32::from_be_bytes([0, model[at + 2], model[at + 3], model[at + 4]]);
                if TEV_COLOUR_REGISTERS.contains(&register) && v & CONSTANT_COLOUR == 0 {
                    let (mut low, mut high) = (signed_11(v), signed_11(v >> 12));
                    if register & 1 == 0 {
                        cast = low < 0;
                        low = tint_channel(low, rgb[0], cast);
                    } else {
                        low = tint_channel(low, rgb[2], cast || low < 0);
                        high = tint_channel(high, rgb[1], cast || high < 0);
                    }
                    v = (v & 0xFF80_0000) | unsigned_11(high) << 12 | unsigned_11(low);
                    model[at + 2..at + 5].copy_from_slice(&v.to_be_bytes()[1..]);
                    done += 1;
                }
                at += 5;
            } else if command == XF_LOAD && at + 5 <= end {
                at += 5 + (be::u16(model, at + 1).unwrap_or(0) as usize + 1) * 4;
            } else if command == CP_LOAD && at + 6 <= end {
                at += 6;
            } else if INDEXED_XF_LOADS.contains(&command) {
                at += 5;
            } else if command == NOP {
                at += 1;
            } else {
                break;
            }
        }
    }
    done
}

/// The material colour table of the model's MAT3 section, tinted. False if it is not there.
fn tint_materials(model: &mut [u8], rgb: [u8; 3]) -> bool {
    let Some(at) = section(model, b"MAT3") else { return false };
    let size = be::u32(model, at + 4).unwrap_or(0) as usize;
    if size < MATERIAL_HEADER + 4 * MATERIAL_TABLES {
        return false;
    }
    let offsets: Vec<usize> = (0..MATERIAL_TABLES).map(|k| be::u32(model, at + MATERIAL_HEADER + 4 * k).unwrap_or(0) as usize).collect();
    let start = offsets[MATERIAL_COLOURS_TABLE];
    if start == 0 {
        return false;
    }
    let end = offsets.iter().copied().filter(|&o| o > start && o < size).min().unwrap_or(size);
    let mut place = start;
    while place + TEV_COLOUR_SIZE <= end {
        let first = at + place;
        let value: [i16; 3] = std::array::from_fn(|c| be::u16(model, first + 2 * c).unwrap_or(0) as i16);
        let bias = value.iter().any(|&v| v < 0);
        for c in 0..3 {
            let k = f32::from(rgb[c]) / 255.0;
            let out = if bias { (i32::from(rgb[c]) - 255) as f32 * 0.45 } else { f32::from(value[c]) * (0.3 + 0.7 * k) };
            model[first + 2 * c..][..2].copy_from_slice(&(out as i16).to_be_bytes());
        }
        place += TEV_COLOUR_SIZE;
    }
    true
}

/// The bubble model tinted in `rgb`. False if the model is not the J3D file expected.
pub fn tint_bubble(model: &mut [u8], rgb: [u8; 3]) -> bool {
    let Some(all) = sections(model) else { return false };
    let mut lists = 0;
    for (at, size) in all {
        if model[at..].starts_with(b"MDL3") && size >= MDL3_HEADER {
            lists = tint_lists(model, at, size, rgb);
        }
    }
    lists > 0 && tint_materials(model, rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_goes_toward_the_colour_and_a_cast_toward_it_too() {
        assert_eq!(tint_channel(100, 0, false), 30);
        assert_eq!(tint_channel(100, 255, false), 100);
        assert_eq!(tint_channel(-50, 255, true), 0);
        assert_eq!(tint_channel(-50, 0, true), -114);
    }

    #[test]
    fn a_colour_load_in_a_display_list_is_tinted() {
        let mut model = vec![0u8; 0x30];
        model[8..10].copy_from_slice(&1u16.to_be_bytes());
        model[0x0C..0x10].copy_from_slice(&0x10u32.to_be_bytes());
        model[0x10..0x14].copy_from_slice(&0x10u32.to_be_bytes());
        model[0x14..0x18].copy_from_slice(&5u32.to_be_bytes());
        model[0x20..0x25].copy_from_slice(&[BP_LOAD, 0xE0, 0, 0, 100]);
        assert_eq!(tint_lists(&mut model, 0, 0x30, [0, 0, 0]), 1);
        assert_eq!(model[0x24], 30);
    }

    #[test]
    fn a_file_that_is_no_model_is_refused() {
        assert!(!tint_bubble(&mut [0u8; 0x40], [1, 2, 3]));
    }
}
