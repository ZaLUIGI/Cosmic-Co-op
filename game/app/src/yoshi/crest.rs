//! Yoshi's red crest. A form with spikes on the back of his head has them in its place. It is one shape with his shell, so
//! its strips are put after the shell's, and the shape ends before them while it is not to be seen.

use sb4_runtime::Mem;

use super::suit::{ICE, ROCK};
use super::powers::FIRE;
use crate::coop::{MODEL_DATA, is_ram, poses, ram_word};

const MATERIAL: &str = "YoshiEtc_v";
/// `J3DShape`: its draws; `J3DShapeDraw`: the size of its display list, and where that is.
const SHAPE_DRAWS: u32 = 0x3C;
const DRAW_SIZE: u32 = 0x04;
const DRAW_LIST: u32 = 0x08;
/// The size of the list, whole and up to the crest.
const WHOLE: u32 = 4992;
const SHELL: u32 = 3264;

/// `GX_DRAW_TRIANGLE_STRIP`, with the count of points after it, and a point: its matrix, and four indices.
const STRIP: u8 = 0x98;
const STRIP_HEAD: usize = 3;
const POINT: usize = 9;
/// The matrix of the crest's points.
const CREST_MATRIX: u8 = 3;

/// Shows the crest of the Yoshi `model`, or not, as his form has it.
pub fn fit(mem: Mem, model: u32, form: u16) {
    let Some(shape) = ram_word(mem, model + MODEL_DATA).and_then(|data| poses::shape_of(mem, data, MATERIAL)) else { return };
    let Some(draw) = ram_word(mem, shape + SHAPE_DRAWS).and_then(|draws| ram_word(mem, draws)) else { return };
    let Some(list) = ram_word(mem, draw + DRAW_LIST).filter(|&list| is_ram(list, WHOLE)) else { return };
    let size = mem.r32(draw + DRAW_SIZE);
    if size == WHOLE && mem.r8(list + STRIP_HEAD as u32) == CREST_MATRIX {
        let bytes: Vec<u8> = (0..WHOLE).map(|i| mem.r8(list + i)).collect();
        let Some(sorted) = crest_last(&bytes) else { return };
        (0..WHOLE).zip(sorted).for_each(|(i, byte)| mem.w8(list + i, byte));
    }
    let is_sorted = mem.r8(list + STRIP_HEAD as u32) != CREST_MATRIX;
    if is_sorted && [WHOLE, SHELL].contains(&size) {
        mem.w32(draw + DRAW_SIZE, if [FIRE, ICE, ROCK].contains(&form) { SHELL } else { WHOLE });
    }
}

/// The list with the crest's strips from [`SHELL`] on.
fn crest_last(list: &[u8]) -> Option<Vec<u8>> {
    let (mut shell, mut crest, mut at) = (Vec::new(), Vec::new(), 0);
    while at < list.len() && list[at] != 0 {
        let count = u16::from_be_bytes([*list.get(at + 1)?, *list.get(at + 2)?]);
        let strip = list.get(at..at + STRIP_HEAD + POINT * usize::from(count)).filter(|strip| strip[0] == STRIP)?;
        if *strip.get(STRIP_HEAD)? == CREST_MATRIX { &mut crest } else { &mut shell }.extend(strip);
        at += strip.len();
    }
    if shell.len() > SHELL as usize || SHELL as usize + crest.len() > list.len() {
        return None;
    }
    shell.resize(SHELL as usize, 0);
    shell.extend(crest);
    shell.resize(list.len(), 0);
    Some(shell)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(matrix: u8, count: u8) -> Vec<u8> {
        let point = |i| [matrix, i, 1, i, 1, i, 1, i, 1];
        [STRIP, 0, count].into_iter().chain((1..=count).flat_map(point)).collect()
    }

    #[test]
    fn the_crest_goes_after_the_shell() {
        let mut list = [strip(CREST_MATRIX, 5), strip(0, 4), strip(CREST_MATRIX, 3), strip(0, 7)].concat();
        list.resize(WHOLE as usize, 0);
        let sorted = crest_last(&list).unwrap();
        let (shell, crest) = sorted.split_at(SHELL as usize);
        assert!(shell.starts_with(&[strip(0, 4), strip(0, 7)].concat()) && crest.starts_with(&[strip(CREST_MATRIX, 5), strip(CREST_MATRIX, 3)].concat()));
        assert_eq!(sorted.len(), list.len());
    }

    #[test]
    fn a_list_of_something_else_is_left_alone() {
        assert_eq!(crest_last(&[0x90, 0, 1, 3, 0, 0]), None);
        assert_eq!(crest_last(&[STRIP, 0, 9, 3, 0]), None);
    }
}
