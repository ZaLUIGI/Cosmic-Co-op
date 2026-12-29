//! Frames between game frames: the later frame's draws, placed part of the way from where the
//! frame before had them.
//!
//! The game runs at 60 frames a second and the screen may show more. The camera's own movement
//! between the two frames is worked out first, from what most of the scene agrees on. Then each
//! draw of the later frame is matched to the same draw in the frame before: the same command of
//! the same display list (models draw from the same lists every frame), or for draws the game
//! writes directly, the same kind of draw. Where one list draws many things (a field of flowers,
//! a burst of particles), each is matched to the one nearest to it once the camera's movement is
//! taken out, so what stands still in the world is found exactly, however fast the camera goes.
//! Not everything seen goes with the movement most of the scene agrees on: on the title screen the
//! planets and clouds turn one way while the sparkles Mario leaves hang in another. So a group of
//! like draws goes with whichever of the movements seen leaves its members nearest to where they
//! were, and with what its members then still have in common (a swarm that drifts together).
//!
//! A matched draw's transforms are blended between the two frames: its position and normal
//! matrices, its lights' positions and directions, and the projection. Everything else
//! (vertices, colours, textures) is the later frame's. Texture matrices that move a texture over
//! a surface are not blended, since scrolling textures wrap around and would run backwards for a
//! moment. Those that place it by where the surface is or faces are (the shine on a Star Bit, light
//! and shadow cast on the ground), and those that place a copy of the picture (the world map
//! zooming away as a level is left, what is seen through water): with the later frame's, they
//! would jump ahead of the surface and slide back with it, flickering.
//!
//! A character's draw has a matrix for each of up to ten bones, and each is looked at by itself.
//! One that moved or turned a little is blended number by number, which moves every point along a
//! straight line, so bones that meet at a joint still meet there. One that turned by more would
//! shrink towards the middle of its turn that way, so it is turned about the axis it turned about
//! ([`Turn`]). One that was put somewhere else is the later frame's, as is its normal matrix.
//!
//! A draw without a match (a particle just born), or one that moved too far or turned too much
//! to have moved continuously, is taken to stand still in the world: it moves with the camera,
//! or with the others of its group, like everything around it. When the camera cut to another
//! view, nothing is blended.

use sb4_gx::frame::{Blocks, COPY_ID, Command, Draw, Frame, Topology};
// Not the standard library's maps: pairing hashes every draw of both frames several times, and
// nothing here depends on the maps' order.
use sb4_gx::hash::{FastMap as HashMap, FastSet as HashSet};

/// Words in each blended block (see `sb4_gx`'s transform memory layout).
const MATRIX_WORDS: usize = 0x100;
const NORMAL_WORDS: usize = 0x60;
const LIGHT_WORDS: usize = 0x80;
const XF_REG_WORDS: usize = 0x58;

/// Transform registers, as words of the register block.
const MATRIX_INDEX_A: usize = 0x18;
const MATRIX_INDEX_B: usize = 0x19;
const PROJECTION: std::ops::Range<usize> = 0x20..0x26;
const PROJECTION_TYPE: usize = 0x26;
const TEXGEN_COUNT: usize = 0x3F;
/// What each texture coordinate is made from: its source row at bits 7–11 (0 the position, 1 the
/// normal, 3 and 4 the binormals, 2 colours, from 5 on the vertex's own texture coordinates).
const TEXGENS: usize = 0x40;

/// A texture moving by more than this between frames (in its own widths) has wrapped around.
const TEXTURE_WRAPPED: f32 = 0.5;

/// A texture that moves over its surface by up to this between frames (in its own widths) flows: a
/// river, a conveyor belt. One that moves further has started over, or shows another picture of
/// several on one texture (eyes that blink).
const TEXTURE_FLOWS: f32 = 1.0 / 32.0;

/// Matrix memory's first rows hold up to ten position matrices, three rows each.
const POSITION_MATRICES: usize = 10;

/// A light's 16 words: its colour, then further on its position and direction.
const LIGHT_COLOR: usize = 3;
const LIGHT_PLACEMENT: std::ops::Range<usize> = 10..16;

/// Turning by more than this between frames (the cosine of about 37°) is not a turn.
const MIN_TURN_COS: f32 = 0.8;

/// A bone beside others in a draw may turn by up to this between frames (the cosine of 90°), and is
/// turned part of the way. Turned further, it was put in another pose.
const MIN_BONE_TURN_COS: f64 = 0.0;

/// The camera turning by more than this between frames (the cosine of 30°) is a cut.
const MIN_CAMERA_TURN_COS: f64 = 0.866;

/// A cut needs this many matched draws to judge by.
const CUT_MIN_DRAWS: usize = 16;

/// Instances of the same draw are paired by distance up to this many; more, in order.
const NEAREST_LIMIT: usize = 4096;

/// The nearest to a place is looked for among at most this many each way along the axis the
/// instances are spread along: in a dense clump every one is about as near, and looking at them
/// all for each would hold the frame up.
const LOOK_AT: usize = 256;

