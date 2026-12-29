//! Whether a game frame that was only drawn blended (between the game's own frames) must be drawn
//! again as the game made it before the next game frame is drawn.
//!
//! A blended drawing leaves framebuffer copies that are not quite the game's own, and the next
//! frame may read them. It need not be drawn again when that cannot happen: every texture the
//! frame copies into is made again by the next frame, before any draw of it reads it (a copy
//! left alone could be read by a frame after that), and the framebuffer it leaves behind is
//! cleared, or the next frame paints all of it over before anything reads it (Super Mario
//! Galaxy 2 clears with no copy: it starts each frame with a flat picture over the whole
//! screen), so how it was drawn leaves nothing for the next frame.

use sb4_gx::frame::{Command, Draw, Frame};
use sb4_gx::hash::FastSet;

/// The lines of the picture a clear at the end of a frame must cover for the framebuffer to count as cleared.
const PICTURE_WIDTH: i32 = 640;
const PICTURE_LINES: i32 = 456;

/// Whether `current`, drawn blended, must be drawn as the game made it before `next` is drawn.
pub fn needed(current: &Frame, next: &Frame) -> bool {
    let copied: FastSet<u64> = current
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::CopyToTexture(copy) => Some(copy.id),
            _ => None,
        })
        .collect();
    if !copied.is_empty() {
        let mut made = FastSet::default();
        for command in &next.commands {
            match command {
                Command::CopyToTexture(copy) => {
                    made.insert(copy.id);
                }
                Command::Draw(draw) => {
                    if used_textures(next, draw).into_iter().flatten().any(|id| copied.contains(&id) && !made.contains(&id)) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        if copied.iter().any(|id| !made.contains(id)) {
            return true;
        }
    }
    !cleared_at_end(current) && !painted_over_first(next)
}

/// Whether `next` writes all of the framebuffer's colour, alpha and depth before anything reads
/// what was there: a clear of it all, or draws over the whole picture that write what they write
/// whatever is there (no blending or logic operation, a depth test that always passes, no alpha
/// test that can drop a pixel). Before that, partial clears and draws that read nothing may come;
/// a copy, a pixel the game reads, or a draw that reads colour or depth not yet written, may not.
fn painted_over_first(next: &Frame) -> bool {
    let Some(source) = next.commands.iter().find_map(|c| if let Command::Present { source, .. } = c { Some(*source) } else { None }) else {
        return false;
    };
    // (All of the picture shown, and all of the framebuffer's usual picture beside it: a copy
    // of any of it may come after.)
    let (x, y) = (source.x.min(0), source.y.min(0));
    let area = sb4_gx::frame::Rect {
        x,
        y,
        width: (source.x + source.width).max(PICTURE_WIDTH) - x,
        height: (source.y + source.height).max(PICTURE_LINES) - y,
    };
    let first_peek = next.peeks.iter().map(|p| p.at as usize).min().unwrap_or(usize::MAX);
    let (mut colour, mut depth) = (false, false);
    for (i, command) in next.commands.iter().enumerate() {
        if colour && depth {
            return true;
        }
        if i >= first_peek {
            return false;
        }
        match command {
            Command::Clear(clear) => {
                if whole(clear.rect) {
                    colour |= clear.clear_color && clear.clear_alpha;
                    depth |= clear.depth.is_some();
                }
            }
            Command::Draw(draw) => {
                let (b, z) = (draw.state.blend, draw.state.depth);
                let reads_colour = b & 1 != 0 || b >> 1 & 1 != 0 || b >> 11 & 1 != 0;
                let tested = z & 1 != 0;
                let reads_depth = tested && z >> 1 & 7 != 7;
                if (reads_colour && !colour) || (reads_depth && !depth) {
                    return false;
                }
                let drops = next.consts.get(draw.blocks.bp as usize + 0xF3).is_none_or(|&t| crate::renderer::alpha_test_drops(t));
                // (A draw that culls both faces draws no triangle. One that culls a face is taken
                // to face the way drawn, as is one to lie between the near and far planes: a flat
                // picture over the whole screen that the game starts its frame with and then shows.)
                if drops || draw.state.cull == 3 || !crate::renderer::covers_picture(next, draw, area) {
                    continue;
                }
                // (Only a draw that cannot fail its depth test writes every pixel it covers: one
                // held against depth already written, be it this frame's own, may write none.)
                colour |= !reads_colour && !reads_depth && b >> 3 & 3 == 3;
                depth |= tested && !reads_depth && z >> 4 & 1 != 0;
            }
            Command::CopyToTexture(_) | Command::ReadCopy(_) | Command::Present { .. } => return false,
        }
    }
    colour && depth
}

/// Whether a clear's rectangle covers the whole picture.
fn whole(rect: sb4_gx::frame::Rect) -> bool {
    rect.x <= 0 && rect.y <= 0 && rect.width >= PICTURE_WIDTH && rect.height >= PICTURE_LINES
}

/// The ids of the textures a draw can sample, as its registers say (all that are bound if they cannot be read).
fn used_textures(frame: &Frame, draw: &Draw) -> [Option<u64>; 8] {
    let bound = draw.textures.map(|t| Some(t.id));
    let at = draw.blocks.bp as usize;
    let Some(bp) = frame.consts.get(at..at + 256) else { return bound };
    let genmode = bp[0];
    let (stages, coords, ind_stages) = (((genmode >> 10) & 15) + 1, genmode & 15, ((genmode >> 16) & 7).min(4));
    let mut used = [false; 8];
    if coords != 0 {
        for s in 0..stages {
            let order = bp[0x28 + (s / 2) as usize] >> (12 * (s & 1)) & 0xFFF;
            if order >> 6 & 1 != 0 {
                used[(order & 7) as usize] = true;
            }
        }
    }
    for i in 0..ind_stages {
        used[(bp[0x27] >> (6 * i) & 7) as usize] = true;
    }
    std::array::from_fn(|i| used[i].then_some(bound[i]).flatten())
}

/// Whether the last thing the frame does to the framebuffer is to clear all of it.
fn cleared_at_end(frame: &Frame) -> bool {
    let Some(last_draw) = frame.commands.iter().rposition(|c| matches!(c, Command::Draw(_) | Command::CopyToTexture(_))) else { return true };
    frame.commands[last_draw + 1..].iter().any(|c| match c {
        Command::Clear(clear) => {
            clear.clear_color && clear.clear_alpha && clear.depth.is_some() && whole(clear.rect)
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_gx::frame::{Blocks, Clear, Rect, RenderState, TextureBinding, TextureCopy, Topology};

    fn copy(id: u64) -> Command {
        Command::CopyToTexture(TextureCopy {
            id,
            source: Rect::default(),
            format: 0,
            half: false,
            intensity: false,
            depth: false,
            alpha: false,
            width: 8,
            height: 8,
            filter: Default::default(),
            detail: Default::default(),
        })
    }

    fn clear() -> Command {
        Command::Clear(Clear { rect: Rect { x: 0, y: 0, width: 640, height: 528 }, color: [0; 4], clear_color: true, clear_alpha: true, depth: Some(1.0) })
    }

    /// A draw sampling texture `id` on unit 0 with one stage that uses it.
    fn draw(frame: &mut Frame, id: u64) -> Command {
        let at = frame.consts.len() as u32;
        frame.consts.resize(frame.consts.len() + 256, 0);
        frame.consts[at as usize] = 1;
        frame.consts[at as usize + 0x28] = 1 << 6;
        let mut textures = [TextureBinding::default(); 8];
        textures[0].id = id;
        textures[7].id = 99;
        Command::Draw(Draw {
            source: 0,
            topology: Topology::Triangles,
            first_index: 0,
            index_count: 3,
            blocks: Blocks { bp: at, ..Default::default() },
            state: RenderState::default(),
            textures,
            geometry: 0,
            six_bits: false,
        })
    }

    #[test]
    fn a_copy_the_next_frame_makes_before_reading_it_is_not_needed() {
        let mut current = Frame::default();
        current.commands = vec![copy(5), clear()];
        let mut next = Frame::default();
        let (early, late) = (draw(&mut next, 6), draw(&mut next, 5));
        next.commands = vec![early, copy(5), late];
        assert!(!needed(&current, &next));
        // Read first, or left alone: needed.
        let mut next = Frame::default();
        let read = draw(&mut next, 5);
        next.commands = vec![read, copy(5)];
        assert!(needed(&current, &next));
        next.commands = vec![copy(7)];
        assert!(needed(&current, &next));
        // A texture bound but not used by the draw is not read.
        let mut next = Frame::default();
        let unrelated = draw(&mut next, 5);
        next.commands = vec![unrelated, copy(99)];
        let mut unused = Frame::default();
        unused.commands = vec![copy(99), clear()];
        assert!(!needed(&unused, &next));
    }

    #[test]
    fn a_framebuffer_not_cleared_is_needed() {
        let mut current = Frame::default();
        let mut some = Frame::default();
        let d = draw(&mut some, 1);
        current.commands = vec![d];
        assert!(needed(&current, &Frame::default()));
    }
}