// The tests count the instances looked at (see `a_dense_clump_does_not_hold_the_frame_up`).
#[cfg(test)]
thread_local! {
    static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How far from its middle a thing reaches, in its own units, where two instances are told apart by
/// their size and turn as well as their place: the half side of the square the game draws a
/// particle on. (A glow is several particles of different sizes at one spot.)
const REACH: f32 = 50.0;

/// The camera's movement is worked out from at most this many draws, and is one that at least
/// this many of them agree on.
const CAMERA_SAMPLES: usize = 512;
const CAMERA_MIN_AGREEING: usize = 3;

/// How near the camera's own place (in game units) a sky is drawn that goes wherever it goes, and
/// how near its turn (in each number of the rotation) the camera's is taken to be.
const SKY_REACH: f32 = 1.0;
const SKY_TURN: f64 = 5e-5;

/// A model is taken for the one drawn in its place in the order the frame before if it is at most
/// this many times as far from it as from the nearest like it, and this much more.
const ORDER_FARTHER: f32 = 3.0;
const ORDER_SLACK: f32 = 1.0;

/// At most so many like pieces of a menu or a counter are paired in the order they are drawn in.
const FEW_PIECES: usize = 8;

/// Other movements kept beside the camera's, those most of the scene's things share.
const OTHER_MOTIONS: usize = 4;

/// How many members of a group are asked which movement it goes with, and how much nearer (as a
/// share, and in view units) another movement must leave them than the camera's to be taken.
const GROUP_SAMPLES: usize = 48;
const NEARER: f32 = 0.7;
const NEARER_BY: f32 = 0.25;

/// A group this large has a drift of its own, if its members share one.
const DRIFT_MIN_PAIRS: usize = 3;

type Rows = [[f32; 4]; 3];

fn length(v: [f32; 3]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// A draw that moved further than this between frames (in view units) did not move there.
fn too_far(a: [f32; 3], b: [f32; 3]) -> bool {
    let moved = length([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
    !(moved <= 0.3 * length(a).max(length(b)) + 50.0)
}

/// A movement of the whole view between two frames: what takes a point of the world from where
/// the frame before saw it to where the later one does. Rows of a 3×4 matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion([[f64; 4]; 3]);

impl Motion {
    const STILL: Motion = Motion([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);

    /// What takes matrix `a` to matrix `b`: the view's movement, if what they place stood still.
    /// `None` if `a` squashes everything flat, or if the result is not a movement of a view (it
    /// scales or shears).
    fn between(a: &Rows, b: &Rows) -> Option<Motion> {
        let a = a.map(|r| r.map(f64::from));
        let b = b.map(|r| r.map(f64::from));
        let minor = |r: [usize; 2], c: [usize; 2]| a[r[0]][c[0]] * a[r[1]][c[1]] - a[r[0]][c[1]] * a[r[1]][c[0]];
        let others = [[1, 2], [0, 2], [0, 1]];
        let cofactor = |r: usize, c: usize| if (r + c) % 2 == 0 { minor(others[r], others[c]) } else { -minor(others[r], others[c]) };
        let det = (0..3).map(|c| a[0][c] * cofactor(0, c)).sum::<f64>();
        let size = a.iter().map(|r| r[..3].iter().map(|v| v * v).sum::<f64>()).sum::<f64>().sqrt();
        if !(det.abs() > 1e-6 * size * size * size) {
            return None;
        }
        let mut m = [[0.0; 4]; 3];
        for r in 0..3 {
            for c in 0..3 {
                // b × a⁻¹, the inverse being the cofactors turned over, over the determinant.
                m[r][c] = (0..3).map(|k| b[r][k] * cofactor(c, k)).sum::<f64>() / det;
            }
            m[r][3] = b[r][3] - (0..3).map(|k| m[r][k] * a[k][3]).sum::<f64>();
        }
        let dot = |p: usize, q: usize| (0..3).map(|k| m[p][k] * m[q][k]).sum::<f64>();
        let rigid = (0..3).all(|p| (dot(p, p) - 1.0).abs() < 0.01) && [(0, 1), (0, 2), (1, 2)].iter().all(|&(p, q)| dot(p, q).abs() < 0.01);
        (rigid && m.iter().flatten().all(|v| v.is_finite())).then_some(Motion(m))
    }

    fn agrees(&self, other: &Motion) -> bool {
        let (a, b) = (&self.0, &other.0);
        // Far from the origin a matrix's rounding shows in the movement, so its size counts.
        let travel = (0..3).map(|r| a[r][3].abs()).fold(0.0, f64::max);
        (0..3).all(|r| (0..3).all(|c| (a[r][c] - b[r][c]).abs() < 1e-3) && (a[r][3] - b[r][3]).abs() < 0.5 + 0.01 * travel)
    }

    /// The same movement the other way round.
    fn reversed(&self) -> Motion {
        let m = &self.0;
        Motion(std::array::from_fn(|r| {
            std::array::from_fn(|c| if c < 3 { m[c][r] } else { -(0..3).map(|k| m[k][r] * m[k][3]).sum::<f64>() })
        }))
    }

    /// This movement, and then `by` further.
    fn then_shifted(&self, by: [f32; 3]) -> Motion {
        let mut m = self.0;
        for (row, d) in m.iter_mut().zip(by) {
            row[3] += f64::from(d);
        }
        Motion(m)
    }

    fn point(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| ((0..3).map(|c| self.0[r][c] * f64::from(p[c])).sum::<f64>() + self.0[r][3]) as f32)
    }

    /// Where matrix `m` would place things after this movement.
    fn apply(&self, m: &Rows) -> Rows {
        std::array::from_fn(|r| {
            std::array::from_fn(|c| {
                let moved = (0..3).map(|k| self.0[r][k] * f64::from(m[k][c])).sum::<f64>();
                (if c == 3 { moved + self.0[r][3] } else { moved }) as f32
            })
        })
    }

    /// The cosine of how far the view turned.
    fn turn_cos(&self) -> f64 {
        (self.0[0][0] + self.0[1][1] + self.0[2][2] - 1.0) / 2.0
    }

    fn travel(&self) -> f64 {
        (0..3).map(|r| self.0[r][3] * self.0[r][3]).sum::<f64>().sqrt()
    }

    /// Whether the view went on moving much as it did in `before`: a fast flight, not a cut.
    fn follows(&self, before: &Motion) -> bool {
        let change = (0..3).map(|r| (self.0[r][3] - before.0[r][3]).powi(2)).sum::<f64>().sqrt();
        change <= 0.5 * before.travel() + 50.0 && self.turn_cos() >= MIN_CAMERA_TURN_COS
    }
}

type Square = [[f64; 3]; 3];

/// The inverse of `m` turned over (its cofactors over its determinant). `None` if `m` is flat or
/// mirrors.
fn inverse_transposed(m: &Square) -> Option<Square> {
    let cofactors: Square = std::array::from_fn(|r| {
        let (p, q) = (&m[(r + 1) % 3], &m[(r + 2) % 3]);
        std::array::from_fn(|c| p[(c + 1) % 3] * q[(c + 2) % 3] - p[(c + 2) % 3] * q[(c + 1) % 3])
    });
    let det: f64 = (0..3).map(|c| m[0][c] * cofactors[0][c]).sum();
    let size = m.iter().flatten().map(|v| v * v).sum::<f64>().sqrt();
    (det > 1e-6 * size * size * size).then(|| cofactors.map(|row| row.map(|v| v / det)))
}

fn times(a: &Square, b: &Square) -> Square {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

fn turned_over(m: &Square) -> Square {
    std::array::from_fn(|r| std::array::from_fn(|c| m[c][r]))
}

/// How a bone's matrix went from one frame's to the next's, as a turn about an axis and a slide
/// along it, and what little it changed its shape (several bones' matrices averaged are not quite
/// a rotation). A joint the bone turns about is on that axis, so it stays with the bone it joins.
struct Turn {
    axis: [f64; 3],
    angle: f64,
    /// A point of the axis, and the slide along it.
    about: [f64; 3],
    slide: f64,
    /// The first matrix, and the second with the turn undone.
    from: Square,
    to: Square,
    from_place: [f64; 3],
}

impl Turn {
    /// `None` if there is no turn to tell (next to none, or too far), or a matrix is flat or
    /// mirrored.
    fn between(a: &Rows, b: &Rows) -> Option<Turn> {
        if a.iter().chain(b).flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let square = |m: &Rows| -> Square { m.map(|r| std::array::from_fn(|c| f64::from(r[c]))) };
        let place = |m: &Rows| m.map(|r| f64::from(r[3]));
        let (from, last) = (square(a), square(b));
        // The rotation nearest b × a⁻¹: averaged with its inverse turned over until they are one.
        let mut turn = times(&last, &turned_over(&inverse_transposed(&from)?));
        for _ in 0..12 {
            let other = inverse_transposed(&turn)?;
            turn = std::array::from_fn(|r| std::array::from_fn(|c| (turn[r][c] + other[r][c]) / 2.0));
        }
        let cos = (turn[0][0] + turn[1][1] + turn[2][2] - 1.0) / 2.0;
        let twice = [turn[2][1] - turn[1][2], turn[0][2] - turn[2][0], turn[1][0] - turn[0][1]];
        let sin = twice.iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0;
        // (Also not where the numbers stopped being numbers.)
        if !(cos >= MIN_BONE_TURN_COS && sin > 1e-3) {
            return None;
        }
        let axis = twice.map(|v| v / (2.0 * sin));
        let (from_place, to_place) = (place(a), place(b));
        // What the turn about the origin leaves to move: along the axis, and across it, which a
        // turn about a point beside the origin makes up.
        let left: [f64; 3] = std::array::from_fn(|r| to_place[r] - (0..3).map(|c| turn[r][c] * from_place[c]).sum::<f64>());
        let slide: f64 = (0..3).map(|k| axis[k] * left[k]).sum();
        let across: [f64; 3] = std::array::from_fn(|k| left[k] - slide * axis[k]);
        let aside = cross(axis, across);
        let cot_half = (1.0 + cos) / sin;
        let about = std::array::from_fn(|k| (across[k] + cot_half * aside[k]) / 2.0);
        Some(Turn { axis, angle: sin.atan2(cos), about, slide, from, to: times(&turned_over(&turn), &last), from_place })
    }

    /// The matrix a share `t` of the way.
    fn at(&self, t: f32) -> Rows {
        let t = f64::from(t);
        let (sin, cos) = (self.angle * t).sin_cos();
        let turned = |v: [f64; 3]| -> [f64; 3] {
            let (aside, along) = (cross(self.axis, v), (0..3).map(|k| self.axis[k] * v[k]).sum::<f64>());
            std::array::from_fn(|k| v[k] * cos + aside[k] * sin + self.axis[k] * along * (1.0 - cos))
        };
        let mut rows = [[0.0; 4]; 3];
        for c in 0..3 {
            let column = turned(std::array::from_fn(|r| self.from[r][c] + (self.to[r][c] - self.from[r][c]) * t));
            for r in 0..3 {
                rows[r][c] = column[r] as f32;
            }
        }
        let place = turned(std::array::from_fn(|k| self.from_place[k] - self.about[k]));
        for r in 0..3 {
            rows[r][3] = (self.about[r] + place[r] + self.slide * t * self.axis[r]) as f32;
        }
        rows
    }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|k| a[(k + 1) % 3] * b[(k + 2) % 3] - a[(k + 2) % 3] * b[(k + 1) % 3])
}

/// How the position matrices of a block (a bit each) go from one frame to the next where they are
/// not just blended.
#[derive(Clone, Copy, Default)]
struct Bones {
    /// Turned by much: turned part of the way.
    turned: u16,
    /// Put somewhere else: the later frame's.
    put: u16,
}

impl Bones {
    /// `x` and `y`: the block in the two frames. `moved_along`: the movement the draw may go with
    /// instead of moving by itself.
    fn between(x: &[u32], y: &[u32], moved_along: Option<&Motion>) -> Bones {
        let mut bones = Bones::default();
        for n in 0..POSITION_MATRICES {
            let words = 12 * n..12 * n + 12;
            if x[words.clone()] == y[words] {
                continue;
            }
            let (a, b) = (slot_rows(x, n, 4), slot_rows(y, n, 4));
            if continuous(&a, &b) || moved_along.is_some_and(|m| continuous(&m.apply(&a), &b)) {
                continue;
            }
            if !too_far(translation(&a), translation(&b)) && Turn::between(&a, &b).is_some() {
                bones.turned |= 1 << n;
            } else {
                bones.put |= 1 << n;
            }
        }
        bones
    }

    /// The matrix rows of those put somewhere else (position and normal matrices number theirs
    /// alike).
    fn put_rows(&self) -> u64 {
        (0..POSITION_MATRICES).filter(|n| self.put >> n & 1 != 0).fold(0, |rows, n| rows | 7 << (3 * n))
    }
}

/// Matrix `n` of a block whose rows are `width` words: 4 in the position matrices', 3 in the
/// normal matrices' (which place nothing).
fn slot_rows(words: &[u32], n: usize, width: usize) -> Rows {
    std::array::from_fn(|r| std::array::from_fn(|c| if c < width { f32::from_bits(words[(3 * n + r) * width + c]) } else { 0.0 }))
}

/// Matrix `n` of a block (see [`slot_rows`]), turned a share `t` of the way from the one in `x` to
/// the one in `y`, by `turn` (what [`Turn::between`] made of the two, once for the pair of
/// frames: finding it takes an iteration, where [`Turn::at`] is a few multiplications, and a
/// picture between is made for each of ten or more shares). Without one, the later frame's.
fn turned_rows(turn: Option<&Turn>, y: &[u32], n: usize, width: usize, t: f32) -> Rows {
    turn.map_or_else(|| slot_rows(y, n, width), |turn| turn.at(t))
}

/// Puts the matrices of `turned` (a bit each), turned a share `t` of the way, into `out`; `turns`
/// has the turn of each, by its number.
fn turn_slots(out: &mut [u32], y: &[u32], turned: u16, turns: &[Option<Turn>], width: usize, t: f32) {
    for n in (0..POSITION_MATRICES).filter(|n| turned >> n & 1 != 0) {
        for (r, row) in turned_rows(turns.get(n).and_then(Option::as_ref), y, n, width, t).iter().enumerate() {
            for (c, v) in row[..width].iter().enumerate() {
                out[(3 * n + r) * width + c] = v.to_bits();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Matrices,
    Normals,
    Lights,
    XfRegs,
}

/// Where a block's words in the frame before come from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum From {
    /// The matched draw's block, at this place in that frame's register words.
    Before(u32),
    /// There is no match: the later frame's own block with the camera's movement undone, at this
    /// place in [`Pairing::undone`].
    Undone(u32),
}

/// One block to blend: where it is in each frame's register words, and for matrices which
/// rows (see [`kept_rows`] and [`Bones`]) to take from the later frame as they are, and which
/// matrices (a bit each) to turn rather than blend.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Job {
    kind: Kind,
    a: From,
    b: u32,
    keep_rows: u64,
    turned: u16,
}

/// For one draw of the later frame, which job blends each of its blocks (none: as it is).
#[derive(Clone, Copy, Default)]
struct DrawJobs {
    matrices: Option<u32>,
    normals: Option<u32>,
    lights: Option<u32>,
    xf_regs: Option<u32>,
    /// Not blended with a draw of the frame before: it is new, or jumped (a spin turns by more
    /// than is blended), and what it looked like there says nothing about how it looks now.
    alone: bool,
    /// It flies on its own, where the camera's movement (nor its turn alone, as a sky's) does not
    /// take it: a drop of lava, a fireball (see [`Between::shown_blocks`]). Not one alone, whose
    /// movement is not known: smoke that grows and drifts slowly is, and is best moved with what
    /// is behind it.
    own: bool,
}

/// How a later frame's draws pair with the frame before's: work out once per pair of frames,
/// then [`Pairing::fill`] at any point between them.
#[derive(Default)]
pub struct Pairing {
    /// Per command of the later frame.
    draws: Vec<DrawJobs>,
    jobs: Vec<Job>,
    /// The register words the blended blocks take, after the later frame's own, and each of
    /// its commands' blocks with the blended ones in their places: the same wherever between
    /// the two frames a picture is drawn.
    words: usize,
    blocks: Vec<Blocks>,
    /// Where each job's block starts among the blended words.
    starts: Vec<u32>,
    /// For each job, the turn of each of the bones it turns (see [`Job::turned`]), by the bone's
    /// number: worked out once for the pair of frames.
    turns: Vec<Vec<Option<Turn>>>,
    /// Matrix blocks of draws without a match, as they were before the camera's movement.
    undone: Vec<u32>,
    /// Draws matched; of those, how many moved too far to blend; and draws with no match.
    pub matched: usize,
    pub jumped: usize,
    pub unmatched: usize,
    /// The camera's movement, if enough of the scene agrees on one.
    pub camera: Option<Motion>,
    /// The camera cut to another view: nothing is blended.
    pub cut: bool,
}

/// What identifies a draw across frames, before counting instances: where it came from, and how
/// it is drawn, as a shadow's passes draw one shape in several ways.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    source: u32,
    topology: Topology,
    blend: u32,
    depth: u32,
    cull: u8,
    /// Draws written directly are told apart by their size as well.
    index_count: u32,
    /// The first texture, which tells particles drawn from one list apart; 0 on the second
    /// try, for those whose texture changed.
    texture: u64,
}

fn key(d: &Draw, with_texture: bool) -> Key {
    Key {
        source: d.source,
        topology: d.topology,
        blend: d.state.blend,
        depth: d.state.depth,
        cull: d.state.cull,
        index_count: if d.source == 0 { d.index_count } else { 0 },
        texture: if with_texture { d.textures[0].id } else { 0 },
    }
}

/// Pairs the instances `bs` of one draw in frame `b` with its instances `as_` in frame `a`
/// (command indices), and returns the movement they go with: the first of `motions` (the
/// camera's), or another of them that leaves them clearly nearer to where they were, with the
/// drift they share. Two are a pair when each is the other's nearest after that movement. So a
/// particle born this frame is not paired with one that died next to it (it is nearer its own
/// successor). Where several are as near (one model drawn in several passes, particles born at
/// one spot), the one in the same place in the order is taken. Models are drawn in the same order
/// each frame: as many as before, and none of them much further from the one in its place in the
/// order than from the nearest, are paired in order, or of a few alike that chase each other one
/// would take an arm from its neighbour. `in_view` says which draws of `a` the movements apply to.
fn pair_instances(
    a: &Frame,
    b: &Frame,
    motions: &[Motion],
    in_view: &dyn Fn(&Draw) -> bool,
    as_: &[usize],
    bs: &[usize],
    pairs: &mut Vec<(usize, usize)>,
) -> Motion {
    let camera = motions[0];
    if as_.len().max(bs.len()) > NEAREST_LIMIT {
        pairs.extend(as_.iter().copied().zip(bs.iter().copied()));
        return camera;
    }
    let place = |f: &Frame, d: &Draw| position(f, d).and_then(|m| Place::of(&m));
    // One in each frame, as most are: each is the other's nearest, wherever it is.
    if let ([i], [j]) = (as_, bs) {
        if draw(a, *i).and_then(|d| place(a, d)).is_some() && draw(b, *j).and_then(|d| place(b, d)).is_some() {
            pairs.push((*i, *j));
        }
        return camera;
    }
    let before: Vec<Option<(Place, bool)>> = as_.iter().map(|&i| draw(a, i).and_then(|d| Some((place(a, d)?, in_view(d))))).collect();
    let after = |motion: &Motion| Places::new(before.iter().map(|p| p.map(|(p, seen)| if seen { Place { at: motion.point(p.at), ..p } } else { p })));
    let to = Places::new(bs.iter().map(|&j| place(b, draw(b, j)?)));
    let mut motion = camera;
    let mut from = after(&camera);
    if before.iter().flatten().any(|p| p.1) && bs.len() > 1 {
        // How far the members are, on the whole, from where the likeliest of those before were.
        let apart = |from: &Places| {
            let mut gaps: Vec<f32> = (0..bs.len())
                .step_by(bs.len().div_ceil(GROUP_SAMPLES))
                .filter_map(|n| {
                    let p = to.place(n)?;
                    let q = from.place(from.nearest(p, n)?)?;
                    Some(length(std::array::from_fn(|c| p.at[c] - q.at[c])))
                })
                .collect();
            median(&mut gaps)
        };
        let mut least = apart(&from).unwrap_or(0.0);
        for other in &motions[1..] {
            if least <= NEARER_BY {
                break;
            }
            let moved = after(other);
            if let Some(gap) = apart(&moved)
                && gap < NEARER * least
                && gap + NEARER_BY < least
            {
                (least, motion, from) = (gap, *other, moved);
            }
        }
        // What they all still did, in the same way: their drift.
        let mut shifts: [Vec<f32>; 3] = Default::default();
        mutual(&from, &to, bs.len(), |k, n| {
            if let (Some(p), Some(q)) = (from.place(k), to.place(n)) {
                (0..3).for_each(|c| shifts[c].push(q.at[c] - p.at[c]));
            }
        });
        if shifts[0].len() >= DRIFT_MIN_PAIRS {
            let drifted = motion.then_shifted(shifts.map(|mut s| median(&mut s).unwrap_or(0.0)));
            let moved = after(&drifted);
            if apart(&moved).is_some_and(|gap| gap < NEARER * least && gap + NEARER_BY < least) {
                (motion, from) = (drifted, moved);
            }
        }
    }
    // Models, and the few pieces of one kind a menu or a counter is made of. (Particles are born
    // and die, so their order says little.)
    let ordered = |d: &Draw| d.source != 0 || bs.len() <= FEW_PIECES && projection(b, d).is_some_and(|p| p[6] != 0);
    let ordered = bs.len() > 1 && as_.len() == bs.len() && draw(b, bs[0]).is_some_and(ordered);
    if ordered && (0..bs.len()).all(|n| in_order(&from, &to, n)) {
        pairs.extend(as_.iter().copied().zip(bs.iter().copied()));
        return motion;
    }
    mutual(&from, &to, bs.len(), |k, n| pairs.push((as_[k], bs[n])));
    motion
}

/// Whether instance `n` of `to` may well be the `n`-th of `from`: it is not much further from that
/// than from the nearest. Where things stand still the nearest is right there, and any other is
/// much further.
fn in_order(from: &Places, to: &Places, n: usize) -> bool {
    let (Some(p), Some(same)) = (to.place(n), from.place(n)) else { return false };
    let Some(nearest) = from.nearest(p, n).and_then(|k| from.place(k)) else { return false };
    p.apart(&same).sqrt() <= ORDER_FARTHER * p.apart(&nearest).sqrt() + ORDER_SLACK
}

/// Calls `pair` with each two instances (of `from`, of `to`) that are each other's nearest.
fn mutual(from: &Places, to: &Places, count: usize, mut pair: impl FnMut(usize, usize)) {
    for n in 0..count {
        let Some(k) = to.place(n).and_then(|p| from.nearest(p, n)) else { continue };
        if from.place(k).and_then(|p| to.nearest(p, k)) == Some(n) {
            pair(k, n);
        }
    }
}

/// The middle value, if there are any.
fn median(values: &mut [f32]) -> Option<f32> {
    let middle = values.len() / 2;
    (!values.is_empty()).then(|| *values.select_nth_unstable_by(middle, f32::total_cmp).1)
}

/// Where an instance is and, as the corners of a square of [`REACH`] show it, how it is sized and turned.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    at: [f32; 3],
    shape: [f32; 9],
}

impl Place {
    /// `None` if the matrix holds something that is no number.
    fn of(m: &Rows) -> Option<Place> {
        let shape = std::array::from_fn(|n| m[n / 3][n % 3] * REACH);
        let place = Place { at: translation(m), shape };
        place.at.iter().chain(&place.shape).all(|v| v.is_finite()).then_some(place)
    }

    /// The square of how far apart two are.
    fn apart(&self, other: &Place) -> f32 {
        let square = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(u, v)| (u - v) * (u - v)).sum::<f32>();
        square(&self.at, &other.at) + square(&self.shape, &other.shape)
    }
}

/// Where each instance of a draw is in one frame, to find the nearest to another.
struct Places {
    /// The axis the instances are spread furthest along.
    axis: usize,
    /// (Place along the axis, instance, place), in order.
    sorted: Vec<(f32, usize, Place)>,
    places: Vec<Option<Place>>,
}

impl Places {
    fn new(places: impl Iterator<Item = Option<Place>>) -> Places {
        let places: Vec<_> = places.collect();
        let spread = |c: usize| {
            let (low, high) = places.iter().flatten().fold((f32::MAX, f32::MIN), |(low, high), p| (low.min(p.at[c]), high.max(p.at[c])));
            high - low
        };
        let axis = (0..3).max_by(|&p, &q| spread(p).total_cmp(&spread(q))).unwrap_or(0);
        let mut sorted: Vec<_> = places.iter().enumerate().filter_map(|(k, p)| p.map(|p| (p.at[axis], k, p))).collect();
        sorted.sort_by(|p, q| p.0.total_cmp(&q.0));
        Places { axis, sorted, places }
    }

    fn place(&self, instance: usize) -> Option<Place> {
        self.places.get(instance).copied().flatten()
    }

    /// The instance nearest `to`; of those as near, the one nearest `order` in the order.
    fn nearest(&self, to: Place, order: usize) -> Option<usize> {
        if self.place(order) == Some(to) {
            return Some(order);
        }
        let along = to.at[self.axis];
        let start = self.sorted.partition_point(|e| e.0 < along);
        // The one in the same place in the order first: in a clump, as near as any.
        let mut best = self.place(order).map(|p| (p.apart(&to), 0, order));
        // Up, then down the axis, each until the distance along it alone rules out anything nearer.
        let mut up = self.sorted[start..].iter().take(LOOK_AT);
        let mut down = self.sorted[..start].iter().rev().take(LOOK_AT);
        for side in [&mut up as &mut dyn Iterator<Item = &(f32, usize, Place)>, &mut down] {
            for &(x, k, p) in side {
                if best.is_some_and(|b| (x - along) * (x - along) > b.0) {
                    break;
                }
                #[cfg(test)]
                LOOKED_AT.with(|n| n.set(n.get() + 1));
                let key = (p.apart(&to), k.abs_diff(order), k);
                if best.is_none_or(|b| (key.0, key.1) < (b.0, b.1)) {
                    best = Some(key);
                }
            }
        }
        best.map(|b| b.2)
    }
}

fn draw(f: &Frame, i: usize) -> Option<&Draw> {
    match &f.commands[i] {
        Command::Draw(d) => Some(d),
        _ => None,
    }
}

fn block(consts: &[u32], at: u32, len: usize) -> Option<&[u32]> {
    consts.get(at as usize..at as usize + len)
}

/// The draw's position matrix: its first row in the matrix block.
fn position_row(frame: &Frame, d: &Draw) -> usize {
    frame.consts.get(d.blocks.xf_regs as usize + MATRIX_INDEX_A).map_or(0, |w| (w & 63) as usize)
}

/// The position matrix's three rows (x, y, z), each [m0, m1, m2, translation].
fn position(frame: &Frame, d: &Draw) -> Option<Rows> {
    let row = position_row(frame, d).min(61);
    let m = block(&frame.consts, d.blocks.matrices, MATRIX_WORDS)?;
    Some(std::array::from_fn(|r| std::array::from_fn(|c| f32::from_bits(m[(row + r) * 4 + c]))))
}

fn translation(m: &Rows) -> [f32; 3] {
    [m[0][3], m[1][3], m[2][3]]
}

/// Whether a draw that `a` placed is put by `b` where neither the camera's `motion` nor its turn
/// alone (a sky's, which goes with the eye) takes it: off by more than a hundredth of how far off
/// it is (and a unit), about twelve of the window's pixels in a thousand across. (What turns or
/// grows where it is, as a volcano's plume of smoke, is not: marked, it was taken from the picture
/// drawn between Ray Reconstruction's, whose own it is not quite, and flickered.)
fn moves_alone(motion: &Motion, a: &Rows, b: &Rows) -> bool {
    let turn = Motion(motion.0.map(|mut row| {
        row[3] = 0.0;
        row
    }));
    let off = |placed: Rows| {
        let (t, u) = (translation(&placed), translation(b));
        length([u[0] - t[0], u[1] - t[1], u[2] - t[2]]) > 0.01 * length(u) + 1.0
    };
    off(motion.apply(a)) && off(turn.apply(a))
}

/// Whether a draw went from matrix `a` to `b` in one frame by moving, rather than being put
/// somewhere else.
fn continuous(a: &Rows, b: &Rows) -> bool {
    if a.iter().chain(b).flatten().any(|v| !v.is_finite()) || too_far(translation(a), translation(b)) {
        return false;
    }
    (0..3).all(|r| {
        let (u, v) = (&a[r][..3], &b[r][..3]);
        let dot: f32 = u.iter().zip(v).map(|(x, y)| x * y).sum();
        let len = |w: &[f32]| w.iter().map(|x| x * x).sum::<f32>().sqrt();
        let (lu, lv) = (len(u), len(v));
        // A row scaled to nothing (an object shrinking away) turns any way it likes.
        lu < 1e-6 || lv < 1e-6 || dot / (lu * lv) >= MIN_TURN_COS
    })
}

/// How a draw makes its texture coordinate `i`, if it makes that many: from what, and the first
/// row of the matrix it is put through.
fn texture_coordinate(frame: &Frame, d: &Draw, i: usize) -> Option<(u32, u32)> {
    let regs = block(&frame.consts, d.blocks.xf_regs, XF_REG_WORDS)?;
    let index = if i < 4 { regs[MATRIX_INDEX_A] >> (6 + 6 * i) } else { regs[MATRIX_INDEX_B] >> (6 * (i - 4)) } & 63;
    (i < regs[TEXGEN_COUNT].min(8) as usize).then(|| (regs[TEXGENS + i], index))
}

/// Matrix rows of a matched draw that are not blended: its texture matrices (and the rest of the
/// memory they share), but for those that place a texture by where the surface is or faces, that
/// place a copy of the picture, or over which a texture flows, in both frames.
fn kept_rows(a: &Frame, da: &Draw, b: &Frame, db: &Draw) -> u64 {
    let copies = copy_coordinates(b, db);
    let of = |f: &Frame, d: &Draw, row: usize| -> [f32; 4] {
        let words = block(&f.consts, d.blocks.matrices, MATRIX_WORDS).and_then(|m| m.get(4 * row..4 * row + 4));
        words.map_or([0.0; 4], |w| std::array::from_fn(|c| f32::from_bits(w[c])))
    };
    // How far a row moves the texture between the frames, in its widths: by how much of what the
    // row is divided by it changed. (That is the matrix's third row, for coordinates that are
    // projected, which a sky's clouds are too; else one.) The last column counts only where there
    // is nothing else: it is how things are at the world's origin, which may be far off, and
    // changes by much there when the camera turns a little.
    let moved = |row: usize, divided_by: Option<usize>| {
        let (from, to) = (of(a, da, row), of(b, db, row));
        let by = divided_by.map_or([0.0, 0.0, 0.0, 1.0], |row| of(b, db, row));
        let columns = if by[..3].iter().any(|&v| v != 0.0) { 0..3 } else { 3..4 };
        let along: f32 = columns.clone().map(|c| (to[c] - from[c]) * by[c]).sum();
        let size: f32 = columns.map(|c| by[c] * by[c]).sum();
        if size > 0.0 { (along / size).abs() } else { 0.0 }
    };
    let flows = |row: usize| {
        let (from, to) = (of(a, da, row), of(b, db, row));
        let size = |v: &[f32; 4], w: &[f32; 4]| (0..3).map(|c| (v[c] - w[c]).powi(2)).sum::<f32>().sqrt();
        (to[3] - from[3]).abs() <= TEXTURE_FLOWS && size(&to, &from) <= size(&to, &[0.0; 4]) / 8.0
    };
    let (mut scrolling, mut by_surface, mut copied) = (0u64, 0u64, 0u64);
    for i in 0..8 {
        let Some((texgen, index)) = texture_coordinate(b, db, i) else { break };
        let rows = 7u64 << index;
        let divided_by = (texgen >> 1 & 1 != 0).then_some(index as usize + 2);
        let wrapped = || (0..2).any(|r| moved(index as usize + r, divided_by) > TEXTURE_WRAPPED);
        let same = texture_coordinate(a, da, i) == Some((texgen, index));
        if same && copies >> i & 1 != 0 {
            copied |= rows;
        } else if same && matches!(texgen >> 7 & 31, 0 | 1 | 3 | 4) && !wrapped() {
            by_surface |= rows;
        } else if same && divided_by.is_none() && (0..2).all(|r| flows(index as usize + r)) {
            by_surface |= rows;
        } else {
            scrolling |= rows;
        }
    }
    // Where the draw itself is, is always blended.
    let own = 7u64 << position_row(b, db);
    (u64::MAX << (3 * POSITION_MATRICES) & !by_surface | scrolling) & !copied & !own
}

/// The texture coordinates (a bit each) with which the draw looks up copies of the picture.
fn copy_coordinates(frame: &Frame, d: &Draw) -> u8 {
    if !d.textures.iter().any(|t| t.id & COPY_ID != 0) {
        return 0;
    }
    let Some(bp) = block(&frame.consts, d.blocks.bp, 256) else { return 0 };
    let stages = (bp[0] >> 10 & 15) + 1;
    (0..stages).fold(0, |coordinates, s| {
        // Two stages a register: the texture unit, its coordinate, whether it is looked up.
        let order = bp[0x28 + (s / 2) as usize] >> (12 * (s & 1));
        let copy = order >> 6 & 1 != 0 && d.textures[(order & 7) as usize].id & COPY_ID != 0;
        coordinates | u8::from(copy) << (order >> 3 & 7)
    })
}

/// The draw's projection: its kind and parameters.
fn projection(frame: &Frame, d: &Draw) -> Option<[u32; 7]> {
    let regs = block(&frame.consts, d.blocks.xf_regs, XF_REG_WORDS)?;
    Some(std::array::from_fn(|i| regs[PROJECTION.start + i]))
}

/// The camera most of the scene is drawn with: how it moved between two frames, and its
/// projection in each, by which the draws it applies to are known (menus and models shown in
/// them have cameras of their own).
struct View {
    motion: Motion,
    /// Other movements things seen with the same projections share, those of most things first.
    others: Vec<Motion>,
    before: [u32; 7],
    after: [u32; 7],
}

/// A draw alone of its kind in both frames: how it moved, the projection in each, and its position
/// matrix in each, as bits.
type Sample = (Motion, [u32; 7], [u32; 7], [[[u32; 4]; 3]; 2]);

impl View {
    /// Works the movement out from draws that are alone of their kind in both frames (so there
    /// is no doubt which is which): the movement most of the things seen agree on is the
    /// camera's, as most of a scene stands still. A model is drawn in as many parts as it has
    /// materials, all in one place: that is one thing, however many draws it takes.
    fn find(a: &Frame, b: &Frame, in_a: &HashMap<Key, Vec<usize>>, in_b: &HashMap<Key, Vec<usize>>) -> Option<View> {
        let mut samples = Vec::new();
        let mut alone: Vec<(usize, usize)> = in_b
            .iter()
            .filter_map(|(k, bs)| match (in_a.get(k).map(Vec::as_slice), bs.as_slice()) {
                (Some(&[i]), &[j]) => Some((i, j)),
                _ => None,
            })
            .collect();
        // The maps' order is not the same from run to run; the frame's is.
        alone.sort_unstable_by_key(|&(_, j)| j);
        let step = alone.len().div_ceil(CAMERA_SAMPLES).max(1);
        for &(i, j) in alone.iter().step_by(step) {
            let (Some(da), Some(db)) = (draw(a, i), draw(b, j)) else { continue };
            let (Some(pa), Some(pb)) = (projection(a, da), projection(b, db)) else { continue };
            if pa[6] != 0 || pb[6] != 0 {
                continue;
            }
            if let (Some(ma), Some(mb)) = (position(a, da), position(b, db))
                && let Some(motion) = Motion::between(&ma, &mb)
            {
                let places = [ma, mb].map(|m| m.map(|r| r.map(f32::to_bits)));
                samples.push((motion, pa, pb, places));
            }
        }
        // Of the movements seen, the one most things share; of those, the one of most draws.
        let mut found = Vec::new();
        for (n, s) in samples.iter().enumerate() {
            // Whatever is like one already tried has as many like it.
            if samples[..n].iter().any(|t| t.2 == s.2 && t.0.agrees(&s.0)) {
                continue;
            }
            let agreeing = samples.iter().filter(|t| t.2 == s.2 && s.0.agrees(&t.0));
            let things: HashSet<_> = agreeing.clone().map(|t| t.3).collect();
            found.push(((things.len(), agreeing.count()), s));
        }
        // (A stable sort: of as many votes, the first.)
        found.sort_by_key(|(votes, _)| std::cmp::Reverse(*votes));
        let &((_, draws), most) = found.first()?;
        // Where little stands still, in space above all, more things may drift side by side than
        // stand still. The sky tells the two apart.
        let shown = Self::shown_by_the_sky(&samples);
        if shown.is_none() && draws < CAMERA_MIN_AGREEING {
            return None;
        }
        let &(motion, before, after, _) = shown.unwrap_or(most);
        // Not one that turns further than a draw may turn and be blended: a character turned right
        // round (Mario skidding round) is put in its new place, not squashed flat on the way there
        // as its matrices blended through the turn would be.
        let blendable = |m: &Motion| m.turn_cos() >= f64::from(MIN_TURN_COS);
        let others = found
            .iter()
            .filter(|(votes, s)| votes.1 >= CAMERA_MIN_AGREEING && (s.1, s.2) == (before, after) && !s.0.agrees(&motion) && blendable(&s.0));
        let others = others.map(|(_, s)| s.0).take(OTHER_MOTIONS).collect();
        Some(View { motion, others, before, after })
    }

    /// The camera's movement as the sky gives it away. A sky is drawn around the camera, wherever
    /// that goes, so all it shows is how the camera turned, but that exactly: what turned just
    /// so, and is not around the camera itself, stands still in the world. (A sky may also turn
    /// by itself: then nothing turns with it, and this finds nothing.)
    fn shown_by_the_sky(samples: &[Sample]) -> Option<&Sample> {
        let around_camera = |s: &Sample| s.3.iter().all(|m| m.iter().all(|row| f32::from_bits(row[3]).abs() < SKY_REACH));
        let same_turn = |a: &Motion, b: &Motion| (0..3).all(|r| (0..3).all(|c| (a.0[r][c] - b.0[r][c]).abs() < SKY_TURN));
        let mut skies: Vec<&Sample> = samples.iter().filter(|s| around_camera(s)).collect();
        // Things held before the camera (a wipe, a glare) are around it too and never turn: they
        // say nothing while a sky does.
        let turning = skies.iter().any(|s| !same_turn(&s.0, &Motion::STILL));
        if turning {
            skies.retain(|s| !same_turn(&s.0, &Motion::STILL));
        }
        let still: Vec<&Sample> = samples.iter().filter(|s| !around_camera(s) && skies.iter().any(|sky| sky.2 == s.2 && same_turn(&sky.0, &s.0))).collect();
        // What turns so may still slide along. The world is many things, of a few parts each:
        // neither one thing of many parts (a character) nor some of one part (coins) is.
        let mut best: Option<(usize, &Sample)> = None;
        for (n, s) in still.iter().enumerate() {
            // Whatever is like one already tried has as many like it.
            if still[..n].iter().any(|t| t.2 == s.2 && t.0.agrees(&s.0)) {
                continue;
            }
            let agreeing = still.iter().filter(|t| t.2 == s.2 && s.0.agrees(&t.0));
            let draws = agreeing.clone().count();
            // A turn is seldom shared by chance; not turning is.
            if !turning && draws < CAMERA_MIN_AGREEING {
                continue;
            }
            let things = agreeing.map(|t| t.3).collect::<HashSet<_>>().len();
            let votes = things + draws.min(3 * things);
            if best.is_none_or(|(most, _)| votes > most) {
                best = Some((votes, s));
            }
        }
        best.map(|(_, s)| s)
    }
}

impl Pairing {
    /// Pairs the draws of frame `b` with those of the frame before it, `a`. `last` is the
    /// camera's movement up to `a`, if known: a movement that goes on is not taken for a cut.
    pub fn new(a: &Frame, b: &Frame, last: Option<&Motion>) -> Pairing {
        let draws_of = |f: &Frame, with_texture: bool, skip: &dyn Fn(usize) -> bool| -> HashMap<Key, Vec<usize>> {
            let mut map: HashMap<Key, Vec<usize>> = HashMap::default();
            for (i, c) in f.commands.iter().enumerate() {
                if let Command::Draw(d) = c
                    && !skip(i)
                {
                    map.entry(key(d, with_texture)).or_default().push(i);
                }
            }
            map
        };
        let (in_a, in_b) = (draws_of(a, true, &|_| false), draws_of(b, true, &|_| false));
        let view = View::find(a, b, &in_a, &in_b);
        let in_view = |f: &Frame, d: &Draw, is_b: bool| {
            view.as_ref().is_some_and(|v| projection(f, d).is_some_and(|p| p == if is_b { v.after } else { v.before }))
        };
        let motion = view.as_ref().map_or(Motion::STILL, |v| v.motion);
        // The movements a group may go with: the camera's, the others seen, and none at all.
        let mut motions = vec![motion];
        motions.extend(view.iter().flat_map(|v| v.others.iter().copied()));
        motions.push(Motion::STILL);

        // Pairs of command indices (a, b), and the movement each draw of `b` goes with where it
        // is not the camera's.
        let mut pairs = Vec::new();
        let mut goes_with: HashMap<usize, Motion> = HashMap::default();
        let mut pair_all = |in_a: &HashMap<Key, Vec<usize>>, in_b: &HashMap<Key, Vec<usize>>, pairs: &mut Vec<(usize, usize)>| {
            for (k, bs) in in_b {
                if let Some(as_) = in_a.get(k) {
                    let in_view_a = |d: &Draw| in_view(a, d, false);
                    let own = pair_instances(a, b, &motions, &in_view_a, as_, bs, pairs);
                    if own != motion {
                        goes_with.extend(bs.iter().map(|&j| (j, own)));
                    }
                }
            }
        };
        pair_all(&in_a, &in_b, &mut pairs);
        // What is left over may be things whose texture changed (an animated one).
        let (mut used_a, mut used_b) = (vec![false; a.commands.len()], vec![false; b.commands.len()]);
        for &(i, j) in &pairs {
            (used_a[i], used_b[j]) = (true, true);
        }
        // (Not those that had others like them to choose from and found none.)
        let settled = |f: &Frame, i: usize, others: &HashMap<Key, Vec<usize>>| draw(f, i).is_some_and(|d| others.contains_key(&key(d, true)));
        let left_a = draws_of(a, false, &|i| used_a[i] || settled(a, i, &in_b));
        let left_b = draws_of(b, false, &|j| used_b[j] || settled(b, j, &in_a));
        pair_all(&left_a, &left_b, &mut pairs);

        let mut match_of: Vec<Option<usize>> = vec![None; b.commands.len()];
        for (i, j) in pairs {
            match_of[j] = Some(i);
        }
        let mut pairing = Pairing { draws: vec![DrawJobs::default(); b.commands.len()], camera: view.as_ref().map(|v| v.motion), ..Default::default() };
        let mut jobs: HashMap<Job, Option<u32>> = HashMap::default();
        let mut bones: HashMap<(u32, u32, bool), Bones> = HashMap::default();
        let mut alone: HashMap<(u32, u64), Option<u32>> = HashMap::default();
        for (j, command) in b.commands.iter().enumerate() {
            let Command::Draw(db) = command else { continue };
            let mut job = |kind, at_a: u32, at_b: u32, keep_rows, turned| {
                let job = Job { kind, a: From::Before(at_a), b: at_b, keep_rows, turned };
                *jobs.entry(job).or_insert_with(|| {
                    if job.unchanged(a, b) {
                        return None;
                    }
                    pairing.jobs.push(job);
                    Some(pairing.jobs.len() as u32 - 1)
                })
            };
            let bb = &db.blocks;
            if let Some(da) = match_of[j].and_then(|i| draw(a, i)) {
                pairing.matched += 1;
                // Blending mixes the same matrix rows of both frames, so a draw whose matrix
                // moved to another row is not blended with the one before.
                if let (Some(ma), Some(mb)) = (position(a, da), position(b, db))
                    && position_row(a, da) == position_row(b, db)
                    // Moved by itself, or with the camera (the sky turns but does not come nearer).
                    && (continuous(&ma, &mb) || in_view(a, da, false) && continuous(&goes_with.get(&j).unwrap_or(&motion).apply(&ma), &mb))
                {
                    let ba = &da.blocks;
                    let moved_along = in_view(a, da, false).then(|| goes_with.get(&j).unwrap_or(&motion));
                    // (Draws share their matrices; those that go with another movement are few.)
                    let find = || match (block(&a.consts, ba.matrices, MATRIX_WORDS), block(&b.consts, bb.matrices, MATRIX_WORDS)) {
                        (Some(x), Some(y)) => Bones::between(x, y, moved_along),
                        _ => Bones::default(),
                    };
                    let mut moved = if goes_with.contains_key(&j) {
                        find()
                    } else {
                        *bones.entry((ba.matrices, bb.matrices, moved_along.is_some())).or_insert_with(find)
                    };
                    // The draw's own matrix was just found to have moved.
                    let own = position_row(b, db);
                    for n in [own / 3, own.div_ceil(3)].into_iter().filter(|&n| n < POSITION_MATRICES) {
                        moved.put &= !(1 << n);
                        moved.turned &= !(1 << n);
                    }
                    let put = moved.put_rows();
                    pairing.draws[j] = DrawJobs {
                        matrices: job(Kind::Matrices, ba.matrices, bb.matrices, kept_rows(a, da, b, db) | put, moved.turned),
                        normals: job(Kind::Normals, ba.normals, bb.normals, put, moved.turned),
                        lights: job(Kind::Lights, ba.lights, bb.lights, 0, 0),
                        xf_regs: job(Kind::XfRegs, ba.xf_regs, bb.xf_regs, 0, 0),
                        alone: false,
                        own: in_view(a, da, false) && moves_alone(&motion, &ma, &mb),
                    };
                    continue;
                }
                pairing.jumped += 1;
            } else {
                pairing.unmatched += 1;
            }
            pairing.draws[j].alone = true;
            // On its own: still in the world, so it moves as the camera does, or as its group. Its
            // normals and lights stay together as the later frame has them.
            let motion = goes_with.get(&j).unwrap_or(&motion);
            if *motion != Motion::STILL && in_view(b, db, true) {
                // Nothing of the frame before to blend its texture matrices with.
                let keep_rows = kept_rows(b, db, b, db);
                let mut undone = || {
                    let at = pairing.undone.len() as u32;
                    undo(&motion.reversed(), block(&b.consts, bb.matrices, MATRIX_WORDS)?, &mut pairing.undone);
                    pairing.jobs.push(Job { kind: Kind::Matrices, a: From::Undone(at), b: bb.matrices, keep_rows, turned: 0 });
                    Some(pairing.jobs.len() as u32 - 1)
                };
                // (Those sharing matrices share the camera's movement undone; one that goes with
                // a movement of its own has its own.)
                let job = if goes_with.contains_key(&j) { undone() } else { *alone.entry((bb.matrices, keep_rows)).or_insert_with(undone) };
                pairing.draws[j].matrices = job;
            }
        }
        // A cut: most of what is in both frames is somewhere else entirely, or the camera faces
        // elsewhere. A camera that goes on as fast as it went is not one.
        let turned = pairing.camera.is_some_and(|m| m.turn_cos() < MIN_CAMERA_TURN_COS);
        let goes_on = match (&pairing.camera, last) {
            (Some(now), Some(before)) => now.follows(before),
            _ => false,
        };
        if turned || !goes_on && pairing.matched >= CUT_MIN_DRAWS && pairing.far_moves(a, b, &match_of) * 2 > pairing.matched {
            pairing.cut = true;
            pairing.jobs.clear();
            pairing.draws.fill(DrawJobs::default());
        }
        pairing.turns = pairing.jobs.iter().map(|job| job.turns(a, b, &pairing.undone)).collect();
        pairing.place(b);
        pairing
    }

    /// Gives each job's block its place after `skip` words that follow the later frame's own
    /// register words, and each command's blocks with those in their places, into `out`.
    pub fn blocks_after(&self, b: &Frame, skip: usize, out: &mut Vec<Blocks>) {
        let base = (b.consts.len() + skip) as u32;
        out.clear();
        out.extend(b.commands.iter().zip(&self.draws).map(|(c, jobs)| {
            let Command::Draw(d) = c else { return Blocks::default() };
            let pick = |job: Option<u32>, own: u32| job.map_or(own, |n| base + self.starts[n as usize]);
            Blocks {
                matrices: pick(jobs.matrices, d.blocks.matrices),
                normals: pick(jobs.normals, d.blocks.normals),
                lights: pick(jobs.lights, d.blocks.lights),
                xf_regs: pick(jobs.xf_regs, d.blocks.xf_regs),
                ..d.blocks
            }
        }));
    }

    /// Works out once where the blended blocks go: right after the later frame's own words.
    fn place(&mut self, b: &Frame) {
        let mut next = 0;
        self.starts = self
            .jobs
            .iter()
            .map(|job| {
                let at = next;
                next += job.len() as u32;
                at
            })
            .collect();
        self.words = next as usize;
        let mut blocks = Vec::new();
        self.blocks_after(b, 0, &mut blocks);
        self.blocks = blocks;
    }

    /// How many register words the blended blocks take (see [`Pairing::fill`]).
    pub fn words(&self) -> usize {
        self.words
    }

    /// Each command's blocks in a picture between the two frames: the blended ones where
    /// [`Pairing::fill`] puts them, after the later frame's own register words.
    pub fn blocks(&self) -> &[Blocks] {
        &self.blocks
    }

    /// Word `at` of what [`Pairing::fill`] writes, worked out alone (none past the end).
    pub fn word(&self, a: &Frame, b: &Frame, t: f32, at: usize) -> Option<u32> {
        let at = u32::try_from(at).ok()?;
        let j = self.starts.partition_point(|&start| start <= at).checked_sub(1)?;
        let job = self.jobs.get(j)?;
        job.word(a, b, &self.undone, &self.turns[j], t, (at - self.starts[j]) as usize)
    }

    /// Writes the blocks of frame `b` blended a share `t` of the way from frame `a` into `out`,
    /// which is [`Pairing::words`] long and follows `b`'s own register words. Every word is
    /// written once, in order, and none is read: `out` may be the GPU's memory.
    pub fn fill(&self, a: &Frame, b: &Frame, t: f32, out: &mut [u32]) {
        let mut rest = out;
        for (job, turns) in self.jobs.iter().zip(&self.turns) {
            let (here, after) = rest.split_at_mut(job.len());
            job.fill(a, b, &self.undone, turns, t, here);
            rest = after;
        }
    }

    /// As [`Pairing::fill`], for the picture shown before, whose blocks only its motion vectors
    /// read: of those, the position matrices and the projection (`clip_position_before` in the
    /// shader). Its normal and light blocks are not worked out, and their words are left as
    /// they were.
    pub fn fill_for_motion(&self, a: &Frame, b: &Frame, t: f32, out: &mut [u32]) {
        let mut rest = out;
        for (job, turns) in self.jobs.iter().zip(&self.turns) {
            let (here, after) = rest.split_at_mut(job.len());
            if matches!(job.kind, Kind::Matrices | Kind::XfRegs) {
                job.fill(a, b, &self.undone, turns, t, here);
            }
            rest = after;
        }
    }

    /// The two frames have next to nothing in common, though the later one is a whole scene: a warp to
    /// another galaxy, where there is too little to judge a [`Pairing::cut`] by.
    pub fn elsewhere(&self) -> bool {
        self.matched < CUT_MIN_DRAWS && self.unmatched >= 4 * CUT_MIN_DRAWS
    }

    /// How many matched draws are, in view, too far from where they were to have moved there.
    fn far_moves(&self, a: &Frame, b: &Frame, match_of: &[Option<usize>]) -> usize {
        match_of
            .iter()
            .enumerate()
            .filter_map(|(j, i)| Some((draw(a, (*i)?)?, draw(b, j)?)))
            .filter(|(da, db)| match (position(a, da), position(b, db)) {
                (Some(ma), Some(mb)) => !continuous(&ma, &mb),
                _ => true,
            })
            .count()
    }

    /// The blocks of frame `b` blended a share `t` (0 to 1) of the way from frame `a`: the
    /// blended blocks go in `extra`, to follow `b`'s own register words, and each command's
    /// blocks in `blocks`. (The tests' way: drawing writes them where they go, [`Between`].)
    #[cfg(test)]
    pub fn blend(&self, a: &Frame, b: &Frame, t: f32, extra: &mut Vec<u32>, blocks: &mut Vec<Blocks>) {
        extra.clear();
        self.blend_more(a, b, t, extra, blocks);
    }

    /// As [`Pairing::blend`], with the blended blocks put after the words `extra` has already
    /// (which follow `b`'s own): for the motion vectors of a picture, the blocks of the picture
    /// shown before it, beside its own. `t` may be below 0, before `a`: a picture shown between
    /// the frame before `a` and `a` is about there, as things move on as they were moving.
    #[cfg(test)]
    pub fn blend_more(&self, a: &Frame, b: &Frame, t: f32, extra: &mut Vec<u32>, blocks: &mut Vec<Blocks>) {
        // (Each block's place counts the words `extra` holds already.)
        let skip = extra.len();
        extra.resize(skip + self.words, 0);
        self.fill(a, b, t, &mut extra[skip..]);
        self.blocks_after(b, skip, blocks);
    }
}

/// A picture of frame `current` for the renderer to draw, paired with frame `before`: drawn a
/// share `t` of the way from `before` (`None`: as the game made it), and with motion vectors, a
/// share `shown` of the way, where the picture shown before it was. The blended blocks are
/// written straight into the GPU's memory: the picture's own first, then those of the picture
/// shown before (whose blocks [`Between::shown_blocks`] gives; of those only the ones its
/// motion vectors read, see [`Pairing::fill_for_motion`]).
pub struct Between<'a> {
    pub pairing: &'a Pairing,
    pub before: &'a Frame,
    pub current: &'a Frame,
    pub t: Option<f32>,
    pub shown: Option<f32>,
}

impl Between<'_> {
    /// For motion vectors: each command's blocks in the picture shown before, into `out`. Where
    /// that was of the frame before, a draw that is on its own was not where its blocks say (it
    /// is drawn at its new place from the first picture on): [`Blocks::motion`] is 1 for it.
    ///
    /// [`Blocks::motion`] has bit 1 too for a draw that moves on its own ([`DrawJobs::own`]):
    /// what is seen through or added on keeps the motion of what it is over, and so it is told
    /// apart, to be taken from the picture drawn where it is now (`motion_out` in `uber.wgsl`).
    pub fn shown_blocks(&self, out: &mut Vec<Blocks>) {
        let skip = if self.t.is_some() { self.pairing.words() } else { 0 };
        self.pairing.blocks_after(self.current, skip, out);
        let first = self.shown.is_some_and(|shown| shown <= 0.0);
        for (blocks, draw) in out.iter_mut().zip(&self.pairing.draws) {
            blocks.motion = u32::from(first && draw.alone) | u32::from(draw.own) << 1;
        }
    }
}

impl crate::renderer::Blend for Between<'_> {
    fn words(&self) -> usize {
        self.pairing.words() * (usize::from(self.t.is_some()) + usize::from(self.shown.is_some()))
    }

    fn fill(&self, out: &mut [u32]) {
        let (now, shown) = out.split_at_mut(if self.t.is_some() { self.pairing.words() } else { 0 });
        if let Some(t) = self.t {
            self.pairing.fill(self.before, self.current, t, now);
        }
        if let Some(t) = self.shown {
            self.pairing.fill_for_motion(self.before, self.current, t, shown);
        }
    }

    fn layout(&self) -> u32 {
        u32::from(self.t.is_some()) | u32::from(self.shown.is_some()) << 1 | u32::from(self.shown.is_some_and(|shown| shown <= 0.0)) << 2
    }

    fn blocks(&self) -> &[Blocks] {
        // (None: each draw's own.)
        if self.t.is_some() { self.pairing.blocks() } else { &[] }
    }

    fn word(&self, at: usize) -> Option<u32> {
        let now = if self.t.is_some() { self.pairing.words() } else { 0 };
        match (self.t, self.shown) {
            (Some(t), _) if at < now => self.pairing.word(self.before, self.current, t, at),
            (_, Some(t)) => self.pairing.word(self.before, self.current, t, at - now),
            _ => None,
        }
    }
}

impl Job {
    fn len(&self) -> usize {
        match self.kind {
            Kind::Matrices => MATRIX_WORDS,
            Kind::Normals => NORMAL_WORDS,
            Kind::Lights => LIGHT_WORDS,
            Kind::XfRegs => XF_REG_WORDS,
        }
    }

    /// Words the job blends (the others are the later frame's), given the block's words in the
    /// two frames.
    fn blends(&self, word: usize, x: &[u32], y: &[u32]) -> bool {
        match self.kind {
            Kind::Matrices => self.keep_rows >> (word / 4) & 1 == 0,
            Kind::Normals => self.keep_rows >> (word / 3) & 1 == 0,
            // A light of another colour in the same place is another light.
            Kind::Lights => LIGHT_PLACEMENT.contains(&(word % 16)) && x[word / 16 * 16 + LIGHT_COLOR] == y[word / 16 * 16 + LIGHT_COLOR],
            Kind::XfRegs => PROJECTION.contains(&word),
        }
    }

    /// The block's words in the frame before and in the later one.
    fn words<'a>(&self, a: &'a Frame, b: &'a Frame, undone: &'a [u32]) -> Option<(&'a [u32], &'a [u32])> {
        let x = match self.a {
            From::Before(at) => block(&a.consts, at, self.len()),
            From::Undone(at) => block(undone, at, self.len()),
        };
        Some((x?, block(&b.consts, self.b, self.len())?))
    }

    /// Nothing to blend: the words are the same, or (projections) of different kinds.
    fn unchanged(&self, a: &Frame, b: &Frame) -> bool {
        let Some((x, y)) = self.words(a, b, &[]) else { return true };
        if self.kind == Kind::XfRegs && x[PROJECTION_TYPE] != y[PROJECTION_TYPE] {
            return true;
        }
        (0..self.len()).all(|w| !self.blends(w, x, y) || x[w] == y[w])
    }

    /// The turn of each bone the job turns, by its number (none for the others, and where its
    /// block cannot be read): found once for the pair of frames, and used for every picture between.
    fn turns(&self, a: &Frame, b: &Frame, undone: &[u32]) -> Vec<Option<Turn>> {
        let Some((x, y)) = self.words(a, b, undone).filter(|_| self.turned != 0) else { return Vec::new() };
        let width = if self.kind == Kind::Normals { 3 } else { 4 };
        (0..POSITION_MATRICES).map(|n| if self.turned >> n & 1 != 0 { Turn::between(&slot_rows(x, n, width), &slot_rows(y, n, width)) } else { None }).collect()
    }

    /// Word `w` of the block, blended (see [`Job::fill`], which writes the same).
    fn word(&self, a: &Frame, b: &Frame, undone: &[u32], turns: &[Option<Turn>], t: f32, w: usize) -> Option<u32> {
        if w >= self.len() {
            return None;
        }
        let Some((x, y)) = self.words(a, b, undone) else { return Some(0) };
        if !self.blends(w, x, y) {
            return Some(y[w]);
        }
        let width = if self.kind == Kind::Normals { 3 } else { 4 };
        let n = w / (3 * width);
        if n < POSITION_MATRICES && self.turned >> n & 1 != 0 {
            return Some(turned_rows(turns.get(n).and_then(Option::as_ref), y, n, width, t)[w / width % 3][w % width].to_bits());
        }
        Some(mix(x[w], y[w], t))
    }

    /// Writes the block, blended, into `out`, which is as long as the block: each word once, in
    /// order, none read (see [`Pairing::fill`]).
    fn fill(&self, a: &Frame, b: &Frame, undone: &[u32], turns: &[Option<Turn>], t: f32, out: &mut [u32]) {
        let Some((x, y)) = self.words(a, b, undone) else {
            // Checked when the job was made; keep the layout whole regardless.
            out.fill(0);
            return;
        };
        match self.kind {
            // Thousands of matrices are blended for every picture shown: the whole block at once
            // (see `blend_block`). The rows kept are the later frame's.
            Kind::Matrices => {
                if let (Ok(out), Ok(x), Ok(y)) = (out.try_into(), x.try_into(), y.try_into()) {
                    blend_block::<MATRIX_WORDS, 4>(out, x, y, self.keep_rows, self.turned, turns, t);
                }
            }
            Kind::Normals => {
                if let (Ok(out), Ok(x), Ok(y)) = (out.try_into(), x.try_into(), y.try_into()) {
                    blend_block::<NORMAL_WORDS, 3>(out, x, y, self.keep_rows, self.turned, turns, t);
                }
            }
            Kind::Lights | Kind::XfRegs => {
                for w in 0..self.len() {
                    out[w] = if self.blends(w, x, y) { mix(x[w], y[w], t) } else { y[w] };
                }
            }
        }
    }
}

/// Appends a matrix block with its position matrices as they were before the camera's movement
/// (which `back` undoes).
fn undo(back: &Motion, matrices: &[u32], out: &mut Vec<u32>) {
    let start = out.len();
    out.extend(matrices);
    for n in 0..POSITION_MATRICES {
        let rows: Rows = std::array::from_fn(|r| std::array::from_fn(|c| f32::from_bits(matrices[(3 * n + r) * 4 + c])));
        for (r, row) in back.apply(&rows).iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                out[start + (3 * n + r) * 4 + c] = v.to_bits();
            }
        }
    }
}

/// A block of matrices with rows of `WIDTH` words blended by `t`, the matrices of `turned` (a bit
/// each) turned instead, the rows set in `keep` taken from `y` as they are: the whole block worked
/// out in a buffer of its own, several words at a time (the same arithmetic as [`mix`], word for
/// word), then written out once, in order.
fn blend_block<const WORDS: usize, const WIDTH: usize>(out: &mut [u32; WORDS], x: &[u32; WORDS], y: &[u32; WORDS], keep: u64, turned: u16, turns: &[Option<Turn>], t: f32) {
    let mut mixed = [0u32; WORDS];
    for ((m, &x), &y) in mixed.iter_mut().zip(x).zip(y) {
        *m = mix(x, y, t);
    }
    if turned != 0 {
        turn_slots(&mut mixed, y, turned, turns, WIDTH, t);
    }
    let mut rows = keep;
    while rows != 0 {
        let r = rows.trailing_zeros() as usize;
        mixed[WIDTH * r..WIDTH * r + WIDTH].copy_from_slice(&y[WIDTH * r..WIDTH * r + WIDTH]);
        rows &= rows - 1;
    }
    *out = mixed;
}

/// `a` to `b` (f32 bits) by `t`; the later value where either is not a number.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    if x.is_finite() && y.is_finite() { (x + (y - x) * t).to_bits() } else { b }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sb4_gx::frame::{RenderState, TextureBinding};

    /// A frame of draws from display-list commands `sources`, each with its own position
    /// matrix in row 0 translated by `x`. (The window's tests use it too.)
    pub(crate) fn frame(draws: &[(u32, f32)]) -> Frame {
        let mut f = Frame::default();
        // Normals and lights, the same for every draw.
        f.consts.resize(NORMAL_WORDS + LIGHT_WORDS, 0);
        let (normals, lights) = (0, NORMAL_WORDS as u32);
        for &(source, x) in draws {
            let matrices = f.consts.len() as u32;
            let mut m = vec![0u32; MATRIX_WORDS];
            for r in 0..3 {
                m[r * 4 + r] = 1.0f32.to_bits();
            }
            m[3] = x.to_bits();
            // A texture matrix in rows 30–32, translated by x too.
            m[30 * 4 + 3] = x.to_bits();
            f.consts.extend(m);
            let xf_regs = f.consts.len() as u32;
            let mut regs = vec![0u32; XF_REG_WORDS];
            regs[MATRIX_INDEX_A] = 30 << 6;
            regs[TEXGEN_COUNT] = 1;
            regs[TEXGENS] = 5 << 7;
            regs[PROJECTION.start] = 1.0f32.to_bits();
            f.consts.extend(regs);
            let blocks = Blocks { matrices, normals, lights, xf_regs, ..Default::default() };
            f.commands.push(Command::Draw(Draw {
                source,
                topology: Topology::Triangles,
                first_index: 0,
                index_count: 3,
                blocks,
                state: RenderState::default(),
                textures: [TextureBinding::default(); 8],
                geometry: 0,
                six_bits: false,
            }));
        }
        f
    }

    #[test]
    fn what_the_camera_takes_along_does_not_move_on_its_own_and_a_drop_of_lava_does() {
        // The camera turned 5° about the up axis and came 30 units closer.
        let (c, s) = (5f64.to_radians().cos(), 5f64.to_radians().sin());
        let camera = Motion([[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 30.0]]);
        let at = |x: f32, y: f32, z: f32| -> Rows { [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]] };
        // A rock 800 units off, standing still: where the camera's movement puts it.
        let rock = at(100.0, -50.0, -800.0);
        assert!(!moves_alone(&camera, &rock, &camera.apply(&rock)));
        // The sky, which goes with the eye: its turn alone.
        let sky = at(0.0, 0.0, 0.0);
        let turn = Motion([[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]]);
        assert!(!moves_alone(&camera, &sky, &turn.apply(&sky)));
        // A drop of lava flying up 20 units a frame.
        let mut flown = camera.apply(&rock);
        flown[1][3] += 20.0;
        assert!(moves_alone(&camera, &rock, &flown));
        // Not a plume of smoke that grows where it is.
        let mut grown = camera.apply(&rock);
        for row in &mut grown {
            for v in &mut row[..3] {
                *v *= 1.1;
            }
        }
        assert!(!moves_alone(&camera, &rock, &grown));
    }
    /// A model drawn in many parts is one thing: however many, it is not taken for the camera.
    #[test]
    fn a_character_of_many_parts_is_not_the_camera() {
        let scene = |character: f32| {
            let mut draws: Vec<(u32, f32)> = (0..4).map(|i| (0x1000 + i, 100.0 * i as f32)).collect();
            draws.extend((0..12).map(|part| (0x2000 + part, character)));
            draws
        };
        let a = frame(&scene(0.0));
        // Beside the character, something born this frame that stands still.
        let mut draws = scene(30.0);
        draws.push((0x3000, 50.0));
        let b = frame(&draws);
        let pairing = Pairing::new(&a, &b, None);
        assert_eq!(pairing.camera, Some(Motion::STILL));
        assert_eq!(blended_x(&pairing, &a, &b, 0.0).last().unwrap().0, 50.0);
    }

    /// Things in a row along any axis are paired without comparing each with each.
    #[test]
    fn places_are_searched_along_their_longest_axis() {
        for axis in 0..3 {
            let at = |k: usize| Place { at: std::array::from_fn(|c| if c == axis { 3.0 * k as f32 } else { 7.0 }), shape: [1.0; 9] };
            let places = Places::new((0..100).map(|k| Some(at(k))));
            assert_eq!(places.axis, axis);
            let mut near = at(40);
            near.at[axis] += 1.0;
            assert_eq!(places.nearest(near, 0), Some(40));
        }
    }

    fn blended_x(pairing: &Pairing, a: &Frame, b: &Frame, t: f32) -> Vec<(f32, f32)> {
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        pairing.blend(a, b, t, &mut extra, &mut blocks);
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        blocks
            .iter()
            .map(|bl| (f32::from_bits(consts[bl.matrices as usize + 3]), f32::from_bits(consts[bl.matrices as usize + 30 * 4 + 3])))
            .collect()
    }

    #[test]
    fn matched_draws_move_part_of_the_way() {
        let a = frame(&[(0x100, 0.0), (0x200, 10.0)]);
        let b = frame(&[(0x100, 4.0), (0x200, 10.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!((p.matched, p.jumped, p.cut), (2, 0, false));
        // The texture matrix stays the later frame's; the draw that did not move needs nothing.
        assert_eq!(blended_x(&p, &a, &b, 0.25), vec![(1.0, 4.0), (10.0, 10.0)]);
        assert_eq!(p.jobs.len(), 1);
    }

    /// The picture shown before, for motion vectors: its blocks follow this picture's own words
    /// and read as they would alone, and a picture between the frame before `a` and `a` is
    /// about where things were going.
    #[test]
    fn the_picture_before_blends_after_this_ones_words() {
        let a = frame(&[(0x100, 0.0), (0x200, 10.0)]);
        let b = frame(&[(0x100, 4.0), (0x200, 10.0)]);
        let p = Pairing::new(&a, &b, None);
        let (mut extra, mut now, mut before) = (Vec::new(), Vec::new(), Vec::new());
        p.blend(&a, &b, 0.75, &mut extra, &mut now);
        let own = extra.len();
        p.blend_more(&a, &b, -0.5, &mut extra, &mut before);
        assert_eq!(extra.len(), 2 * own);
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        let x = |blocks: &[Blocks]| blocks.iter().map(|bl| f32::from_bits(consts[bl.matrices as usize + 3])).collect::<Vec<_>>();
        assert_eq!(x(&now), vec![3.0, 10.0]);
        assert_eq!(x(&before), vec![-2.0, 10.0]);
        // As it would be alone.
        assert_eq!(blended_x(&p, &a, &b, -0.5).iter().map(|v| v.0).collect::<Vec<_>>(), x(&before));
    }

    /// The picture shown before is worked out only as far as its motion vectors read: its
    /// matrices and transform registers as in full, its normals and lights left as they were.
    #[test]
    fn the_picture_before_is_worked_out_for_its_motion_alone() {
        let a = frame(&[(0x100, 0.0), (0x200, 10.0)]);
        let mut b = frame(&[(0x100, 4.0), (0x200, 10.0)]);
        // The normals turn, a light moves, and the camera zooms.
        b.consts[0] = 0.5f32.to_bits();
        b.consts[NORMAL_WORDS + LIGHT_PLACEMENT.start] = 3.0f32.to_bits();
        for c in &b.commands {
            let Command::Draw(d) = c else { unreachable!() };
            b.consts[d.blocks.xf_regs as usize + PROJECTION.start] = 1.25f32.to_bits();
        }
        let p = Pairing::new(&a, &b, None);
        for kind in [Kind::Matrices, Kind::Normals, Kind::Lights, Kind::XfRegs] {
            assert!(p.jobs.iter().any(|j| j.kind == kind));
        }
        let mut full = vec![0u32; p.words()];
        p.fill(&a, &b, -0.5, &mut full);
        let mut motion = vec![0xDEAD_BEEF; p.words()];
        p.fill_for_motion(&a, &b, -0.5, &mut motion);
        let mut at = 0;
        for job in &p.jobs {
            let words = at..at + job.len();
            if matches!(job.kind, Kind::Matrices | Kind::XfRegs) {
                assert_eq!(motion[words.clone()], full[words]);
            } else {
                assert!(motion[words].iter().all(|&w| w == 0xDEAD_BEEF));
            }
            at += job.len();
        }
        assert_eq!(at, p.words());
    }

    /// The renderer works out a frame's materials once and keeps them for the pictures between
    /// game frames (`Renderer::material`): of the transform registers, blending may change the
    /// projection's six values and nothing else.
    #[test]
    fn of_the_transform_registers_only_the_projections_values_are_blended() {
        let scene = |projection: f32, x: f32| {
            let mut f = frame(&[(0x100, x), (0x200, 10.0)]);
            for c in &f.commands {
                let Command::Draw(d) = c else { unreachable!() };
                let regs = &mut f.consts[d.blocks.xf_regs as usize..][..XF_REG_WORDS];
                for (n, word) in regs.iter_mut().enumerate() {
                    // Every register a number that could be blended, and other in each frame.
                    *word = if n == PROJECTION_TYPE || n == TEXGEN_COUNT { *word } else { (projection + n as f32).to_bits() };
                }
            }
            f
        };
        let (a, b) = (scene(1.0, 0.0), scene(3.0, 4.0));
        let p = Pairing::new(&a, &b, None);
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        p.blend(&a, &b, 0.5, &mut extra, &mut blocks);
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        let mut moved = 0;
        for (c, blended) in b.commands.iter().zip(&blocks) {
            let Command::Draw(d) = c else { unreachable!() };
            assert_eq!(blended.bp, d.blocks.bp);
            let own = &b.consts[d.blocks.xf_regs as usize..][..XF_REG_WORDS];
            let drawn = &consts[blended.xf_regs as usize..][..XF_REG_WORDS];
            for n in 0..XF_REG_WORDS {
                if PROJECTION.contains(&n) {
                    assert_eq!(f32::from_bits(drawn[n]), 2.0 + n as f32);
                    moved += 1;
                } else {
                    assert_eq!(drawn[n], own[n], "register {n:#x}");
                }
            }
        }
        assert_eq!(moved, 2 * PROJECTION.len());
        // Written straight to the GPU's memory, the same words and blocks; and each word alone
        // (for the renderer's camera) the same as written.
        let mut direct = vec![0xDEAD_BEEF; p.words()];
        p.fill(&a, &b, 0.5, &mut direct);
        assert_eq!(direct, extra);
        assert_eq!(p.blocks(), &blocks[..]);
        let alone: Vec<u32> = (0..p.words()).map(|at| p.word(&a, &b, 0.5, at).unwrap()).collect();
        assert_eq!(alone, direct);
        assert_eq!(p.word(&a, &b, 0.5, p.words()), None);
    }

    #[test]
    fn instances_pair_with_the_nearest() {
        // Three coins from one display list; the first one was collected.
        let a = frame(&[(0x100, 0.0), (0x100, 100.0), (0x100, 200.0)]);
        let b = frame(&[(0x100, 102.0), (0x100, 202.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!(blended_x(&p, &a, &b, 0.5).iter().map(|v| v.0).collect::<Vec<_>>(), vec![101.0, 201.0]);
    }

    #[test]
    fn particle_lists_that_shift_along_pair_by_place() {
        // The oldest went, a new one came at the end: same count, every one a place along.
        let a = frame(&[(0x100, 0.0), (0x100, 1000.0), (0x100, 2000.0), (0x100, 3000.0)]);
        let b = frame(&[(0x100, 1002.0), (0x100, 2002.0), (0x100, 3002.0), (0x100, 9000.0)]);
        let p = Pairing::new(&a, &b, None);
        // The new one is nearest the last old one, but that one is nearer its own successor.
        assert_eq!((p.matched, p.jumped), (3, 0));
        assert_eq!(blended_x(&p, &a, &b, 0.5).iter().map(|v| v.0).collect::<Vec<_>>(), vec![1001.0, 2001.0, 3001.0, 9000.0]);
    }

    #[test]
    fn a_new_instance_does_not_take_a_gone_ones_place() {
        // A puff vanished at 0 and another appeared at 60, nearer it than anything else.
        let a = frame(&[(0x100, 0.0), (0x100, 100.0)]);
        let b = frame(&[(0x100, 101.0), (0x100, 60.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!(blended_x(&p, &a, &b, 0.5).iter().map(|v| v.0).collect::<Vec<_>>(), vec![100.5, 60.0]);
        // Passes of one model in one place pair in order.
        let a = frame(&[(0x100, 5.0), (0x100, 5.0)]);
        let b = frame(&[(0x100, 7.0), (0x100, 7.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!(p.matched, 2);
    }

    #[test]
    fn reordered_instances_pair_by_place() {
        // Sorted back to front one frame, front to back the next.
        let a = frame(&[(0x100, 0.0), (0x100, 10.0), (0x100, 20.0), (0x100, 30.0)]);
        let b = frame(&[(0x100, 31.0), (0x100, 21.0), (0x100, 11.0), (0x100, 1.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!(blended_x(&p, &a, &b, 0.5).iter().map(|v| v.0).collect::<Vec<_>>(), vec![30.5, 20.5, 10.5, 0.5]);
    }

    #[test]
    fn jumps_are_not_blended_and_many_are_a_cut() {
        let a = frame(&[(0x100, 0.0), (0x200, 0.0)]);
        let b = frame(&[(0x100, 5000.0), (0x200, 1.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!((p.matched, p.jumped, p.cut), (2, 1, false));
        assert_eq!(blended_x(&p, &a, &b, 0.5).iter().map(|v| v.0).collect::<Vec<_>>(), vec![5000.0, 0.5]);

        let many: Vec<(u32, f32)> = (0..20).map(|i| (0x100 + i, 0.0)).collect();
        let moved: Vec<(u32, f32)> = (0..20).map(|i| (0x100 + i, if i < 15 { 9000.0 } else { 1.0 })).collect();
        let (a, b) = (frame(&many), frame(&moved));
        let p = Pairing::new(&a, &b, None);
        assert!(p.cut);
        assert!(blended_x(&p, &a, &b, 0.5).iter().all(|v| v.0 == 9000.0 || v.0 == 1.0));
    }

    #[test]
    fn unmatched_draws_and_bad_numbers_stay_as_they_are() {
        let a = frame(&[(0x100, f32::NAN)]);
        let b = frame(&[(0x100, 3.0), (0x300, 7.0)]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!(blended_x(&p, &a, &b, 0.5).iter().map(|v| v.0).collect::<Vec<_>>(), vec![3.0, 7.0]);
        assert_eq!(mix(f32::INFINITY.to_bits(), 2.0f32.to_bits(), 0.5), 2.0f32.to_bits());
    }

    /// A camera at (`x`, 0, `z`) turned by `turn` about the vertical, as the rows of its view.
    fn camera(x: f32, z: f32, turn: f32) -> Rows {
        let (s, c) = turn.sin_cos();
        [[c, 0.0, -s, -(c * x - s * z)], [0.0, 1.0, 0.0, 0.0], [s, 0.0, c, -(s * x + c * z)]]
    }

    /// A frame of things in the world at (x, z), each seen through `view`: (source, texture, place).
    fn seen(view: &Rows, things: &[(u32, u64, [f32; 2])]) -> Frame {
        let mut f = frame(&things.iter().map(|t| (t.0, 0.0)).collect::<Vec<_>>());
        for (command, &(_, texture, [x, z])) in f.commands.iter_mut().zip(things) {
            let Command::Draw(d) = command else { unreachable!() };
            d.textures[0].id = texture;
            let at = d.blocks.matrices as usize;
            for r in 0..3 {
                let row = [view[r][0], view[r][1], view[r][2], view[r][0] * x + view[r][2] * z + view[r][3]];
                for (c, v) in row.iter().enumerate() {
                    f.consts[at + r * 4 + c] = v.to_bits();
                }
            }
        }
        f
    }

    /// Where each draw of `b` is in the world, seen through `view`, when drawn at `t`.
    fn places_at(p: &Pairing, a: &Frame, b: &Frame, t: f32) -> Vec<[f32; 3]> {
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        p.blend(a, b, t, &mut extra, &mut blocks);
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        blocks.iter().map(|bl| std::array::from_fn(|r| f32::from_bits(consts[bl.matrices as usize + r * 4 + 3]))).collect()
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        length([a[0] - b[0], a[1] - b[1], a[2] - b[2]]) < 0.1
    }

    /// The world map zooms away as a copy of the picture on a sheet before the camera, by its
    /// texture matrix: it grows from where it was. A texture that scrolls over it does not.
    #[test]
    fn a_copy_of_the_picture_is_placed_part_of_the_way_too() {
        let sheet = |x: f32, texture: u64| {
            let mut f = frame(&[(0x1000, 0.0), (0x2000, 0.0)]);
            let bp = f.consts.len() as u32;
            let mut regs = vec![0u32; 256];
            // One stage, which looks texture 0 up with coordinate 0.
            regs[0x28] = 1 << 6;
            f.consts.extend(regs);
            let Command::Draw(d) = &mut f.commands[1] else { unreachable!() };
            d.blocks.bp = bp;
            d.textures[0].id = texture;
            let matrices = d.blocks.matrices as usize;
            f.consts[matrices + 30 * 4 + 3] = x.to_bits();
            f
        };
        let placed = |texture: u64| {
            let (a, b) = (sheet(0.5, texture), sheet(0.7, texture));
            let (mut extra, mut blocks) = (Vec::new(), Vec::new());
            Pairing::new(&a, &b, None).blend(&a, &b, 0.25, &mut extra, &mut blocks);
            let at = blocks[1].matrices as usize + 30 * 4 + 3;
            f32::from_bits(b.consts.get(at).copied().unwrap_or_else(|| extra[at - b.consts.len()]))
        };
        assert!((placed(COPY_ID | 7) - 0.55).abs() < 1e-6);
        assert_eq!(placed(7), 0.7);
    }

    /// The shine on something that turns is placed by its normals: it turns with it, not ahead of
    /// it. Light cast on the ground that wraps around is the later frame's.
    #[test]
    fn a_shine_turns_with_what_it_is_on() {
        let shiny = |x: f32, texgen: u32| {
            let mut f = frame(&[(0x1000, 0.0), (0x2000, 0.0)]);
            let Command::Draw(d) = &f.commands[1] else { unreachable!() };
            let (matrices, regs) = (d.blocks.matrices as usize, d.blocks.xf_regs as usize);
            f.consts[matrices + 30 * 4 + 3] = x.to_bits();
            f.consts[regs + TEXGENS] = texgen;
            f
        };
        let placed = |from: f32, to: f32, texgen: u32| {
            let (a, b) = (shiny(from, texgen), shiny(to, texgen));
            let (mut extra, mut blocks) = (Vec::new(), Vec::new());
            Pairing::new(&a, &b, None).blend(&a, &b, 0.5, &mut extra, &mut blocks);
            let at = blocks[1].matrices as usize + 30 * 4 + 3;
            f32::from_bits(b.consts.get(at).copied().unwrap_or_else(|| extra[at - b.consts.len()]))
        };
        let (position, normal, own) = (0, 1 << 7, 5 << 7);
        assert!((placed(0.2, 0.4, normal) - 0.3).abs() < 1e-6);
        assert!((placed(0.2, 0.4, position) - 0.3).abs() < 1e-6);
        assert_eq!(placed(0.95, 0.05, position), 0.05);
        // A texture that flows over its surface does so in between too; one that starts over, or
        // goes on to another of its pictures, does not.
        assert!((placed(0.20, 0.21, own) - 0.205).abs() < 1e-6);
        assert_eq!(placed(0.995, 0.005, own), 0.005);
        assert_eq!(placed(0.2, 0.4, own), 0.4);
        // A projection's numbers are not texture widths.
        assert!((placed(1500.0, 1510.0, position | 2) - 1505.0).abs() < 1e-3);
        // What the frame before put in those rows for something else is not blended with.
        let (a, b) = (shiny(0.2, own), shiny(0.4, normal));
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        Pairing::new(&a, &b, None).blend(&a, &b, 0.5, &mut extra, &mut blocks);
        let at = blocks[1].matrices as usize + 30 * 4 + 3;
        assert_eq!(f32::from_bits(b.consts.get(at).copied().unwrap_or_else(|| extra[at - b.consts.len()])), 0.4);
    }

    /// The clouds of a sky drift over it, projected, and start over after some minutes: they do
    /// not sweep back over the whole sky in the one step where they do.
    #[test]
    fn clouds_that_start_over_do_not_sweep_back() {
        let sky = |x: f32, scale: f32, by: [f32; 4]| {
            let mut f = frame(&[(0x1000, 0.0), (0x2000, 0.0)]);
            let Command::Draw(d) = &f.commands[1] else { unreachable!() };
            let (matrices, regs) = (d.blocks.matrices as usize, d.blocks.xf_regs as usize);
            // Across, the drift times what the coordinates are divided by.
            for c in 0..4 {
                f.consts[matrices + 30 * 4 + c] = (if c == 0 { scale } else { 0.0 } + x * by[c]).to_bits();
                f.consts[matrices + 32 * 4 + c] = by[c].to_bits();
            }
            // From the position, divided by the third row.
            f.consts[regs + TEXGENS] = 2;
            f
        };
        let placed = |from: f32, to: f32, by: [f32; 4]| {
            let (a, b) = (sky(from, 0.001, by), sky(to, 0.001, by));
            let (mut extra, mut blocks) = (Vec::new(), Vec::new());
            Pairing::new(&a, &b, None).blend(&a, &b, 0.5, &mut extra, &mut blocks);
            let at = blocks[1].matrices as usize + 30 * 4 + 3;
            f32::from_bits(b.consts.get(at).copied().unwrap_or_else(|| extra[at - b.consts.len()])) / by[3]
        };
        for by in [[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, -1.0, 3000.0]] {
            assert!((placed(0.20, 0.21, by) - 0.205).abs() < 1e-4, "they drift");
            assert!((placed(0.9998, 0.0001, by) - 0.0001).abs() < 1e-4, "and start over");
        }
    }

    /// A shine projected from the camera onto a slide 16 000 from the world's origin, as the camera
    /// turns by three degrees (both frames' numbers are the game's): it goes along.
    #[test]
    fn a_shine_far_from_the_origin_has_not_started_over() {
        let slide = |rows: [[f32; 4]; 3]| {
            let mut f = frame(&[(0x1000, 0.0), (0x2000, 0.0)]);
            let Command::Draw(d) = &f.commands[1] else { unreachable!() };
            let (matrices, regs) = (d.blocks.matrices as usize, d.blocks.xf_regs as usize);
            for (i, v) in rows.iter().flatten().enumerate() {
                f.consts[matrices + 30 * 4 + i] = v.to_bits();
            }
            f.consts[regs + TEXGENS] = 6;
            f
        };
        let a = slide([[0.1977, -0.22, 0.01135, 2591.0], [-3.051, -2.14, -1.586, 1020.0], [0.5983, -0.5743, 0.5587, 129.1]]);
        let b = slide([[0.1972, -0.2196, 0.02202, 2429.0], [-2.957, -2.147, -1.745, 4212.0], [0.5689, -0.5727, 0.5902, -601.5]]);
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        Pairing::new(&a, &b, None).blend(&a, &b, 0.5, &mut extra, &mut blocks);
        let at = blocks[1].matrices as usize + 31 * 4 + 3;
        let placed = f32::from_bits(b.consts.get(at).copied().unwrap_or_else(|| extra[at - b.consts.len()]));
        assert!((placed - 2616.0).abs() < 0.1, "{placed}");
    }

    /// A draw that puts its own texture coordinates through the matrix it stands by still moves.
    #[test]
    fn a_draw_moves_whatever_its_textures_share_with_its_place() {
        let shared = |x: f32| {
            let mut f = frame(&[(0x1000, 0.0), (0x2000, x)]);
            let Command::Draw(d) = &f.commands[1] else { unreachable!() };
            let regs = d.blocks.xf_regs as usize;
            f.consts[regs + MATRIX_INDEX_A] = 0;
            f
        };
        let (a, b) = (shared(0.0), shared(4.0));
        assert_eq!(blended_x(&Pairing::new(&a, &b, None), &a, &b, 0.25)[1].0, 1.0);
    }

    /// Thousands of particles in one place are paired in a moment.
    #[test]
    fn a_dense_clump_does_not_hold_the_frame_up() {
        let clump = |x: f32| frame(&vec![(0x100, x); 4000]);
        let (a, b) = (clump(0.0), clump(1.0));
        LOOKED_AT.with(|n| n.set(0));
        let pairing = Pairing::new(&a, &b, None);
        // Counted, not timed (a busy machine made a time limit fail): each instance looks at no
        // more than `LOOK_AT` others each way, not at all 4000 (16 million in all).
        let looked = LOOKED_AT.with(std::cell::Cell::get);
        assert!(looked <= 4000 * (2 * LOOK_AT + 1), "{looked}");
        assert!(looked >= 4000, "{looked}");
        assert_eq!(pairing.matched, 4000);
    }

    /// Ground, trees and rocks: enough that stands still to tell the camera's movement by.
    fn scenery() -> Vec<(u32, u64, [f32; 2])> {
        (0..20).map(|i| (0x1000 + i, 1, [i as f32 * 300.0 - 3000.0, -4000.0 - i as f32 * 100.0])).collect()
    }

    #[test]
    fn the_cameras_movement_is_found_and_undone() {
        let (va, vb) = (camera(0.0, 0.0, 0.0), camera(150.0, -40.0, 0.1));
        let m = Motion::between(&va, &vb).unwrap();
        // A point of the world, seen by each.
        let seen_by = |v: &Rows, p: [f32; 3]| -> [f32; 3] { std::array::from_fn(|r| (0..3).map(|c| v[r][c] * p[c]).sum::<f32>() + v[r][3]) };
        let p = [70.0, 20.0, -500.0];
        assert!(near(m.point(seen_by(&va, p)), seen_by(&vb, p)));
        assert!(near(m.reversed().point(seen_by(&vb, p)), seen_by(&va, p)));
        // Something that shrank did not move as a view does.
        let shrunk = va.map(|r| [r[0] * 0.5, r[1] * 0.5, r[2] * 0.5, r[3]]);
        assert!(Motion::between(&va, &shrunk).is_none());
        assert!(Motion::between(&[[0.0; 4]; 3], &vb).is_none());
    }

    #[test]
    fn flowers_keep_their_places_however_fast_the_camera_goes() {
        // Flowers 60 apart, and a camera that flies 200 along the row in a frame: the nearest
        // in view is another flower altogether.
        let flowers: Vec<_> = (0..40).map(|i| (0x100, 2, [i as f32 * 60.0, -600.0])).collect();
        let things: Vec<_> = scenery().into_iter().chain(flowers.clone()).collect();
        let (va, vb) = (camera(0.0, 0.0, 0.0), camera(200.0, 0.0, 0.05));
        let (a, b) = (seen(&va, &things), seen(&vb, &things));
        let p = Pairing::new(&a, &b, None);
        assert!(!p.cut);
        assert_eq!((p.matched, p.jumped, p.unmatched), (things.len(), 0, 0));
        // At the start of the way everything is where the frame before had it.
        for (got, d) in places_at(&p, &a, &b, 0.0).iter().zip(&a.commands) {
            let Command::Draw(d) = d else { unreachable!() };
            assert!(near(*got, translation(&position(&a, d).unwrap())));
        }
    }

    /// Gives the draws from number `first` on these sizes.
    fn sized(mut f: Frame, first: usize, sizes: &[f32]) -> Frame {
        for (c, &size) in f.commands[first..].iter().zip(sizes) {
            let Command::Draw(d) = c else { unreachable!() };
            for (r, c) in [(0, 0), (1, 1), (2, 2)] {
                f.consts[d.blocks.matrices as usize + r * 4 + c] = size.to_bits();
            }
        }
        f
    }

    #[test]
    fn sparkles_that_do_not_go_with_the_scenery_keep_their_places() {
        // The scenery (planets, clouds) sweeps past; a trail of sparkles 40 apart, seen by the same
        // camera, hangs in front of it and only drifts. Its oldest goes and a new one comes.
        let trail = |from: i32, drift: f32| -> Vec<_> { (from..from + 12).map(|i| (0x100, 2, [i as f32 * 40.0 + drift, -600.0])).collect() };
        let a = seen(&camera(0.0, 0.0, 0.0), &scenery());
        let b = seen(&camera(130.0, 0.0, 0.0), &scenery());
        let still = camera(0.0, 0.0, 0.0);
        let join = |mut f: Frame, more: Frame| {
            // The sparkles' frame after the scenery's, its blocks moved behind that one's.
            let base = f.consts.len() as u32;
            f.consts.extend(more.consts.iter());
            f.commands.extend(more.commands.iter().cloned().map(|c| {
                let Command::Draw(mut d) = c else { unreachable!() };
                for at in [&mut d.blocks.matrices, &mut d.blocks.normals, &mut d.blocks.lights, &mut d.blocks.xf_regs] {
                    *at += base;
                }
                Command::Draw(d)
            }));
            f
        };
        let (a, b) = (join(a, seen(&still, &trail(0, 0.0))), join(b, seen(&still, &trail(1, 6.0))));
        let p = Pairing::new(&a, &b, None);
        assert!(p.camera.is_some_and(|m| (m.travel() - 130.0).abs() < 1.0), "{:?}", p.camera);
        assert_eq!((p.matched, p.unmatched), (20 + 11, 1));
        // Half way each is half its drift back, the new one too.
        for (n, got) in places_at(&p, &a, &b, 0.5)[20..].iter().enumerate() {
            assert!(near(*got, [(n + 1) as f32 * 40.0 + 3.0, 0.0, -600.0]), "{n}: {got:?}");
        }
    }

    #[test]
    fn a_glow_of_several_sizes_at_one_spot_keeps_its_sizes() {
        // A glow is particles of several sizes at one spot, each growing a little; the one listed
        // first goes, and a new small one comes at the end. None takes another's size.
        let things: Vec<_> = scenery().into_iter().chain([(0x100, 2, [50.0, -600.0]); 4]).collect();
        let view = camera(0.0, 0.0, 0.0);
        let a = sized(seen(&view, &things), 20, &[4.0, 3.0, 2.0, 1.0]);
        let b = sized(seen(&view, &things), 20, &[3.1, 2.1, 1.1, 0.2]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!((p.matched, p.unmatched), (20 + 3, 1));
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        p.blend(&a, &b, 0.5, &mut extra, &mut blocks);
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        let sizes: Vec<f32> = blocks[20..].iter().map(|b| f32::from_bits(consts[b.matrices as usize])).collect();
        for (got, want) in sizes.iter().zip([3.05, 2.05, 1.05, 0.2]) {
            assert!((got - want).abs() < 1e-4, "{sizes:?}");
        }
    }

    #[test]
    fn a_thing_just_born_moves_with_the_camera() {
        let (va, vb) = (camera(0.0, 0.0, 0.0), camera(120.0, 0.0, 0.0));
        let a = seen(&va, &scenery());
        let with_spark: Vec<_> = scenery().into_iter().chain([(0x200, 3, [100.0, -300.0])]).collect();
        let b = seen(&vb, &with_spark);
        let p = Pairing::new(&a, &b, None);
        assert_eq!(p.unmatched, 1);
        // Half way, the camera is at 60, so the spark is 40 to the side and not 100 - 120.
        let spark = *places_at(&p, &a, &b, 0.5).last().unwrap();
        assert!(near(spark, [40.0, 0.0, -300.0]), "{spark:?}");
    }

    #[test]
    fn alike_models_that_chase_each_other_keep_their_own_parts() {
        // Three alike in a row, each of a body and an arm, go 70 on towards the next, which was
        // 100 away: the next one's place is the nearest, but each is drawn where it was in the order.
        let gang = |x: f32| -> Vec<(u32, u64, [f32; 2])> {
            let one = |n: usize| [(0x600, 1, [x + 100.0 * n as f32, -700.0]), (0x640, 1, [x + 100.0 * n as f32 + 12.0, -700.0])];
            scenery().into_iter().chain((0..3).flat_map(one)).collect()
        };
        let view = camera(0.0, 0.0, 0.0);
        let (a, b) = (seen(&view, &gang(0.0)), seen(&view, &gang(70.0)));
        let p = Pairing::new(&a, &b, None);
        let starts = places_at(&p, &a, &b, 0.0);
        for (n, start) in starts[20..].iter().enumerate() {
            let was = 100.0 * (n / 2) as f32 + 12.0 * (n % 2) as f32;
            assert!((start[0] - was).abs() < 0.1, "{n}: {start:?}");
        }
    }

    #[test]
    fn a_counter_that_slides_in_stays_whole() {
        // Two like plates of a counter, five apart, slide 35 to the left: each from its own place.
        let plates = |x: f32| {
            let mut f = frame(&[(0, x), (0, x - 5.0)]);
            for i in 0..2 {
                let Command::Draw(d) = &f.commands[i] else { unreachable!() };
                let regs = d.blocks.xf_regs as usize;
                f.consts[regs + PROJECTION_TYPE] = 1;
            }
            f
        };
        let (a, b) = (plates(270.0), plates(235.0));
        let starts: Vec<f32> = blended_x(&Pairing::new(&a, &b, None), &a, &b, 0.0).iter().map(|p| p.0).collect();
        assert_eq!(starts, [270.0, 265.0]);
    }

    #[test]
    fn the_sky_tells_the_camera_from_things_that_drift() {
        // One rock of one part stands still, two ships of three parts each drift side by side:
        // more things and more draws go the ships' way. The sky is where the camera is.
        let scene = |camera_at: [f32; 2], turn: f32, drift: f32, rail: bool| {
            let view = camera(camera_at[0], camera_at[1], turn);
            let mut things = vec![(0x1000, 1, camera_at), (0x2000, 1, [500.0, -900.0])];
            things.extend((0..3).map(|part| (0x3000 + part, 1, [drift, -2000.0])));
            things.extend((0..3).map(|part| (0x4000 + part, 1, [drift + 700.0, -2500.0])));
            if rail {
                things.push((0x5000, 1, [-300.0, -1500.0]));
            }
            seen(&view, &things)
        };
        // The ships turn a little on their way.
        let spun = |mut f: Frame, by: f32| {
            let (s, c) = by.sin_cos();
            for command in f.commands.iter().skip(2).take(6) {
                let Command::Draw(d) = command else { unreachable!() };
                let at = d.blocks.matrices as usize;
                for r in 0..3 {
                    let m: [f32; 3] = std::array::from_fn(|k| f32::from_bits(f.consts[at + r * 4 + k]));
                    let turned = [m[0] * c + m[2] * s, m[1], m[2] * c - m[0] * s];
                    for (k, v) in turned.iter().enumerate() {
                        f.consts[at + r * 4 + k] = v.to_bits();
                    }
                }
            }
            f
        };
        let a = scene([0.0, 0.0], 0.0, 0.0, false);
        let b = spun(scene([200.0, -60.0], 0.05, 900.0, true), 0.02);
        let p = Pairing::new(&a, &b, None);
        let expected = Motion::between(&camera(0.0, 0.0, 0.0), &camera(200.0, -60.0, 0.05)).unwrap();
        assert!(p.camera.unwrap().agrees(&expected), "{:?}", p.camera);
        // So the rail that comes into view starts where it would have been seen, at its place.
        let rail = *places_at(&p, &a, &b, 0.0).last().unwrap();
        assert!(near(rail, [-300.0, 0.0, -1500.0]), "{rail:?}");
        // With the camera turning about its own place, the sky and the world move as one.
        let b = spun(scene([0.0, 0.0], 0.05, 900.0, false), 0.02);
        let p = Pairing::new(&a, &b, None);
        let expected = Motion::between(&camera(0.0, 0.0, 0.0), &camera(0.0, 0.0, 0.05)).unwrap();
        assert!(p.camera.unwrap().agrees(&expected), "{:?}", p.camera);
    }

    #[test]
    fn a_shadows_passes_stay_together() {
        // Two passes of one shape, in different render states, for each of three coins, and a
        // coin taken: each pass pairs with the same pass of the same coin.
        let coins = |xs: &[f32]| -> Vec<(u32, u64, [f32; 2])> {
            scenery().into_iter().chain(xs.iter().flat_map(|&x| [(0x300, 0, [x, -400.0]); 2])).collect()
        };
        let passes = |mut f: Frame| {
            for (n, c) in f.commands.iter_mut().skip(20).enumerate() {
                let Command::Draw(d) = c else { unreachable!() };
                d.state.cull = 1 + (n % 2) as u8;
            }
            f
        };
        let a = passes(seen(&camera(0.0, 0.0, 0.0), &coins(&[0.0, 50.0, 100.0])));
        let b = passes(seen(&camera(45.0, 0.0, 0.0), &coins(&[50.0, 100.0])));
        let p = Pairing::new(&a, &b, None);
        let at = places_at(&p, &a, &b, 0.5);
        for pair in at[20..].chunks(2) {
            assert!(near(pair[0], pair[1]));
        }
        assert!(near(at[20], [50.0 - 22.5, 0.0, -400.0]), "{:?}", at[20]);
    }

    #[test]
    fn a_fast_flight_that_goes_on_is_not_a_cut() {
        let near_things: Vec<_> = (0..30).map(|i| (0x1000 + i, 1, [i as f32 * 20.0, -100.0])).collect();
        let views = [0.0, 400.0, 800.0].map(|x| camera(x, 0.0, 0.0));
        let frames = views.map(|v| seen(&v, &near_things));
        // On its own, everything near being elsewhere looks like a cut…
        let first = Pairing::new(&frames[0], &frames[1], None);
        assert!(first.cut);
        // …but not after a frame that moved as much.
        let going = Pairing::new(&frames[1], &frames[2], first.camera.as_ref());
        assert!(!going.cut);
        // Facing another way is a cut whatever went before.
        let turned = seen(&camera(800.0, 0.0, 1.5), &near_things);
        assert!(Pairing::new(&frames[1], &turned, first.camera.as_ref()).cut);
    }

    #[test]
    fn an_animated_texture_does_not_lose_its_partner() {
        let a = seen(&camera(0.0, 0.0, 0.0), &[(0x100, 7, [0.0, -300.0])]);
        let b = seen(&camera(0.0, 0.0, 0.0), &[(0x100, 8, [10.0, -300.0])]);
        let p = Pairing::new(&a, &b, None);
        assert_eq!((p.matched, p.unmatched), (1, 0));
    }

    /// The matrix blocks of the old row-by-row loop (what `Job::fill` did) and of
    /// [`blend_block`] alike, word for word, also where values are not numbers.
    #[test]
    fn matrices_are_blended_as_row_by_row_did() {
        let (xs, ys, keeps) = matrix_blocks(64);
        for t in [0.0, 0.25, 0.5, 0.999, 1.0] {
            for ((x, y), &keep) in xs.iter().zip(&ys).zip(&keeps) {
                let (mut old, mut new) = ([0u32; MATRIX_WORDS], [0u32; MATRIX_WORDS]);
                blend_rows(&mut old, x, y, keep, t);
                blend_block::<MATRIX_WORDS, 4>(&mut new, x, y, keep, 0, &[], t);
                assert_eq!(old, new, "keep {keep:#x}, t {t}");
            }
        }
    }

    /// Each draw's own matrix in `b` when drawn at `t`.
    fn rows_at(p: &Pairing, a: &Frame, b: &Frame, t: f32) -> Vec<Rows> {
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        p.blend(a, b, t, &mut extra, &mut blocks);
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        let at = |bl: &Blocks, r: usize, c: usize| f32::from_bits(consts[bl.matrices as usize + r * 4 + c]);
        blocks.iter().map(|bl| std::array::from_fn(|r| std::array::from_fn(|c| at(bl, r, c)))).collect()
    }

    fn determinant(m: &Rows) -> f32 {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// A character that turns right round from one frame to the next (Mario skidding round, or
    /// turning to a wall he slides down) is not squashed flat on the way there, in any of its
    /// parts: so large a turn is not a movement that a group of its parts goes with.
    #[test]
    fn a_character_turned_right_round_is_not_squashed_flat() {
        // Three parts on one matrix (its body), and two alike placed off it (its hands), turned
        // about its middle, 500 ahead.
        let hands = [[25.0, 10.0], [-20.0, 30.0]];
        let posed = |degrees: f32| -> Frame {
            let mut things = scenery();
            things.extend((0..3).map(|n| (0x900 + n, 7, [0.0, -500.0])));
            things.extend(hands.iter().map(|_| (0x980, 7, [0.0, -500.0])));
            let mut f = seen(&camera(0.0, 0.0, 0.0), &things);
            let (s, c) = degrees.to_radians().sin_cos();
            let first = scenery().len();
            let at: Vec<usize> = f.commands.iter().map(|command| if let Command::Draw(d) = command { d.blocks.matrices as usize } else { 0 }).collect();
            for (n, &start) in at.iter().enumerate().skip(first) {
                let off = if n >= first + 3 { hands[n - first - 3] } else { [0.0, 0.0] };
                let place = [c * off[0] + s * off[1], -s * off[0] + c * off[1] - 500.0];
                let rows: Rows = [[c, 0.0, s, place[0]], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, place[1]]];
                for (r, row) in rows.iter().enumerate() {
                    for (k, v) in row.iter().enumerate() {
                        f.consts[start + r * 4 + k] = v.to_bits();
                    }
                }
            }
            f
        };
        for degrees in [120.0, 150.0, 180.0] {
            let (a, b) = (posed(0.0), posed(degrees));
            let p = Pairing::new(&a, &b, None);
            assert_eq!(p.camera, Some(Motion::STILL), "{degrees}");
            for t in [0.25, 0.5, 0.75] {
                for (n, rows) in rows_at(&p, &a, &b, t).iter().enumerate().skip(scenery().len()) {
                    assert!(determinant(rows) > 0.9, "{degrees}° at {t}: draw {n} is {rows:?}");
                }
            }
        }
    }

    /// A bone turned by `degrees` about z at the joint `at`, its matrix as skinning makes it (it
    /// places the model's points, not the bone's).
    fn bone(degrees: f32, at: [f32; 3]) -> Rows {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let joint = [10.0, 40.0, 0.0f32];
        [
            [cos, -sin, 0.0, at[0] - (cos * joint[0] - sin * joint[1])],
            [sin, cos, 0.0, at[1] - (sin * joint[0] + cos * joint[1])],
            [0.0, 0.0, 1.0, at[2]],
        ]
    }

    /// A frame of one draw whose matrices are `bones`, its normal matrices their rotations.
    fn skinned(bones: &[Rows]) -> Frame {
        let mut f = frame(&[(0x1000, 0.0)]);
        let Command::Draw(d) = &f.commands[0] else { unreachable!() };
        let blocks = d.blocks;
        for (n, m) in bones.iter().enumerate() {
            for (r, row) in m.iter().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    f.consts[blocks.matrices as usize + (3 * n + r) * 4 + c] = v.to_bits();
                    if c < 3 {
                        f.consts[blocks.normals as usize + (3 * n + r) * 3 + c] = v.to_bits();
                    }
                }
            }
        }
        f
    }

    /// Bone `n`'s position and normal matrices a share `t` of the way, checked to be the same
    /// worked out whole and word by word.
    fn bone_at(a: &Frame, b: &Frame, n: usize, t: f32) -> (Rows, Rows) {
        let pairing = Pairing::new(a, b, None);
        assert_eq!((pairing.matched, pairing.jumped), (1, 0));
        let (mut extra, mut blocks) = (Vec::new(), Vec::new());
        pairing.blend(a, b, t, &mut extra, &mut blocks);
        for (at, &word) in extra.iter().enumerate() {
            assert_eq!(pairing.word(a, b, t, at), Some(word), "word {at}");
        }
        let consts: Vec<u32> = b.consts.iter().chain(&extra).copied().collect();
        let blocks = blocks[0];
        (slot_rows(&consts[blocks.matrices as usize..], n, 4), slot_rows(&consts[blocks.normals as usize..], n, 3))
    }

    fn placed(m: &Rows, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
    }

    fn assert_rows(a: &Rows, b: &Rows) {
        assert!(a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-3), "{a:?} is not {b:?}");
    }

    /// A bone that turns by much beside others turns part of the way about its joint, at its full
    /// size, whichever of the draw's matrices it has; its normals turn with it.
    #[test]
    fn a_bone_that_turns_far_keeps_its_size_and_its_joint() {
        let still = bone(0.0, [0.0, 0.0, -500.0]);
        for n in [1, 4, 9] {
            let mut bones = [still; 10];
            let a = skinned(&bones);
            bones[n] = bone(80.0, [0.0, 0.0, -500.0]);
            let b = skinned(&bones);
            for t in [0.0, 0.25, 0.5, 1.0] {
                let (position, normal) = bone_at(&a, &b, n, t);
                let mut expected = bone(80.0 * t, [0.0, 0.0, -500.0]);
                assert_rows(&position, &expected);
                expected.iter_mut().for_each(|r| r[3] = 0.0);
                assert_rows(&normal, &expected);
                assert_rows(&bone_at(&a, &b, 0, t).0, &still);
            }
        }
    }

    /// A bone that turns while its joint is carried along arrives where it goes, at its full size.
    #[test]
    fn a_turning_bone_is_carried_along() {
        let (from, to) = (bone(10.0, [0.0, 0.0, -500.0]), bone(70.0, [6.0, 2.0, -490.0]));
        let turn = Turn::between(&from, &to).unwrap();
        assert_rows(&turn.at(0.0), &from);
        assert_rows(&turn.at(1.0), &to);
        let half = turn.at(0.5);
        let joint = placed(&half, [10.0, 40.0, 0.0]);
        assert!(length([joint[0] - 3.0, joint[1] - 1.0, joint[2] + 495.0]) < 1.0, "{joint:?}");
        let row = length([half[0][0], half[0][1], half[0][2]]);
        assert!((row - 1.0).abs() < 1e-4, "{row}");
    }

    /// A bone put in another pose, or far off, is the later frame's at once, with its normals,
    /// and the others go on being blended.
    #[test]
    fn a_bone_put_somewhere_else_does_not_sweep_there() {
        let at = [0.0, 0.0, -500.0];
        for put in [bone(180.0, at), bone(120.0, at), bone(0.0, [900.0, 0.0, -500.0]), [[f32::NAN; 4]; 3]] {
            let a = skinned(&[bone(0.0, at); 3]);
            let b = skinned(&[bone(0.0, [8.0, 0.0, -500.0]), bone(0.0, [8.0, 0.0, -500.0]), put]);
            let (position, normal) = bone_at(&a, &b, 2, 0.5);
            assert_eq!(position.map(|r| r.map(f32::to_bits)), put.map(|r| r.map(f32::to_bits)));
            assert_eq!(normal.map(|r| r[0].to_bits()), put.map(|r| r[0].to_bits()));
            assert_rows(&bone_at(&a, &b, 1, 0.5).0, &bone(0.0, [4.0, 0.0, -500.0]));
        }
    }

    /// Bones that turn a little are blended number by number, so what two of them share stays
    /// shared all the way.
    #[test]
    fn bones_that_meet_stay_together() {
        let (a0, b0) = (bone(0.0, [0.0, 0.0, -500.0]), bone(12.0, [5.0, 0.0, -500.0]));
        let (a1, b1) = (bone(30.0, [0.0, 0.0, -500.0]), bone(5.0, [5.0, 0.0, -500.0]));
        let (a, b) = (skinned(&[a0, a1]), skinned(&[b0, b1]));
        for t in [0.25, 0.5, 0.75] {
            let joint = [10.0, 40.0, 0.0];
            let (p, q) = (placed(&bone_at(&a, &b, 0, t).0, joint), placed(&bone_at(&a, &b, 1, t).0, joint));
            assert!((0..3).all(|k| (p[k] - q[k]).abs() < 1e-3), "{p:?} is not {q:?}");
        }
    }

    /// The old loop of `Job::fill` for matrices, kept to compare with.
    fn blend_rows(out: &mut [u32], x: &[u32], y: &[u32], keep: u64, t: f32) {
        for r in 0..MATRIX_WORDS / 4 {
            let words = 4 * r..4 * r + 4;
            if keep >> r & 1 == 0 {
                for ((out, &x), &y) in out[words.clone()].iter_mut().zip(&x[words.clone()]).zip(&y[words]) {
                    *out = mix(x, y, t);
                }
            } else {
                out[words.clone()].copy_from_slice(&y[words]);
            }
        }
    }

    /// `n` pairs of matrix blocks of varied values (some not numbers) and rows kept.
    fn matrix_blocks(n: usize) -> (Vec<[u32; MATRIX_WORDS]>, Vec<[u32; MATRIX_WORDS]>, Vec<u64>) {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let value = |next: &mut dyn FnMut() -> u64| match next() % 50 {
            0 => f32::NAN.to_bits(),
            1 => f32::INFINITY.to_bits(),
            2 => (next() as u32) | 0x7F80_0000,
            _ => ((next() % 20_001) as f32 / 10.0 - 1000.0).to_bits(),
        };
        let mut xs = vec![[0u32; MATRIX_WORDS]; n];
        let mut ys = vec![[0u32; MATRIX_WORDS]; n];
        let mut keeps = Vec::with_capacity(n);
        for i in 0..n {
            for w in 0..MATRIX_WORDS {
                xs[i][w] = value(&mut next);
                ys[i][w] = value(&mut next);
            }
            keeps.push(match i % 4 {
                0 => 0,
                1 => u64::MAX,
                2 => 0xFFFF_0000_0000_0000,
                _ => next(),
            });
        }
        (xs, ys, keeps)
    }

    /// Development aid (`cargo test --release -p sb4-render matrix_blend_speed -- --ignored
    /// --nocapture`): the time to blend the level's 660 matrix blocks a picture, old loop and
    /// new, beside a plain copy of the same words.
    #[test]
    #[ignore]
    fn matrix_blend_speed() {
        use std::hint::black_box;
        use std::time::Instant;
        let (xs, ys, _) = matrix_blocks(660);
        // Mostly blended, as in the level (a few blocks keep their texture matrices' rows).
        let keeps: Vec<u64> = (0..660).map(|i| if i % 8 == 0 { 0xFFFF_0000_0000_0000 } else { 0 }).collect();
        let mut out = vec![0u32; 660 * MATRIX_WORDS];
        let mut time = |name: &str, f: &mut dyn FnMut(&mut [u32])| {
            let mut runs: Vec<f64> = (0..400)
                .map(|_| {
                    let start = Instant::now();
                    f(black_box(out.as_mut_slice()));
                    start.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            runs.sort_by(f64::total_cmp);
            eprintln!("{name}: median {:.1} us, best {:.1} us", runs[runs.len() / 2], runs[0]);
        };
        let t = black_box(0.37f32);
        time("row by row", &mut |out| {
            for (i, chunk) in out.chunks_exact_mut(MATRIX_WORDS).enumerate() {
                blend_rows(chunk, &xs[i], &ys[i], keeps[i], t);
            }
        });
        time("whole block", &mut |out| {
            for (i, chunk) in out.chunks_exact_mut(MATRIX_WORDS).enumerate() {
                blend_block::<MATRIX_WORDS, 4>(chunk.try_into().unwrap(), &xs[i], &ys[i], keeps[i], 0, &[], t);
            }
        });
        time("copy", &mut |out| {
            for (i, chunk) in out.chunks_exact_mut(MATRIX_WORDS).enumerate() {
                chunk.copy_from_slice(&ys[i]);
            }
        });
    }
}
