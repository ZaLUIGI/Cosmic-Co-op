//! The graphics command stream.
//!
//! The game writes commands into a write-gather pipe: register loads for the three register
//! families (CP: vertex formats and arrays, XF: transform and lighting, BP: everything else),
//! display-list calls, and primitives with inline vertex data. This module splits that byte
//! stream into commands, keeps the register state, and, when a renderer is attached, turns
//! draws, clears and display copies into [`Frame`]s.
//!
//! The rest of the machine also needs the "draw done" and "token" markers the game waits on;
//! those are reported whether or not anything is rendered.

use crate::frame::{
    Blocks, CONSTANT_ALPHA, COPY_ID, Clear, Command, CopyDetail, CopyFilter, CopyRead, Draw, Frame, FramePool, GeometryUpload, Rect, RenderState, TextureBinding, TextureCopy, Topology,
    copy_gamma, extra, sampler,
};
use crate::geometry::{GeometryCache, Kept, layout_words};
use crate::hash::FastMap;
use crate::peek;
use crate::record::{Read, Recorder, Recording};
use crate::texture::{self, Copies, TextureCache, TextureKey};
use crate::vertex::{Footprint, Loader, VERTEX_SIZE, index_count, primitive, primitive_topology, coordinates_within_one};
use sb4_runtime::Mem;
use std::sync::Arc;

/// Something in the stream the rest of the machine reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    /// The frame's commands are all issued: raises the "finish" interrupt.
    DrawDone,
    /// A token for the game to read back; `interrupt` asks for the "token" interrupt.
    Token { value: u16, interrupt: bool },
}

mod op {
    pub const NOP: u8 = 0x00;
    pub const LOAD_CP: u8 = 0x08;
    pub const LOAD_XF: u8 = 0x10;
    pub const LOAD_INDEXED_A: u8 = 0x20;
    pub const LOAD_INDEXED_B: u8 = 0x28;
    pub const LOAD_INDEXED_C: u8 = 0x30;
    pub const LOAD_INDEXED_D: u8 = 0x38;
    pub const CALL_LIST: u8 = 0x40;
    pub const INVALIDATE_CACHE: u8 = 0x48;
    pub const LOAD_BP: u8 = 0x61;
    pub const DRAW_FIRST: u8 = 0x80;
    pub const DRAW_LAST: u8 = 0xBF;
}

/// Pixel-side register numbers.
pub mod bp {
    pub const GEN_MODE: usize = 0x00;
    pub const SCISSOR_TL: usize = 0x20;
    pub const SCISSOR_BR: usize = 0x21;
    pub const LINE_POINT: usize = 0x22;
    pub const IND_ORDER: usize = 0x27;
    pub const TEV_ORDER: usize = 0x28;
    pub const DEPTH_MODE: usize = 0x40;
    pub const BLEND_MODE: usize = 0x41;
    pub const CONSTANT_ALPHA: usize = 0x42;
    pub const PE_CONTROL: usize = 0x43;
    pub const DONE: usize = 0x45;
    pub const TOKEN: usize = 0x47;
    pub const TOKEN_INTERRUPT: usize = 0x48;
    pub const COPY_SOURCE: usize = 0x49;
    pub const COPY_SIZE: usize = 0x4A;
    pub const COPY_DEST: usize = 0x4B;
    pub const COPY_STRIDE: usize = 0x4D;
    pub const CLEAR_AR: usize = 0x4F;
    pub const CLEAR_GB: usize = 0x50;
    pub const CLEAR_Z: usize = 0x51;
    pub const COPY_EXECUTE: usize = 0x52;
    pub const COPY_FILTER: usize = 0x53;
    pub const SCISSOR_OFFSET: usize = 0x59;
    pub const TLUT_SOURCE: usize = 0x64;
    pub const TLUT_LOAD: usize = 0x65;
    pub const TEV_COLOR: usize = 0xE0;
    pub const ALPHA_TEST: usize = 0xF3;
    pub const ZTEX_BIAS: usize = 0xF4;
    pub const ZTEX_MODE: usize = 0xF5;
    pub const MASK: usize = 0xFE;
}

/// Transform-memory ranges sent to the renderer as blocks, in [`Blocks`] order.
const XF_BLOCKS: [(usize, usize); 5] = [(0x000, 0x100), (0x400, 0x460), (0x500, 0x600), (0x600, 0x680), (0x1000, 0x1058)];
const BLOCK_BP: usize = 5;
const BLOCK_EXTRA: usize = 6;
const ALL_BLOCKS: u8 = 0x7F;

/// Frames are cut here even without a display copy, so a game that never shows anything
/// does not grow one frame without bound.
const MAX_COMMANDS: usize = 100_000;

/// The framebuffer offset `offset` (what is taken from screen coordinates to find the place in the
/// framebuffer) as it applies to a scissor from `first` to `last`. Coordinates wrap around at 2048:
/// an offset that would put everything far above or left of the framebuffer puts it inside that
/// way. The game draws a small copy of its picture below the picture so, at line 464, for the
/// soft focus of its cut scenes.
fn wrapped_offset(offset: i32, first: i32, last: i32) -> i32 {
    const AROUND: i32 = 2048;
    const FRAMEBUFFER: i32 = 640;
    let inside = |offset: &i32| last - offset >= 0 && first - offset < FRAMEBUFFER;
    [offset, offset - AROUND, offset + AROUND].into_iter().find(inside).unwrap_or(offset)
}

/// The framebuffer as the game draws its picture in it.
const PICTURE_SIZE: [i32; 2] = [640, 456];

/// The transform register that tells a flat (orthographic) projection, 1, from a perspective, 0.
const PROJECTION_TYPE: usize = 0x26;

/// Bytes of the pipe's traffic kept to print when the stream is lost.
const TAIL: usize = 512;

/// Frames a framebuffer copy may go unused before the renderer is told to drop it.
const COPY_KEEP_FRAMES: u64 = 600;

/// How long the game waits for the renderer to hand a framebuffer copy back.
const READBACK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// How many times running the renderer may fail to hand a copy back (a long stall, a frame it
/// could not draw) before no more are asked for: each costs the game the wait.
const READBACK_TRIES: u32 = 3;

/// When a framebuffer copy to a texture is written into the game's memory, as the console
/// writes every one. It costs the game a wait for the renderer, so by default it is done only
/// for a copy that is read some other way than as the texture it was made as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CopiesToRam {
    /// When a texture is bound that reads a copy's memory in another format or size, or only
    /// part of it, and nothing else has been written there since the copy.
    OnDemand,
    /// Development aid (`SB4_COPIES=ram`): every copy, as it is made, and textures are read
    /// from memory rather than from the renderer's copy: the console's own way, for finding a
    /// copy the game's code reads and for checking the way back against the renderer's copies.
    Always,
    /// Development aid (`SB4_COPIES=gpu`): never.
    Never,
}

/// A framebuffer copy the game made to a texture.
struct CopiedTexture {
    id: u64,
    /// The texture format the copy is stored in.
    format: u32,
    width: u32,
    height: u32,
    /// Packed size and the rows it actually occupies in RAM.
    size: u32,
    rows: CopyRows,
    /// A cleared copy has a known byte pattern. Only GPU-only and written-back
    /// copies need a hash of the original or encoded data.
    hash: Option<u64>,
    in_ram: bool,
    /// Frame the copy was last made or bound in.
    used: u64,
    /// Frame RAM was last compared in, and whether it still matched.
    checked: (u64, bool),
}

/// The copy overwrites earlier contents even before a GPU readback. A nonzero
/// marker distinguishes that memory from a scene reloaded at the same address.
const CLEARED: u8 = 1;

/// A packed copy is one contiguous run. For a padded copy, the last row can
/// lie beyond the packed size. The gaps are not part of the framebuffer.
#[derive(Clone, Copy)]
struct CopyRows {
    width: u32,
    stride: u32,
    span: u32,
}

impl CopyRows {
    fn new(size: u32, width: u32, stride: u32) -> Self {
        if stride <= width || size <= width || width == 0 {
            return Self { width: size, stride: size.max(1), span: size };
        }
        // Size and width use the same whole texture blocks. The register
        // holds a 10-bit stride in 32-byte units and at most 1024 rows.
        Self { width, stride, span: (size / width - 1) * stride + width }
    }

    fn offsets(self) -> impl Iterator<Item = u32> {
        (0..self.span).step_by(self.stride as usize)
    }

    fn clear(self, mem: Mem, address: u32) {
        for at in self.offsets() {
            mem.fill(address + at, CLEARED, self.width);
        }
    }

    fn still_cleared(self, ram: &[u8]) -> bool {
        self.offsets().all(|at| {
            let row = &ram[at as usize..(at + self.width) as usize];
            let (blocks, tail) = row.as_chunks::<32>();
            tail.is_empty() && blocks.iter().all(|block| *block == [CLEARED; 32])
        })
    }

    fn write(self, mem: Mem, address: u32, packed: &[u8]) {
        for (at, row) in self.offsets().zip(packed.chunks_exact(self.width as usize)) {
            mem.write_bytes(address + at, row);
        }
    }
}

impl CopiedTexture {
    fn still_there(&self, ram: &[u8]) -> bool {
        let Some(data) = ram.get(..self.rows.span as usize) else { return false };
        match self.hash {
            Some(hash) => texture::hash_bytes(data, 0) == hash,
            None => self.rows.still_cleared(data),
        }
    }
}

/// Statistics for diagnostics.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub primitives: u64,
    pub vertices: u64,
    pub display_lists: u64,
    pub frames: u64,
    /// Display copies (frames shown).
    pub presents: u64,
}

/// The most pixels the game can have read back from one frame (it asks for about twenty).
const MAX_PEEKS: usize = 256;

/// Receives finished frames.
pub type FrameSink = Box<dyn FnMut(Frame) + Send>;

pub struct CommandStream {
    pending: Vec<u8>,
    /// Bytes `pending` must hold before the command at its start can be parsed.
    need: usize,
    pub cp: [u32; 256],
    pub bp: [u32; 256],
    pub xf: Vec<u32>,
    pub stats: Stats,
    desynced: bool,
    /// The last commands run (opcode, length, and for draws the vertex descriptors), printed
    /// when the stream is lost.
    history: [Recent; 48],
    history_next: usize,
    /// The last bytes written to the pipe, for the same report.
    tail: Box<[u8; TAIL]>,
    /// Bytes written to the pipe so far (the tail holds the last `TAIL` of them).
    tail_total: usize,
    bp_mask: u32,
    tev_colors: [[i32; 4]; 4],
    tev_konst: [[i32; 4]; 4],
    /// Texture memory; only palettes are loaded into it.
    tmem: Vec<u8>,

    sink: Option<FrameSink>,
    frame: Frame,
    frame_number: u64,
    /// Display copies so far: the pictures shown (see [`Frame::picture`]).
    shown: u64,
    textures: TextureCache,
    /// Framebuffer copies to textures, by destination address.
    copies: FastMap<u32, CopiedTexture>,
    next_copy: u64,
    copies_to_ram: CopiesToRam,
    /// The renderer has not handed a copy back this many times running; after
    /// [`READBACK_TRIES`], no more are asked for.
    readback_failures: u32,
    /// Development aid (`SB4_GX_CARD=1`): the test card (see [`crate::card`]) is drawn over
    /// every picture shown.
    card: bool,
    /// Copy ids to drop once the frame that may still use them is drawn.
    retired: Vec<u64>,
    /// Kept geometry found out of date, to drop once the frame that may still draw it is sent.
    retired_geometry: Vec<u64>,
    dirty: u8,
    blocks: Blocks,
    /// The display list being run (its address), or 0 in the graphics pipe itself.
    list: u32,
    /// Where the command being run came from: see [`Draw::source`].
    source: u32,
    /// Development aid: print the draws and copies of these frames.
    trace: Option<std::ops::RangeInclusive<u64>>,
    /// Where frames come from and go back to once drawn.
    pool: Arc<FramePool>,
    /// The vertex layout of each vertex format, from the current descriptors; made when first
    /// needed and dropped when a register it reads is written.
    loaders: [Option<Loader>; 8],
    /// The frame, textures and texture units of the state the draws now have, until a register
    /// behind them changes.
    bound: Option<(u64, bool, [TextureBinding; 8], u8)>,
    /// Runs of draws kept on the GPU between frames, if they may be.
    geometry: GeometryCache,
    geometry_on: bool,
    /// Vertices and indices of the run being decoded, kept for the next one's.
    decoded: (Vec<u8>, Vec<u32>),
    /// Development aid: time spent in [`CommandStream::write`] since the last report.
    timing: Option<std::time::Duration>,
    /// Development aid (`SB4_GX_CENSUS=1`): the less common things seen so far, each printed
    /// the first time (see [`CommandStream::census`]).
    census: Option<crate::hash::FastSet<(u8, u64, u64)>>,
    /// Development aid: frames written to files (see [`crate::record`]).
    recorder: Option<Box<Recorder>>,
    /// Pixels of the picture the renderer handed back for the game's own code to read.
    peek_answers: Arc<peek::Answers>,
    /// The frame's commands when the game last put a token that calls it back among them: what
    /// it reads of the picture then is read there, whatever was sent since, and no draw after
    /// the token joins the one before it.
    token_at: Option<usize>,
}

/// A run of draw commands in a display list: draws, and no-ops between them, of one topology.
struct Run {
    /// Bytes from the first command to the end of the last draw.
    len: usize,
    topology: Topology,
    index_count: u32,
    /// Bytes from the start of the run to the first draw that makes anything.
    source_offset: usize,
    draws: u32,
    vertices: u32,
    /// The vertex formats the draws use, a bit each.
    vats: u8,
}

/// A command as remembered for diagnostics.
#[derive(Clone, Copy, Default)]
struct Recent {
    head: [u8; 9],
    len: usize,
    /// Vertex descriptors and the command's vertex format at the time.
    descriptors: [u32; 5],
}

impl Recent {
    fn describe(&self) -> String {
        let h = &self.head;
        match h[0] {
            op::DRAW_FIRST..=op::DRAW_LAST => {
                let [low, high, a, b, c] = self.descriptors;
                format!("draw {:#04x} x{} len {} vcd {low:08x}/{high:08x} vat {a:08x}/{b:08x}/{c:08x}", h[0], be16(&h[1..]), self.len)
            }
            op::LOAD_CP => format!("cp {:02x} = {:08x}", h[1], be32(&h[2..])),
            op::LOAD_BP => format!("bp {:08x}", be32(&h[1..])),
            op::LOAD_XF => format!("xf {:04x} x{}", be16(&h[3..]), be16(&h[1..]) + 1),
            op::CALL_LIST => format!("call list {:08x} size {}", be32(&h[1..]), be32(&h[5..])),
            other => format!("op {other:#04x} len {}", self.len),
        }
    }
}

fn be16(b: &[u8]) -> u32 {
    u16::from_be_bytes([b[0], b[1]]) as u32
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Whether an alpha test (its register) keeps one side of a level of alpha and drops the other,
/// as tests that cut out shapes do.
fn cuts_out(test: u32) -> bool {
    const NEVER: u32 = 0;
    const EQUAL: u32 = 2;
    const NOT_EQUAL: u32 = 5;
    const ALWAYS: u32 = 7;
    let funcs = [test >> 16 & 7, test >> 19 & 7];
    let (and, or) = (test >> 22 & 3 == 0, test >> 22 & 3 == 1);
    let one_sided = |f: u32| !matches!(f, NEVER | EQUAL | NOT_EQUAL | ALWAYS);
    let whole = if or { NEVER } else { ALWAYS };
    (and || or) && funcs.iter().any(|&f| one_sided(f)) && funcs.iter().all(|&f| one_sided(f) || f == whole)
}

fn sign11(v: u32) -> i32 {
    ((v << 21) as i32) >> 21
}

impl Default for CommandStream {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandStream {
    pub fn new() -> Self {
        let pool = Arc::new(FramePool::default());
        CommandStream {
            pending: Vec::new(),
            need: 0,
            cp: [0; 256],
            bp: [0; 256],
            xf: vec![0; 0x1100],
            stats: Stats::default(),
            desynced: false,
            history: [Recent::default(); 48],
            history_next: 0,
            tail: Box::new([0; TAIL]),
            tail_total: 0,
            bp_mask: 0xFF_FFFF,
            tev_colors: [[0; 4]; 4],
            tev_konst: [[0; 4]; 4],
            tmem: vec![0; 0x10_0000],
            sink: None,
            frame_number: 0,
            shown: 0,
            textures: TextureCache::default(),
            copies: FastMap::default(),
            next_copy: 0,
            copies_to_ram: match std::env::var("SB4_COPIES").as_deref() {
                Ok("ram") => CopiesToRam::Always,
                Ok("gpu") => CopiesToRam::Never,
                _ => CopiesToRam::OnDemand,
            },
            readback_failures: 0,
            card: std::env::var_os("SB4_GX_CARD").is_some_and(|v| v != "0"),
            retired: Vec::new(),
            retired_geometry: Vec::new(),
            dirty: ALL_BLOCKS,
            blocks: Blocks::default(),
            list: 0,
            source: 0,
            trace: None,
            frame: pool.take(),
            pool,
            loaders: Default::default(),
            bound: None,
            geometry: GeometryCache::new(std::env::var_os("SB4_CHECK_GEOMETRY").is_some_and(|v| v != "0")),
            geometry_on: std::env::var_os("SB4_NO_GEOMETRY_CACHE").is_none(),
            decoded: Default::default(),
            timing: std::env::var_os("SB4_GX_TIMING").map(|_| std::time::Duration::ZERO),
            census: std::env::var_os("SB4_GX_CENSUS").is_some_and(|v| v != "0").then(Default::default),
            recorder: Recorder::from_environment(),
            peek_answers: Arc::default(),
            token_at: None,
        }
    }

    /// The game reads a pixel of the framebuffer (see [`crate::peek`]): its colour as
    /// `0xAARRGGBB`, or with `depth` its depth in 24 bits, as it was a few frames ago.
    pub fn peek(&mut self, x: u32, y: u32, depth: bool) -> u32 {
        let alpha = self.bp[bp::PE_CONTROL] & 7 == 1;
        // (In the order of the commands, as the renderer takes them.)
        let at = self.token_at.unwrap_or(self.frame.commands.len()).max(self.frame.peeks.last().map_or(0, |p| p.at as usize));
        let peek = peek::Peek { at: at as u32, x: x as u16, y: y as u16, depth, alpha };
        let nth = self.frame.peeks.iter().filter(|p| p.depth == depth).count();
        // (Without a renderer nobody takes the frame, or answers.)
        if self.sink.is_some() && self.frame.peeks.len() < MAX_PEEKS {
            self.token_at = Some(at);
            self.frame.peeks.push(peek);
        }
        let value = self.peek_answers.find(self.frame_number + 1, nth, &peek);
        if self.census.is_some() {
            self.census((6, u64::from(depth), u64::from(value >> if depth { 18 } else { 28 })), |_| {
                format!("the game reads the {} at {x},{y} of its picture after {at} commands: {value:08x}", if depth { "depth" } else { "colour" })
            });
        }
        value
    }

    /// The frame being written to a file, if one is.
    fn recording(&mut self) -> Option<&mut Recording> {
        self.recorder.as_mut()?.now.as_mut().map(|(_, recording)| recording)
    }

    /// Notes memory the command about to run reads, if the frame is written to a file.
    fn note(&mut self, kind: Read, address: u32, data: &[u8]) {
        if let Some(recording) = self.recording() {
            recording.note(kind, address, data);
        }
    }

    /// A picture was shown: the frame that was written to a file is whole, and the next may be
    /// one to write, from the registers as they are.
    fn turn_recording(&mut self) {
        let Some(mut recorder) = self.recorder.take() else { return };
        recorder.finish();
        if recorder.wants(self.shown + 1) {
            let mut recording = Recording::new(&self.bp, &self.cp, &self.xf, &self.tmem);
            // The colour registers share their addresses with the constants, and are read in two
            // halves: they are set again at the start.
            for (bank, konst) in [(&self.tev_colors, 0), (&self.tev_konst, 1u32 << 23)] {
                for (n, c) in bank.iter().enumerate() {
                    let half = |low: i32, high: i32| konst | (low as u32 & 0x7FF) | (high as u32 & 0x7FF) << 12;
                    for (register, value) in [(0xE0 + 2 * n, half(c[0], c[3])), (0xE1 + 2 * n, half(c[2], c[1]))] {
                        let word = (register as u32) << 24 | value;
                        recording.command(&[op::LOAD_BP, (word >> 24) as u8, (word >> 16) as u8, (word >> 8) as u8, word as u8]);
                    }
                }
            }
            recorder.now = Some((self.shown + 1, recording));
        }
        self.recorder = Some(recorder);
    }

    /// Plays a recorded frame, as if the game had just sent it.
    pub fn play(&mut self, recording: &Recording, mem: Mem) {
        (self.cp, self.bp) = (std::array::from_fn(|i| recording.cp[i]), std::array::from_fn(|i| recording.bp[i]));
        self.xf[..0x1058].copy_from_slice(&recording.xf);
        self.tmem.copy_from_slice(&recording.tmem);
        (self.dirty, self.loaders, self.bound, self.bp_mask) = (ALL_BLOCKS, Default::default(), None, 0xFF_FFFF);
        let mut done = 0;
        let mut markers = Vec::new();
        for update in &recording.updates {
            self.write(&recording.commands[done..update.at as usize], mem, &mut markers);
            done = update.at as usize;
            if Mem::is_ram(update.address, update.data.len() as u32) {
                mem.write_bytes(update.address, &update.data);
            }
        }
        self.write(&recording.commands[done..], mem, &mut markers);
    }

    /// Development aid (`SB4_GX_CENSUS=1`): prints `what` the first time `key` is seen, so that
    /// a run through a place tells which of the less common things the game does there: line
    /// and point draws with their widths and offsets, texture coordinates made by emboss or
    /// from colours, every kind of framebuffer copy with its filter and gamma, and textures
    /// that read a copy's memory another way than it was copied.
    fn census(&mut self, key: (u8, u64, u64), what: impl FnOnce(&Self) -> String) {
        if self.census.as_mut().is_some_and(|seen| seen.insert(key)) {
            eprintln!("[gx-census] frame {}: {}", self.shown + 1, what(self));
        }
    }

    /// The census of a draw: see [`Self::census`].
    fn census_draw(&mut self, topology: Topology) {
        let count = self.xf[0x103F].min(8) as usize;
        for i in 0..count {
            let info = self.xf[0x1040 + i];
            match info >> 4 & 7 {
                0 => {}
                1 => self.census((1, u64::from(info & 0x3_FFF0), i as u64), |s| {
                    format!(
                        "emboss: coordinate {i} is coordinate {} moved by light {} (info {info:05x}), in the list at {:08x}",
                        info >> 12 & 7,
                        info >> 15 & 7,
                        s.source
                    )
                }),
                kind => self.census((2, u64::from(kind), 0), |s| format!("a coordinate made from colour {} (list at {:08x})", kind - 2, s.source)),
            }
        }
        if topology != Topology::Triangles {
            let size = self.bp[bp::LINE_POINT];
            let offsets = (0..8).fold(0u64, |bits, n| bits | u64::from(self.bp[0x30 + 2 * n] >> 18 & 3) << (2 * n));
            self.census((3, u64::from(size) | (topology as u64) << 32, offsets | (count as u64) << 16 | u64::from(self.bp[bp::BLEND_MODE] & 0xFFFF) << 24), |s| {
                format!(
                    "{topology:?}: line width {}/6, point size {}/6, offsets line {} point {}, aspect bit {}, offset switches (2 bits a coordinate) {offsets:04x}, {count} coordinates, {} stages, blend {:04x}, z {:02x}, list at {:08x}",
                    size & 0xFF,
                    size >> 8 & 0xFF,
                    size >> 16 & 7,
                    size >> 19 & 7,
                    size >> 22 & 1,
                    (s.bp[bp::GEN_MODE] >> 10 & 0xF) + 1,
                    s.bp[bp::BLEND_MODE] & 0xFFFF,
                    s.bp[bp::DEPTH_MODE] & 0x1F,
                    s.source
                )
            });
        }
    }

    /// Prints every draw and framebuffer copy of `frames` (counting from 1) to stderr.
    pub fn set_trace(&mut self, frames: std::ops::RangeInclusive<u64>) {
        self.trace = Some(frames);
    }

    fn tracing(&self) -> bool {
        self.tracing_frame(self.shown + 1)
    }

    fn tracing_frame(&self, frame: u64) -> bool {
        self.trace.as_ref().is_some_and(|r| r.contains(&frame))
    }

    /// One texture unit's setup, for traces.
    fn describe_map(&self, map: usize) -> String {
        let (bank, unit) = if map < 4 { (0x80, map) } else { (0xA0, map - 4) };
        let image0 = self.bp[bank + 8 + unit];
        let address = (self.bp[bank + 0x14 + unit] & 0xFF_FFFF) << 5;
        format!(
            "map{map} {address:08x} fmt {:x} {}x{}",
            image0 >> 20 & 0xF,
            (image0 & 0x3FF) + 1,
            (image0 >> 10 & 0x3FF) + 1
        )
    }

    /// Where a small draw lands on screen (framebuffer pixels) and the range of its first
    /// texture coordinate, worked out on the CPU from the vertices from `first` on.
    fn describe_placement(&self, first: usize) -> String {
        let f = |reg: usize| f32::from_bits(self.xf[reg]);
        let p = [f(0x1020), f(0x1021), f(0x1022), f(0x1023), f(0x1024), f(0x1025)];
        let ortho = self.xf[0x1026] != 0;
        let offset = self.bp[bp::SCISSOR_OFFSET];
        let (off_x, off_y) = ((offset & 0x3FF) as f32 * 2.0, ((offset >> 10) & 0x3FF) as f32 * 2.0);
        let (wd, ht, xo, yo) = (f(0x101A), f(0x101B), f(0x101D), f(0x101E));
        let (mut lo, mut hi) = ([f32::MAX; 4], [f32::MIN; 4]);
        for bytes in self.frame.vertices[first * VERTEX_SIZE..].chunks_exact(VERTEX_SIZE) {
            let v: crate::vertex::Vertex = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
            let row = v.matrix[0] as usize * 4;
            let m = |r: usize, c: usize| self.xf.get(row + r * 4 + c).map_or(0.0, |&w| f32::from_bits(w));
            let [x, y, z] = v.position;
            let e = [0, 1, 2].map(|r| m(r, 0) * x + m(r, 1) * y + m(r, 2) * z + m(r, 3));
            let (cx, cy, cw) = if ortho {
                (p[0] * e[0] + p[1], p[2] * e[1] + p[3], 1.0)
            } else {
                (p[0] * e[0] + p[1] * e[2], p[2] * e[1] + p[3] * e[2], -e[2])
            };
            let (sx, sy) = (xo + wd * cx / cw - off_x, yo + ht * cy / cw - off_y);
            for (i, value) in [sx, sy, v.texcoord[0][0], v.texcoord[0][1]].into_iter().enumerate() {
                lo[i] = lo[i].min(value);
                hi[i] = hi[i].max(value);
            }
        }
        format!(
            "screen ({:.1},{:.1})-({:.1},{:.1}) tc0 ({:.3},{:.3})-({:.3},{:.3})",
            lo[0], lo[1], hi[0], hi[1], lo[2], lo[3], hi[2], hi[3]
        )
    }

    /// Every TEV stage's raw setup: colour and alpha combiners, order, konst selection.
    fn describe_tev(&self) -> String {
        let stages = ((self.bp[bp::GEN_MODE] >> 10) & 0xF) as usize + 1;
        (0..stages)
            .map(|s| {
                let order = self.bp[bp::TEV_ORDER + s / 2] >> (12 * (s & 1)) & 0xFFF;
                let ksel = self.bp[0xF6 + s / 2] >> (10 * (s & 1) + 4) & 0x3FF;
                format!(
                    "s{s} c {:06x} a {:06x} ind {:06x} order {order:03x} ksel {ksel:03x}",
                    self.bp[0xC0 + 2 * s],
                    self.bp[0xC1 + 2 * s],
                    self.bp[0x10 + s]
                )
            })
            .collect::<Vec<_>>()
            .join(" ; ")
            + &if (self.bp[bp::GEN_MODE] >> 16) & 7 != 0 {
                format!(
                    " | ind order {:06x} scale {:06x} {:06x} | mtx {:06x?}",
                    self.bp[bp::IND_ORDER],
                    self.bp[0x25],
                    self.bp[0x26],
                    &self.bp[0x06..0x0F]
                )
            } else {
                String::new()
            }
    }

    /// The lighting setup, for traces: the first channel's control words, material and ambient
    /// colours, and the lights it uses (colour, position, direction, attenuation).
    fn describe_lights(&self) -> String {
        let reg = |r: usize| self.xf[0x1000 + r];
        let mask = |ctrl: u32| ((ctrl >> 2) & 15) | (((ctrl >> 11) & 15) << 4);
        let used = mask(reg(0x0E)) | mask(reg(0x10));
        let lights = (0..8).filter(|i| used >> i & 1 != 0).map(|i| {
            let word = |w: usize| self.xf[0x600 + 16 * i + w];
            let f = |w: usize| f32::from_bits(word(w));
            format!(
                "L{i} {:08x} at {:.0},{:.0},{:.0} to {:.2},{:.2},{:.2} cos {:.2},{:.2},{:.2} dist {:.2},{:.2},{:.2}",
                word(3), f(10), f(11), f(12), f(13), f(14), f(15), f(4), f(5), f(6), f(7), f(8), f(9)
            )
        });
        format!(
            "chan {:04x}/{:04x} mat {:08x} amb {:08x} | {}",
            reg(0x0E), reg(0x10), reg(0x0C), reg(0x0A), lights.collect::<Vec<_>>().join(" ; ")
        )
    }

    fn trace_draw(&self, topology: crate::frame::Topology, index_count: u32, used: u8, first_vertex: usize) {
        if index_count <= 12 {
            eprintln!("[gx-trace]   {} | {} | ras {:?} konst {:?}", self.describe_placement(first_vertex), self.describe_tev(), self.tev_colors, self.tev_konst);
        }
        let gen_mode = self.bp[bp::GEN_MODE];
        let stages = ((gen_mode >> 10) & 0xF) + 1;
        let indirect = (gen_mode >> 16) & 7;
        let maps: Vec<String> = (0..8).filter(|m| used & (1 << m) != 0).map(|m| self.describe_map(m)).collect();
        let ind_cmds: Vec<String> =
            (0..stages as usize).map(|s| self.bp[0x10 + s]).filter(|&c| c != 0).map(|c| format!("{c:06x}")).collect();
        eprintln!(
            "[gx-trace] draw {topology:?} {index_count} idx | tev {stages} ind {indirect} {ind_cmds:?} | {} | blend {:04x} z {:02x} cull {} alpha {:06x} fog {} zmode {:x} ztex {:x}/{:06x} | proj {} vp {:?}",
            maps.join(", "),
            self.bp[bp::BLEND_MODE] & 0xFFFF,
            self.bp[bp::DEPTH_MODE] & 0x1F,
            gen_mode >> 14 & 3,
            self.bp[0xF3],
            self.bp[0xF1] >> 21 & 7,
            self.bp[bp::PE_CONTROL],
            self.bp[bp::ZTEX_MODE],
            self.bp[bp::ZTEX_BIAS],
            {
                let p = |i: u32| f32::from_bits(self.xf[0x1020 + i as usize]);
                if self.xf[0x1026] == 0 {
                    format!("persp {:.4} {:.4}", p(0), p(1))
                } else {
                    // Left and right edges, top and bottom: where clip x and y reach -1 and 1.
                    let (l, r) = ((-1.0 - p(1)) / p(0), (1.0 - p(1)) / p(0));
                    let (t, b) = ((1.0 - p(3)) / p(2), (-1.0 - p(3)) / p(2));
                    format!("ortho x {l:.1}..{r:.1} y {t:.1}..{b:.1}")
                }
            } + " | " + &self.describe_lights(),
            [0x101A, 0x101B, 0x101D, 0x101E].map(|r| f32::from_bits(self.xf[r]) as i32),
        );
    }

    /// Attaches a renderer. Without one, draws are only counted.
    pub fn set_sink(&mut self, sink: FrameSink) {
        self.sink = Some(sink);
    }

    /// Shows the HD texture pack's copies, for the textures whose keys are given, or none.
    pub fn set_hd_pack(&mut self, keys: Option<std::sync::Arc<std::collections::HashSet<u64>>>) {
        self.textures.set_hd_pack(keys);
    }

    /// The HD pack switched on or off while the game runs (see
    /// [`crate::texture::TextureCache::switch_hd_pack`]).
    pub fn switch_hd_pack(&mut self, keys: Option<std::sync::Arc<std::collections::HashSet<u64>>>) {
        self.textures.switch_hd_pack(keys);
    }

    /// Uses the player's own texture pack, or none (see [`crate::texture::TextureCache::set_community_pack`]).
    pub fn set_community_pack(&mut self, pack: Option<std::sync::Arc<sb4_hd::community::Pack>>) {
        self.textures.set_community_pack(pack);
    }

    /// Writes every texture shown from now on to `dump`, once each, or stops doing so.
    pub fn set_texture_dump(&mut self, dump: Option<std::sync::Arc<sb4_hd::dump::Dumper>>) {
        self.textures.set_texture_dump(dump);
    }

    /// See [`crate::texture::TextureCache::set_material_keys`].
    pub fn set_material_keys(&mut self, wanted: bool) {
        self.textures.set_material_keys(wanted);
    }

    /// Repaints the textures `replacements` names (the button prompts), or none.
    pub fn set_replacements(&mut self, replacements: Option<std::sync::Arc<dyn crate::texture::Replacements>>) {
        self.textures.set_replacements(replacements);
    }

    /// Size in bytes of one vertex for vertex format `vat`, from the current descriptors.
    pub fn vertex_size(&self, vat: usize) -> u32 {
        Loader::new(&self.cp, vat).size as u32
    }

    /// Appends bytes written to the pipe and processes every complete command.
    pub fn write(&mut self, bytes: &[u8], mem: Mem, markers: &mut Vec<Marker>) {
        let started = self.timing.map(|_| std::time::Instant::now());
        self.write_bytes(bytes, mem, markers);
        if let (Some(total), Some(started)) = (&mut self.timing, started) {
            *total += started.elapsed();
        }
    }

    fn write_bytes(&mut self, bytes: &[u8], mem: Mem, markers: &mut Vec<Marker>) {
        if self.desynced {
            return;
        }
        let kept = &bytes[bytes.len().saturating_sub(TAIL)..];
        let at = (self.tail_total + bytes.len() - kept.len()) % TAIL;
        let first = kept.len().min(TAIL - at);
        self.tail[at..at + first].copy_from_slice(&kept[..first]);
        self.tail[..kept.len() - first].copy_from_slice(&kept[first..]);
        self.tail_total += bytes.len();
        if self.pending.is_empty() && self.need <= bytes.len() {
            // Whole commands go straight from what was written.
            let (used, need) = self.run(bytes, mem, markers, true);
            if !self.desynced {
                self.pending.extend_from_slice(&bytes[used..]);
                self.need = need;
            }
            return;
        }
        self.pending.extend_from_slice(bytes);
        if self.pending.len() < self.need {
            return;
        }
        let mut data = std::mem::take(&mut self.pending);
        let (used, need) = self.run(&data, mem, markers, true);
        if !self.desynced {
            data.drain(..used);
            self.pending = data;
            self.need = need;
        }
    }

    /// Length of the command at the start of `rest`, or of its header if the header is not all
    /// there yet. `None` for a byte that is not a command.
    fn command_len(&mut self, rest: &[u8]) -> Option<usize> {
        Some(match rest[0] {
            op::NOP | op::INVALIDATE_CACHE => 1,
            op::LOAD_CP => 6,
            op::LOAD_XF => {
                if rest.len() < 5 {
                    5
                } else {
                    5 + 4 * (be16(&rest[1..]) as usize + 1)
                }
            }
            op::LOAD_INDEXED_A | op::LOAD_INDEXED_B | op::LOAD_INDEXED_C | op::LOAD_INDEXED_D => 5,
            op::CALL_LIST => 9,
            op::LOAD_BP => 5,
            op::DRAW_FIRST..=op::DRAW_LAST => {
                if rest.len() < 3 {
                    3
                } else {
                    3 + be16(&rest[1..]) as usize * self.cached_vertex_size((rest[0] & 7) as usize)
                }
            }
            _ => return None,
        })
    }

    /// Processes commands in `data`. Returns how many bytes were consumed and, if a command
    /// is incomplete, how many bytes it needs counted from its start.
    fn run(&mut self, data: &[u8], mem: Mem, markers: &mut Vec<Marker>, top_level: bool) -> (usize, usize) {
        let mut at = 0;
        while at < data.len() {
            let rest = &data[at..];
            let Some(len) = self.command_len(rest) else {
                eprintln!("[gx] unknown command byte {:#04x}; graphics command stream lost", rest[0]);
                eprintln!("[gx]   in {}, at byte {at} of {}", if top_level { "the FIFO" } else { "a display list" }, data.len());
                for i in 0..self.history.len() {
                    let r = self.history[(self.history_next + i) % self.history.len()];
                    if r.len != 0 {
                        eprintln!("[gx]   after {}", r.describe());
                    }
                }
                let from = at.saturating_sub(48);
                eprintln!("[gx]   bytes from {from}: {:02x?}", &data[from..(at + 16).min(data.len())]);
                if top_level {
                    let (len, start) = (self.tail_total.min(TAIL), self.tail_total.saturating_sub(TAIL));
                    let tail: Vec<String> = (start..start + len).map(|i| format!("{:02x}", self.tail[i % TAIL])).collect();
                    eprintln!("[gx]   last pipe bytes: {}", tail.join(""));
                }
                self.desynced = top_level;
                return (data.len(), 0);
            };
            if rest.len() < len {
                return (at, len);
            }
            if rest[0] == op::NOP {
                self.execute(&rest[..len], mem, markers, top_level);
                at += len;
                continue;
            }
            let whole = self.tracing() || self.recorder.as_ref().is_some_and(|r| r.now.is_some());
            if !top_level && matches!(rest[0], op::DRAW_FIRST..=op::DRAW_LAST) && self.sink.is_some() && self.geometry_on && !whole {
                at += self.draw_run(rest, at, mem);
                continue;
            }
            let mut head = [0u8; 9];
            head[..len.min(9)].copy_from_slice(&rest[..len.min(9)]);
            let vat = (rest[0] & 7) as usize;
            self.history[self.history_next] = Recent {
                head,
                len,
                descriptors: [self.cp[0x50], self.cp[0x60], self.cp[0x70 + vat], self.cp[0x80 + vat], self.cp[0x90 + vat]],
            };
            self.history_next = (self.history_next + 1) % self.history.len();
            self.source = if top_level { 0 } else { self.list.wrapping_add(at as u32) };
            self.execute(&rest[..len], mem, markers, top_level);
            at += len;
        }
        (at, 0)
    }

    fn execute(&mut self, cmd: &[u8], mem: Mem, markers: &mut Vec<Marker>, top_level: bool) {
        let shown = self.shown;
        self.execute_now(cmd, mem, markers, top_level);
        // What a called list holds was recorded as it ran.
        if self.recorder.is_some() && cmd[0] != op::CALL_LIST {
            if let Some(recording) = self.recording() {
                recording.command(cmd);
            }
            if self.shown != shown {
                self.turn_recording();
            }
        }
    }

    fn execute_now(&mut self, cmd: &[u8], mem: Mem, markers: &mut Vec<Marker>, top_level: bool) {
        match cmd[0] {
            // (What the console needs before it sees arrays rewritten.)
            op::INVALIDATE_CACHE => self.geometry.begin_epoch(),
            op::LOAD_CP => {
                let (register, value) = (cmd[1] as usize, be32(&cmd[2..]));
                if self.cp[register] != value {
                    self.cp[register] = value;
                    // The descriptors and formats; array bases and strides are read as they are used.
                    if (crate::vertex::cp::MATRIX_INDEX_A..crate::vertex::cp::ARRAY_BASE).contains(&register) {
                        self.loaders = Default::default();
                    }
                }
            }
            op::LOAD_XF => {
                let count = be16(&cmd[1..]) as usize + 1;
                let base = be16(&cmd[3..]) as usize;
                self.write_xf(base, count, |i| be32(&cmd[5 + 4 * i..]));
            }
            op::LOAD_INDEXED_A | op::LOAD_INDEXED_B | op::LOAD_INDEXED_C | op::LOAD_INDEXED_D => {
                let array = 12 + ((cmd[0] - op::LOAD_INDEXED_A) >> 3) as usize;
                let word = be32(&cmd[1..]);
                let (index, count, base) = (word >> 16, ((word >> 12) & 0xF) as usize + 1, (word & 0xFFF) as usize);
                let src = (self.cp[0xA0 + array] & 0x3FFF_FFFF).wrapping_add(index * (self.cp[0xB0 + array] & 0xFF));
                if let Some(bytes) = mem.bytes(src, 4 * count as u32) {
                    self.note(Read::Matrix, src, bytes);
                    self.write_xf(base, count, |i| be32(&bytes[4 * i..]));
                }
            }
            op::CALL_LIST => {
                let (addr, size) = (be32(&cmd[1..]), be32(&cmd[5..]));
                if top_level && size > 0 {
                    if let Some(list) = mem.bytes(addr, size) {
                        self.stats.display_lists += 1;
                        self.geometry.begin_list();
                        self.list = addr;
                        self.run(list, mem, markers, false);
                        self.list = 0;
                    }
                }
            }
            op::LOAD_BP => {
                let word = be32(&cmd[1..]);
                self.load_bp((word >> 24) as usize, word & 0x00FF_FFFF, mem, markers);
            }
            op::DRAW_FIRST..=op::DRAW_LAST => {
                let count = be16(&cmd[1..]) as usize;
                self.stats.primitives += 1;
                self.stats.vertices += count as u64;
                if self.sink.is_some() && count > 0 {
                    self.draw(cmd[0], &cmd[3..], count, mem);
                }
            }
            _ => {}
        }
    }

    /// Writes `count` words of transform memory from `base`, and marks the blocks that hold
    /// words that changed.
    fn write_xf(&mut self, base: usize, count: usize, word: impl Fn(usize) -> u32) {
        let (mut first, mut end) = (usize::MAX, 0);
        for i in 0..count {
            if let Some(slot) = self.xf.get_mut(base + i) {
                let value = word(i);
                if *slot != value {
                    *slot = value;
                    first = first.min(base + i);
                    end = base + i + 1;
                }
            }
        }
        for (i, &(lo, hi)) in XF_BLOCKS.iter().enumerate() {
            if first < hi && end > lo {
                self.dirty |= 1 << i;
            }
        }
    }

    fn load_bp(&mut self, register: usize, value: u32, mem: Mem, markers: &mut Vec<Marker>) {
        if register == bp::MASK {
            self.bp_mask = value;
            return;
        }
        let before = self.bp[register];
        let value = (before & !self.bp_mask) | (value & self.bp_mask);
        self.bp_mask = 0xFF_FFFF;
        self.bp[register] = value;
        if value != before {
            self.dirty |= 1 << BLOCK_BP;
            // The setup of the texture units, and what decides which are used.
            if matches!(register, bp::GEN_MODE | bp::IND_ORDER..=0x2F | 0x80..=0xBF) {
                self.bound = None;
            }
        }
        match register {
            bp::DONE if value & 2 != 0 => {
                self.stats.frames += 1;
                // The game waits for what is drawn before it, here and at a token, to rewrite
                // what that was drawn from.
                self.geometry.begin_epoch();
                markers.push(Marker::DrawDone);
            }
            bp::TOKEN => {
                self.geometry.begin_epoch();
                markers.push(Marker::Token { value: value as u16, interrupt: false });
            }
            bp::TOKEN_INTERRUPT => {
                self.geometry.begin_epoch();
                self.token_at = Some(self.frame.commands.len());
                markers.push(Marker::Token { value: value as u16, interrupt: true });
            }
            bp::COPY_EXECUTE => self.copy(value, mem),
            bp::TLUT_LOAD => {
                self.bound = None;
                let src = (self.bp[bp::TLUT_SOURCE] & 0xFF_FFFF) << 5;
                let dst = ((value & 0x3FF) << 9) as usize;
                let len = ((value >> 10) & 0x7FF) * 32;
                if let Some(bytes) = mem.bytes(src, len) {
                    self.note(Read::Palette, src, bytes);
                    let end = (dst + bytes.len()).min(self.tmem.len());
                    if dst < end {
                        self.tmem[dst..end].copy_from_slice(&bytes[..end - dst]);
                    }
                }
            }
            0xE0..=0xE7 => {
                let reg = (register - bp::TEV_COLOR) / 2;
                let bank = if value >> 23 & 1 != 0 { &mut self.tev_konst } else { &mut self.tev_colors };
                let (low, high) = (sign11(value & 0x7FF), sign11(value >> 12 & 0x7FF));
                let before = bank[reg];
                if register % 2 == 0 {
                    bank[reg][0] = low; // R
                    bank[reg][3] = high; // A
                } else {
                    bank[reg][2] = low; // B
                    bank[reg][1] = high; // G
                }
                if bank[reg] != before {
                    self.dirty |= 1 << BLOCK_EXTRA;
                }
            }
            _ => {}
        }
    }

    /// Appends changed register blocks to the frame and records where each one starts.
    fn flush_blocks(&mut self) {
        if self.dirty == 0 {
            return;
        }
        let consts = &mut self.frame.consts;
        let offsets = [
            &mut self.blocks.matrices,
            &mut self.blocks.normals,
            &mut self.blocks.post,
            &mut self.blocks.lights,
            &mut self.blocks.xf_regs,
            &mut self.blocks.bp,
            &mut self.blocks.extra,
        ];
        for (i, offset) in offsets.into_iter().enumerate() {
            if self.dirty & (1 << i) == 0 {
                continue;
            }
            *offset = consts.len() as u32;
            match i {
                BLOCK_BP => consts.extend_from_slice(&self.bp),
                BLOCK_EXTRA => {
                    let start = consts.len();
                    consts.resize(start + extra::SIZE, 0);
                    for r in 0..4 {
                        for c in 0..4 {
                            consts[start + extra::COLORS + 4 * r + c] = self.tev_colors[r][c] as u32;
                            consts[start + extra::KONST + 4 * r + c] = self.tev_konst[r][c] as u32;
                        }
                    }
                }
                _ => {
                    let (lo, hi) = XF_BLOCKS[i];
                    consts.extend_from_slice(&self.xf[lo..hi]);
                }
            }
        }
        self.dirty = 0;
    }

    fn render_state(&self) -> RenderState {
        let f = |reg: usize| f32::from_bits(self.xf[reg]);
        let (tl, br) = (self.bp[bp::SCISSOR_TL], self.bp[bp::SCISSOR_BR]);
        let (top, left) = ((tl & 0x7FF) as i32, (tl >> 12 & 0x7FF) as i32);
        let (bottom, right) = ((br & 0x7FF) as i32, (br >> 12 & 0x7FF) as i32);
        let offset = self.bp[bp::SCISSOR_OFFSET];
        let off_x = wrapped_offset((offset & 0x3FF) as i32 * 2, left, right);
        let off_y = wrapped_offset((offset >> 10 & 0x3FF) as i32 * 2, top, bottom);
        let scissor = Rect { x: left - off_x, y: top - off_y, width: (right - left + 1).max(0), height: (bottom - top + 1).max(0) };
        let (wd, ht, xo, yo) = (f(0x101A), f(0x101B), f(0x101D), f(0x101E));
        let viewport = [xo - wd - off_x as f32, yo + ht - off_y as f32, 2.0 * wd, -2.0 * ht];
        RenderState {
            blend: self.bp[bp::BLEND_MODE] & 0xFFFF | if self.bp[bp::CONSTANT_ALPHA] >> 8 & 1 != 0 { CONSTANT_ALPHA } else { 0 },
            depth: self.bp[bp::DEPTH_MODE] & 0x1F,
            cull: (self.bp[bp::GEN_MODE] >> 14 & 3) as u8,
            has_alpha: self.bp[bp::PE_CONTROL] & 7 == 1,
            viewport: viewport.map(f32::to_bits),
            scissor,
            depth_from_texture: self.depth_from_texture(),
            cutout: self.draws_cut_out(),
        }
    }

    /// Texture units the current TEV setup samples.
    fn used_texture_maps(&self) -> u8 {
        let gen_mode = self.bp[bp::GEN_MODE];
        let stages = ((gen_mode >> 10) & 0xF) as usize + 1;
        let mut used = 0u8;
        for s in 0..stages {
            let order = self.bp[bp::TEV_ORDER + s / 2] >> (12 * (s & 1));
            if order >> 6 & 1 != 0 {
                used |= 1 << (order & 7);
            }
        }
        used | self.indirect_texture_maps()
    }

    /// Texture units the current indirect stages read offsets from.
    fn indirect_texture_maps(&self) -> u8 {
        let indirect = ((self.bp[bp::GEN_MODE] >> 16) & 7) as usize;
        (0..indirect.min(4)).fold(0, |used, i| used | 1 << ((self.bp[bp::IND_ORDER] >> (6 * i)) & 7))
    }

    /// The texture in unit `map`; as a `picture`, what a texture pack has for it.
    fn bind_texture(&mut self, map: usize, mem: Mem, picture: bool) -> TextureBinding {
        let (bank, unit) = if map < 4 { (0x80, map) } else { (0xA0, map - 4) };
        let mode0 = self.bp[bank + unit];
        let mode1 = self.bp[bank + 4 + unit];
        let image0 = self.bp[bank + 8 + unit];
        let image3 = self.bp[bank + 0x14 + unit];
        let tlut = self.bp[bank + 0x18 + unit];
        let smoothed = mode0 >> 4 & 1 != 0;
        let copies = match (picture, smoothed) {
            (false, _) => Copies::None,
            (true, false) => Copies::Players,
            (true, true) => Copies::All,
        };

        let width = (image0 & 0x3FF) + 1;
        let height = (image0 >> 10 & 0x3FF) + 1;
        let fmt = image0 >> 20 & 0xF;
        let address = (image3 & 0xFF_FFFF) << 5;
        let max_levels = 32 - width.max(height).leading_zeros();
        let levels = if (mode0 >> 5) & 3 != 0 { ((mode1 >> 8 & 0xFF) / 16 + 1).min(max_levels) } else { 1 };
        let size: u32 = (0..levels).map(|l| texture::level_size(fmt, (width >> l).max(1), (height >> l).max(1))).sum();
        if !Mem::is_ram(address, size) {
            return TextureBinding::default();
        }
        let binding = |id| TextureBinding { id, sampler: sampler::pack(mode0, mode1) };
        if let Some(id) = self.copied_texture(address, fmt, width, height, mem) {
            return binding(id);
        }
        // Not a copy as it was made: if it reads a copy's memory all the same, the copy is
        // written there first, and the texture is read from memory like any other.
        if self.copies_to_ram != CopiesToRam::Never {
            self.settle_copies(address, size, (fmt, width, height, levels), mem);
        }
        // Obtain the slice after readback, which can overwrite the same guest RAM.
        let Some(data) = mem.bytes(address, size) else { return TextureBinding::default() };
        self.note(Read::Texture, address, data);

        let (palette, tlut_key) = if texture::is_paletted(fmt) {
            let offset = ((tlut & 0x3FF) << 9) as usize;
            let entries = match fmt {
                texture::format::C4 => 16,
                texture::format::C8 => 256,
                _ => 16384,
            };
            let end = (offset + 2 * entries).min(self.tmem.len());
            (&self.tmem[offset.min(end)..end], offset as u32 | (tlut >> 10 & 3) << 16)
        } else {
            (&[][..], 0)
        };
        let key = TextureKey { address, width, height, format: fmt, levels, mipmapped: (mode0 >> 5) & 3 != 0, tlut: tlut_key };
        let id = self.textures.resolve(key, data, palette, copies, self.frame_number + 1, &mut self.frame.uploads, &mut self.frame.evictions);
        binding(id)
    }

    /// The framebuffer copy at `address`, if the game reads it back in the format it was made
    /// in and nothing else has been written over it since. Padded copies must be read back row by row.
    fn copied_texture(&mut self, address: u32, format: u32, width: u32, height: u32, mem: Mem) -> Option<u64> {
        let frame = self.frame_number + 1;
        let copy = self.copies.get_mut(&address)?;
        if copy.rows.span != copy.size || (copy.format, copy.width, copy.height) != (format, width, height) || self.copies_to_ram == CopiesToRam::Always {
            return None;
        }
        if copy.checked.0 != frame {
            copy.checked = (frame, mem.bytes(address, copy.size).is_some_and(|data| copy.still_there(data)));
        }
        if !copy.checked.1 {
            self.retired.push(copy.id);
            self.copies.remove(&address);
            return None;
        }
        copy.used = frame;
        Some(copy.id)
    }

    /// Writes into memory the copies whose memory a texture of `size` bytes at `address` reads,
    /// when it is not one of them as it was made (`texture`: its format, size and levels, for
    /// the census). Call with nothing of the draw being made in the frame yet.
    fn settle_copies(&mut self, address: u32, size: u32, texture: (u32, u32, u32, u32), mem: Mem) {
        let end = u64::from(address) + u64::from(size);
        // (Seldom any, so seldom anything to allocate.)
        let found: Vec<u32> = self
            .copies
            .iter()
            .filter(|&(&at, copy)| u64::from(at) < end && u64::from(address) < u64::from(at) + u64::from(copy.rows.span) && !copy.in_ram)
            .map(|(&at, _)| at)
            .collect();
        for at in found {
            let written = self.write_back(at, mem);
            if self.census.is_some() {
                let (format, width, height, levels) = texture;
                self.census((5, u64::from(at) << 32 | u64::from(address), u64::from(format) << 40 | u64::from(width) << 20 | u64::from(height) | u64::from(written) << 63), |_| {
                    format!(
                        "a texture at {address:08x} (format {format:x}, {width}x{height}, {levels} levels) reads the memory of the copy at {at:08x} another way: {}",
                        if written { "the copy was written to memory" } else { "the memory was not the copy's any more (or the copy could not be had)" }
                    )
                });
            }
        }
    }

    /// Writes the copy at `address` into memory, as the console's copy does, so that it can be
    /// read as another texture than it was made as, or by the game's own code. The renderer
    /// hands the copy back: the frame so far is sent off for it and the game waits, so nothing
    /// of the draw being made may be in the frame yet. Returns whether the copy is in memory.
    ///
    /// If something else was written there since the copy, the copy is gone, as on the console,
    /// where that would have overwritten it: nothing is written, and the copy is dropped.
    fn write_back(&mut self, address: u32, mem: Mem) -> bool {
        let Some(copy) = self.copies.get(&address) else { return false };
        if copy.in_ram {
            return true;
        }
        let (id, format, width, height, size, rows) = (copy.id, copy.format, copy.width, copy.height, copy.size, copy.rows);
        if !mem.bytes(address, rows.span).is_some_and(|ram| copy.still_there(ram)) {
            self.retired.push(id);
            self.copies.remove(&address);
            return false;
        }
        if self.readback_failures >= READBACK_TRIES || self.sink.is_none() {
            return false;
        }
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        self.frame.commands.push(Command::ReadCopy(CopyRead { id, width, height, reply }));
        self.finish_frame(false);
        let bytes = answer.recv_timeout(READBACK_WAIT).ok().and_then(|rgba| texture::encode_level(format, width, height, &rgba));
        let Some(bytes) = bytes.filter(|b| b.len() == size as usize) else {
            self.readback_failures += 1;
            let given_up = if self.readback_failures >= READBACK_TRIES { "; copies are no longer written to memory" } else { "" };
            eprintln!("[gx] the renderer did not hand back the framebuffer copy at {address:08x}{given_up}");
            return false;
        };
        self.readback_failures = 0;
        // The CPU may have reloaded the scene while the GPU was answering.
        if !self.copies.get(&address).is_some_and(|c| c.id == id && mem.bytes(address, rows.span).is_some_and(|ram| c.still_there(ram))) {
            if self.copies.get(&address).is_some_and(|c| c.id == id) {
                self.retired.push(id);
                self.copies.remove(&address);
            }
            return false;
        }
        rows.write(mem, address, &bytes);
        let frame = self.frame_number + 1;
        if let Some(copy) = self.copies.get_mut(&address) {
            // Padded copies are read as RAM from here on, never bound directly.
            copy.hash = (rows.span == size).then(|| texture::hash_bytes(&bytes, 0));
            copy.in_ram = true;
            copy.checked = (frame, true);
        }
        true
    }

    /// The layout of vertex format `vat` for the descriptors as they are.
    fn loader(&mut self, vat: usize) -> &Loader {
        let cp = &self.cp;
        self.loaders[vat].get_or_insert_with(|| Loader::new(cp, vat))
    }

    fn cached_vertex_size(&mut self, vat: usize) -> usize {
        self.loader(vat).size
    }

    /// A draw the game wrote to the pipe (or one of a run that is not kept): its vertices go
    /// into the frame.
    fn draw(&mut self, opcode: u8, data: &[u8], count: usize, mem: Mem) {
        // Too few vertices to make anything.
        if index_count((opcode >> 3) & 7, count as u32) == 0 {
            return;
        }
        self.resolve_textures(mem);
        let vat = (opcode & 7) as usize;
        self.loader(vat);
        let base = (self.frame.vertices.len() / VERTEX_SIZE) as u32;
        let loader = self.loaders[vat].as_ref().unwrap();
        let mut footprint = Footprint::default();
        loader.decode(data, count, &self.cp, mem, &mut self.frame.vertices, &mut footprint);
        if self.recorder.is_some() {
            for (_, from, to) in footprint.used() {
                if let Some(bytes) = mem.bytes(from, to.wrapping_sub(from)) {
                    self.note(Read::Vertices, from, bytes);
                }
            }
        }
        let first_index = self.frame.indices.len() as u32;
        let topology = primitive((opcode >> 3) & 7, base, count as u32, &mut self.frame.vertices, &mut self.frame.indices);
        let index_count = self.frame.indices.len() as u32 - first_index;
        if index_count == 0 {
            return;
        }
        // (Only a cut-out asks it, as `emit_draw` decides from these same registers: every vertex
        // looked over for nothing, else.)
        let within_one = if self.draws_cut_out() { coordinates_within_one(&self.frame.vertices[base as usize * VERTEX_SIZE..]) } else { 0 };
        self.emit_draw(mem, topology, first_index, index_count, 0, base as usize, within_one);
    }

    /// Whether what is drawn now is a cut-out: solid, with holes where its texture says so.
    fn draws_cut_out(&self) -> bool {
        self.bp[bp::BLEND_MODE] & 1 == 0 && cuts_out(self.bp[bp::ALPHA_TEST])
    }

    /// Stops textures wrapping round in a cut-out that shows one copy of them at most. Filtering at
    /// the edge of a repeated texture mixes in the opposite edge: a line narrower than a pixel of
    /// the console's, but plain to see at a higher resolution where the quarters of a flower meet.
    fn clamp_single_copies(&self, textures: &mut [TextureBinding; 8], used: u8, within_one: u8) {
        let identity = |base: usize, rows: usize| {
            (0..rows).all(|r| (0..4).all(|c| self.xf.get(base + 4 * r + c).is_some_and(|&w| f32::from_bits(w) == if r == c { 1.0 } else { 0.0 })))
        };
        // Coordinate `n` as the pixel side gets it is a vertex's own, unchanged.
        let plain = |n: usize| {
            let info = self.xf[0x1040 + n];
            let (kind, source) = (info >> 4 & 7, (info >> 7 & 31) as usize);
            let per_vertex_matrix = self.cp[crate::vertex::cp::VCD_LOW] >> (1 + n) & 1 != 0;
            let index = if n < 4 { self.xf[0x1018] >> (6 + 6 * n) } else { self.xf[0x1019] >> (6 * (n - 4)) } & 63;
            let post = self.xf[0x1012] & 1 == 0 || identity(0x500 + (self.xf[0x1050 + n] & 63) as usize * 4, 3);
            kind == 0
                && (5..13).contains(&source)
                && within_one >> (source - 5) & 1 != 0
                && !per_vertex_matrix
                && identity(index as usize * 4, 2)
                && post
        };
        if self.bp[bp::GEN_MODE] >> 16 & 7 != 0 {
            return;
        }
        let mut repeats = !used;
        let stages = ((self.bp[bp::GEN_MODE] >> 10) & 0xF) as usize + 1;
        for s in 0..stages {
            let order = self.bp[bp::TEV_ORDER + s / 2] >> (12 * (s & 1));
            if order >> 6 & 1 != 0 && !plain((order >> 3 & 7) as usize) {
                repeats |= 1 << (order & 7);
            }
        }
        for (map, binding) in textures.iter_mut().enumerate() {
            if repeats >> map & 1 == 0 {
                binding.sampler = sampler::clamped(binding.sampler);
            }
        }
    }

    /// Whether the draws now made take their depth from a texture (see [`RenderState`]).
    fn depth_from_texture(&self) -> bool {
        // A Z texture reaches the depth buffer only when depth is tested after texturing.
        self.bp[bp::ZTEX_MODE] >> 2 & 3 != 0 && self.bp[bp::PE_CONTROL] >> 6 & 1 == 0 && self.bp[bp::DEPTH_MODE] & 1 != 0
    }

    /// Finds the textures the draw about to be made samples, before anything of it goes into
    /// the frame: binding one can end the frame (see [`Self::write_back`]). The draw itself
    /// then finds them known.
    fn resolve_textures(&mut self, mem: Mem) {
        if self.sink.is_some() {
            self.current_textures(mem, self.depth_from_texture());
        }
    }

    /// The textures the units the current setup samples are bound to, and which units those are.
    /// A draw that reads depth from a texture binds every unit to its exact texture.
    fn current_textures(&mut self, mem: Mem, depth_from_texture: bool) -> ([TextureBinding; 8], u8) {
        if let Some((at, depth, textures, used)) = self.bound {
            if at == self.frame_number + 1 && depth == depth_from_texture {
                return (textures, used);
            }
        }
        let mut textures = [TextureBinding::default(); 8];
        let used = self.used_texture_maps();
        // HD copies only stand in for colours: indirect offsets and depth values stay exact.
        let exact = if depth_from_texture { 0xFF } else { self.indirect_texture_maps() };
        for (map, binding) in textures.iter_mut().enumerate() {
            if used & (1 << map) != 0 {
                *binding = self.bind_texture(map, mem, exact & (1 << map) == 0);
            }
        }
        // (The frame may have ended while they were bound: they are the new frame's.)
        self.bound = Some((self.frame_number + 1, depth_from_texture, textures, used));
        (textures, used)
    }

    /// Adds a draw of `index_count` indices from `first_index` in the state the registers are
    /// in. `geometry` is the kept geometry it reads, or 0 for this frame's own vertices, which
    /// start at vertex `first_vertex`.
    fn emit_draw(&mut self, mem: Mem, topology: Topology, first_index: u32, index_count: u32, geometry: u64, first_vertex: usize, within_one: u8) {
        self.flush_blocks();
        let state = self.render_state();
        let (mut textures, used) = self.current_textures(mem, state.depth_from_texture);
        if state.cutout && within_one != 0 {
            self.clamp_single_copies(&mut textures, used, within_one);
        }
        if geometry == 0 && self.tracing() {
            self.trace_draw(topology, index_count, used, first_vertex);
        }
        if self.census.is_some() {
            self.census_draw(topology);
        }

        // Consecutive draws with the same state become one.
        let after_token = self.token_at == Some(self.frame.commands.len());
        if let (0, false, Some(Command::Draw(last))) = (geometry, after_token, self.frame.commands.last_mut()) {
            if last.geometry == 0
                && last.topology == topology
                && last.blocks == self.blocks
                && last.state == state
                && last.textures == textures
                && last.first_index + last.index_count == first_index
            {
                last.index_count += index_count;
                return;
            }
        }
        let source = self.source;
        self.frame.commands.push(Command::Draw(Draw {
            source,
            topology,
            first_index,
            index_count,
            blocks: self.blocks,
            state,
            textures,
            geometry,
            six_bits: false,
        }));
        if self.frame.commands.len() >= MAX_COMMANDS {
            self.finish_frame(false);
        }
    }

    /// Finds the run of draws at the start of `rest`, without decoding anything.
    fn scan_run(&mut self, rest: &[u8]) -> Run {
        let mut run = Run { len: 0, topology: Topology::Triangles, index_count: 0, source_offset: 0, draws: 0, vertices: 0, vats: 0 };
        let mut at = 0;
        let mut first = true;
        while at < rest.len() {
            match rest[at] {
                op::NOP => at += 1,
                opcode @ op::DRAW_FIRST..=op::DRAW_LAST => {
                    if rest.len() - at < 3 {
                        break;
                    }
                    let vat = (opcode & 7) as usize;
                    let count = be16(&rest[at + 1..]);
                    let len = 3 + count as usize * self.cached_vertex_size(vat);
                    let kind = (opcode >> 3) & 7;
                    let topology = primitive_topology(kind);
                    if at + len > rest.len() || (!first && topology != run.topology) {
                        break;
                    }
                    if first {
                        run.topology = topology;
                        first = false;
                    }
                    let indices = index_count(kind, count);
                    if indices > 0 && run.index_count == 0 {
                        run.source_offset = at;
                    }
                    run.index_count += indices;
                    run.draws += 1;
                    run.vertices += count;
                    run.vats |= 1 << vat;
                    at += len;
                    run.len = at;
                }
                _ => break,
            }
        }
        run
    }

    /// Decodes the draws of `run`, which starts at `rest`, appending their vertices to `vertices`
    /// and indices (counting from the first vertex in `vertices`) to `indices`.
    #[allow(clippy::too_many_arguments)]
    fn decode_run(
        loaders: &[Option<Loader>; 8],
        cp: &[u32; 256],
        rest: &[u8],
        run: &Run,
        mem: Mem,
        vertices: &mut Vec<u8>,
        indices: &mut Vec<u32>,
        footprint: &mut Footprint,
    ) {
        // Room for everything at once: a run can hold a whole model, and growing by doubling
        // copies it again and again.
        let (mut at, mut wanted) = (0, 0usize);
        while at < run.len {
            let opcode = rest[at];
            if opcode == op::NOP {
                at += 1;
                continue;
            }
            let loader = loaders[(opcode & 7) as usize].as_ref().unwrap();
            let count = be16(&rest[at + 1..]);
            at += 3 + count as usize * loader.size;
            if index_count((opcode >> 3) & 7, count) > 0 {
                wanted += count as usize;
            }
        }
        vertices.reserve(wanted * VERTEX_SIZE);
        let mut at = 0;
        while at < run.len {
            let opcode = rest[at];
            if opcode == op::NOP {
                at += 1;
                continue;
            }
            let loader = loaders[(opcode & 7) as usize].as_ref().unwrap();
            let count = be16(&rest[at + 1..]);
            let data = &rest[at + 3..at + 3 + count as usize * loader.size];
            at += 3 + data.len();
            let kind = (opcode >> 3) & 7;
            if index_count(kind, count) > 0 {
                let base = (vertices.len() / VERTEX_SIZE) as u32;
                loader.decode(data, count as usize, cp, mem, vertices, footprint);
                primitive(kind, base, count, vertices, indices);
            }
        }
    }

    /// Draws the run of draws at the start of `rest`, `at` bytes into the display list being
    /// run, from kept geometry if it is kept, and keeps it if it can be. Returns the bytes the
    /// run took.
    fn draw_run(&mut self, rest: &[u8], at: usize, mem: Mem) -> usize {
        let run = self.scan_run(rest);
        if run.index_count != 0 {
            self.resolve_textures(mem);
        }
        let address = self.list.wrapping_add(at as u32);
        self.stats.primitives += run.draws as u64;
        self.stats.vertices += run.vertices as u64;
        if run.index_count == 0 {
            return run.len;
        }
        let mut layout = self.geometry.take_scratch();
        layout_words(&self.cp, run.vats, &mut layout);
        self.source = address.wrapping_add(run.source_offset as u32);

        let hit = self.geometry.find(mem, address, run.len as u32, &layout, &mut self.retired_geometry);
        if let Some(kept) = hit {
            if self.geometry.checking() {
                self.check_run(kept, rest, &run, mem, address);
            }
            self.emit_draw(mem, kept.topology, 0, kept.index_count, kept.id, 0, kept.within_one);
        } else {
            // Decoded into vertices of its own: kept as they are, or put into the frame's when not.
            let (mut vertices, mut indices) = std::mem::take(&mut self.decoded);
            let mut footprint = Footprint::default();
            Self::decode_run(&self.loaders, &self.cp, rest, &run, mem, &mut vertices, &mut indices, &mut footprint);
            let index_count = indices.len() as u32;
            let template = Kept {
                id: 0,
                topology: run.topology,
                index_count,
                source_offset: run.source_offset as u32,
                draws: run.draws,
                vertices: run.vertices,
                within_one: 0,
            };
            let bytes = vertices.len() + 4 * index_count as usize;
            // (A kept run may be a cut-out the next time it is drawn.)
            let within_one = || coordinates_within_one(&vertices);
            let reference = || (vertices.clone(), indices.clone());
            let kept = self.geometry.keep(mem, address, run.len as u32, &layout, &footprint, template, bytes, within_one, reference);
            match kept {
                Some(kept) => {
                    self.frame.geometry_uploads.push(GeometryUpload { id: kept.id, vertices, indices });
                    self.emit_draw(mem, kept.topology, 0, kept.index_count, kept.id, 0, kept.within_one);
                }
                None => {
                    let within_one = if self.draws_cut_out() { coordinates_within_one(&vertices) } else { 0 };
                    let (first_vertex, first_index) = (self.frame.vertices.len() / VERTEX_SIZE, self.frame.indices.len());
                    self.frame.vertices.extend_from_slice(&vertices);
                    self.frame.indices.extend(indices.iter().map(|i| i + first_vertex as u32));
                    self.emit_draw(mem, run.topology, first_index as u32, index_count, 0, first_vertex, within_one);
                    vertices.clear();
                    indices.clear();
                    self.decoded = (vertices, indices);
                }
            }
        }
        self.geometry.give_scratch(layout);
        run.len
    }

    /// Checking: decodes a kept run again and compares it with what was kept.
    fn check_run(&mut self, kept: Kept, rest: &[u8], run: &Run, mem: Mem, address: u32) {
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        Self::decode_run(&self.loaders, &self.cp, rest, run, mem, &mut vertices, &mut indices, &mut Footprint::default());
        let same = self.geometry.reference(kept.id).is_some_and(|r| r.0 == vertices && r.1 == indices);
        if !same {
            self.geometry.stats.mismatches += 1;
            let at = self.geometry.reference(kept.id).and_then(|r| r.0.iter().zip(&vertices).position(|(a, b)| a != b));
            eprintln!(
                "[geometry-check] frame {}: run at {address:08x} ({} bytes, {} draws) differs from what was kept (first differing vertex byte {at:?}, {} against {} bytes)",
                self.frame_number + 1,
                run.len,
                run.draws,
                self.geometry.reference(kept.id).map_or(0, |r| r.0.len()),
                vertices.len(),
            );
        }
    }

    /// An embedded-framebuffer copy: to the display (ends the frame) or to a texture, with an
    /// optional clear of the copied region afterwards.
    fn copy(&mut self, execute: u32, mem: Mem) {
        if self.card && execute >> 14 & 1 != 0 && self.sink.is_some() {
            self.draw_card(mem);
        }
        let (src, size) = (self.bp[bp::COPY_SOURCE], self.bp[bp::COPY_SIZE]);
        let rect = Rect {
            x: (src & 0x3FF) as i32,
            y: (src >> 10 & 0x3FF) as i32,
            width: (size & 0x3FF) as i32 + 1,
            height: (size >> 10 & 0x3FF) as i32 + 1,
        };
        let to_display = execute >> 14 & 1 != 0;
        if to_display {
            self.stats.presents += 1;
        }
        if self.tracing() {
            eprintln!(
                "[gx-trace] copy {:?} to {} | exec {execute:06x} fmt {:x} half {} clear {} intensity {} | dest {:08x} stride {} | pixel format {:x} | filter {:?} gamma {}",
                rect,
                if to_display { "display" } else { "texture" },
                (execute >> 4 & 7) | (execute >> 3 & 1) << 3,
                execute >> 9 & 1,
                execute >> 11 & 1,
                execute >> 15 & 1,
                (self.bp[bp::COPY_DEST] & 0xFF_FFFF) << 5,
                self.bp[0x4D] & 0x3FF,
                self.bp[bp::PE_CONTROL] & 7,
                CopyFilter::from_registers(self.bp[bp::COPY_FILTER], self.bp[bp::COPY_FILTER + 1], execute).weights,
                copy_gamma(execute),
            );
        }
        if self.census.is_some() {
            let filter = [self.bp[0x53], self.bp[0x54]];
            let pixel_format = self.bp[bp::PE_CONTROL] & 7;
            let key = (4, u64::from(execute & !(1 << 11)) | u64::from(pixel_format) << 32 | u64::from(rect.width as u32) << 40 | u64::from(rect.height as u32) << 52, u64::from(filter[0]) | u64::from(filter[1]) << 24);
            self.census(key, |s| {
                let w: Vec<u32> = (0..7).map(|i| if i < 4 { filter[0] >> (6 * i) & 63 } else { filter[1] >> (6 * (i - 4)) & 63 }).collect();
                format!(
                    "copy of {}x{} at {},{} to {}: format {:x}, pixel format {pixel_format}, half {}, intensity bits {:x}, gamma {}, clamp {:x}, y scale {} ({}), field {}, filter {w:?}, to {:08x}",
                    rect.width,
                    rect.height,
                    rect.x,
                    rect.y,
                    if to_display { "the display" } else { "a texture" },
                    (execute >> 4 & 7) | (execute >> 3 & 1) << 3,
                    execute >> 9 & 1,
                    execute >> 15 & 3,
                    execute >> 7 & 3,
                    execute & 3,
                    execute >> 10 & 1,
                    s.bp[0x4E] & 0x1FF,
                    execute >> 12 & 3,
                    (s.bp[bp::COPY_DEST] & 0xFF_FFFF) << 5,
                )
            });
        }
        if self.sink.is_none() {
            return;
        }
        let filter = CopyFilter::from_registers(self.bp[bp::COPY_FILTER], self.bp[bp::COPY_FILTER + 1], execute);
        if to_display {
            self.frame.commands.push(Command::Present { source: rect, filter, gamma: copy_gamma(execute) });
        } else {
            self.copy_to_texture(rect, execute, filter, mem);
        }
        if execute >> 11 & 1 != 0 {
            let (ar, gb) = (self.bp[bp::CLEAR_AR], self.bp[bp::CLEAR_GB]);
            let blend = self.bp[bp::BLEND_MODE];
            let depth = self.bp[bp::DEPTH_MODE];
            self.frame.commands.push(Command::Clear(Clear {
                rect,
                color: [ar as u8, (gb >> 8) as u8, gb as u8, (ar >> 8) as u8],
                clear_color: blend >> 3 & 1 != 0,
                clear_alpha: blend >> 4 & 1 != 0,
                depth: (depth >> 4 & 1 != 0).then(|| (self.bp[bp::CLEAR_Z] & 0xFF_FFFF) as f32 / 16_777_215.0),
            }));
        }
        if to_display {
            self.finish_frame(true);
        }
    }

    /// Draws the test card (see [`crate::card`]) into the frame, and leaves every register as
    /// the game has it.
    fn draw_card(&mut self, mem: Mem) {
        let registers = (self.cp, self.bp, self.xf.clone(), self.tev_colors, self.tev_konst);
        let counted = (self.stats, self.source);
        // The card's texture is the renderer's copy, whatever is asked for the game's own
        // copies, and is never written to memory: its address only names it, and it is
        // dropped again here.
        let copies_to_ram = std::mem::replace(&mut self.copies_to_ram, CopiesToRam::Never);
        self.card = false;
        self.run(&crate::card::commands(), mem, &mut Vec::new(), true);
        self.card = true;
        self.copies_to_ram = copies_to_ram;
        if let Some(copy) = self.copies.remove(&crate::card::TEXTURE_ADDRESS) {
            self.retired.push(copy.id);
        }
        (self.cp, self.bp, self.xf, self.tev_colors, self.tev_konst) = registers;
        (self.stats, self.source) = counted;
        self.dirty = ALL_BLOCKS;
        self.bound = None;
        self.loaders = Default::default();
    }

    /// A copy to a texture. The texture the game will read back is made on the GPU, at the
    /// address the copy goes to; RAM is only cleared (see [`CopyRows::clear`]).
    fn copy_to_texture(&mut self, source: Rect, execute: u32, filter: CopyFilter, mem: Mem) {
        let format = (execute >> 4 & 7) | (execute >> 3 & 1) << 3;
        let half = execute >> 9 & 1 != 0;
        let width = (source.width as u32 >> half as u32).max(1);
        let height = (source.height as u32 >> half as u32).max(1);
        let address = (self.bp[bp::COPY_DEST] & 0xFF_FFFF) << 5;
        let texture_format = texture::copy_texture_format(format);
        // On the console the copy overwrites whatever it lands on, so earlier copies there are
        // gone, apart from the same copy again, which redraws the same texture. (Where the new
        // copy covers only part of an older one, the console still has the rest of the older
        // one's bytes. Here they are not written to memory for that, which would cost a wait
        // for the renderer each time a buffer is copied to in another size; `SB4_COPIES=ram`
        // has them.)
        let size = texture_format.map_or(0, |f| texture::level_size(f, width, height));
        let same = |c: &CopiedTexture| Some((c.format, c.width, c.height)) == texture_format.map(|f| (f, width, height));
        let row = texture_format.map_or(0, |f| texture::level_size(f, width, 1));
        let stride = if self.copies_to_ram == CopiesToRam::Never { 0 } else { (self.bp[bp::COPY_STRIDE] & 0x3ff) * 32 };
        let rows = CopyRows::new(size, row, stride);
        let end = address as u64 + rows.span.max(1) as u64;
        let mut reused = None;
        let retired = &mut self.retired;
        self.copies.retain(|&at, c| {
            if at == address && same(c) {
                reused = Some(c.id);
                return true;
            }
            let overlaps = (at as u64) < end && (address as u64) < at as u64 + c.rows.span.max(1) as u64;
            if overlaps {
                retired.push(c.id);
            }
            !overlaps
        });
        self.bound = None;
        let Some(texture_format) = texture_format else {
            return;
        };
        if !Mem::is_ram(address, rows.span) {
            if let Some(id) = reused {
                self.retired.push(id);
                self.copies.remove(&address);
            }
            return;
        }
        let frame = self.frame_number + 1;
        let id = reused.unwrap_or_else(|| {
            self.next_copy += 1;
            COPY_ID | self.next_copy
        });
        let hash = if self.copies_to_ram == CopiesToRam::Never {
            mem.bytes(address, size).map(|data| texture::hash_bytes(data, 0))
        } else {
            rows.clear(mem, address);
            None
        };
        self.copies.insert(
            address,
            CopiedTexture { id, format: texture_format, width, height, size, rows, hash, in_ram: false, used: frame, checked: (frame, true) },
        );
        let depth = self.bp[bp::PE_CONTROL] & 7 == 3;
        let detail = if depth { CopyDetail::Internal } else { self.copy_detail(source) };
        self.frame.commands.push(Command::CopyToTexture(TextureCopy {
            id,
            source,
            format,
            half,
            intensity: execute >> 15 & 1 != 0,
            depth,
            alpha: self.bp[bp::PE_CONTROL] & 7 == 1,
            width,
            height,
            filter,
            detail,
        }));
        if self.copies_to_ram == CopiesToRam::Always {
            self.write_back(address, mem);
        }
    }

    /// How finely to make a colour copy of `source` (see [`CopyDetail`]): at the console's
    /// resolution if it is a step of a glow. That is a copy of a part of the framebuffer where
    /// nothing but earlier copies was drawn, flat, since the copy before it (or the same part
    /// copied once more). Those draws are marked to keep six bits a channel where the
    /// framebuffer does.
    fn copy_detail(&mut self, source: Rect) -> CopyDetail {
        if source.width >= PICTURE_SIZE[0] || source.height >= PICTURE_SIZE[1] {
            return CopyDetail::Internal;
        }
        let commands = &self.frame.commands;
        let first = commands.iter().rposition(|c| !matches!(c, Command::Draw(_))).map_or(0, |at| at + 1);
        if first == commands.len() {
            return match commands.last() {
                Some(Command::CopyToTexture(last)) if last.source == source => last.detail,
                _ => CopyDetail::Internal,
            };
        }
        let flat = |d: &Draw| self.frame.consts.get(d.blocks.xf_regs as usize + PROJECTION_TYPE).is_some_and(|&kind| kind != 0);
        let read = |d: &Draw| d.textures.iter().map(|t| t.id).filter(|&id| id != 0).collect::<Vec<_>>();
        let mut averaged = false;
        for command in &commands[first..] {
            let Command::Draw(d) = command else { continue };
            let textures = read(d);
            if !flat(d) || textures.is_empty() || textures.iter().any(|id| id & COPY_ID == 0) {
                return CopyDetail::Internal;
            }
            // Copies of frames before this one are not looked for: they count as fine ones.
            let small = |id: &u64| {
                let made = commands[..first].iter().rev().find_map(|c| match c {
                    Command::CopyToTexture(copy) if copy.id == *id => Some(copy.detail),
                    _ => None,
                });
                matches!(made, Some(CopyDetail::Console { .. }))
            };
            averaged |= !textures.iter().all(small);
        }
        for command in &mut self.frame.commands[first..] {
            if let Command::Draw(d) = command {
                d.six_bits = d.state.has_alpha;
            }
        }
        CopyDetail::Console { averaged }
    }

    /// Sends the frame off to the renderer: `shown`, with the display copy that ends it, or
    /// before one, cut short.
    fn finish_frame(&mut self, shown: bool) {
        if self.sink.is_none() {
            return;
        }
        self.frame_number += 1;
        self.shown += u64::from(shown);
        if self.frame_number % 60 == 0 {
            self.textures.sweep(self.frame_number, &mut self.frame.evictions);
            self.geometry.sweep(&mut self.frame.geometry_evictions);
            let (now, retired) = (self.frame_number, &mut self.retired);
            self.copies.retain(|_, c| {
                let keep = now.saturating_sub(c.used) < COPY_KEEP_FRAMES;
                if !keep {
                    retired.push(c.id);
                }
                keep
            });
        }
        if shown && self.tracing_frame(self.shown) {
            eprintln!("[gx-trace] end of frame {}", self.shown);
        }
        let Some(sink) = self.sink.as_mut() else {
            return;
        };
        let mut frame = std::mem::replace(&mut self.frame, self.pool.take());
        frame.number = self.frame_number;
        frame.vr_head = crate::frame::vr_head();
        frame.vr_third_person = crate::frame::vr_third_person();
        frame.texture_pack = self.textures.take_pack_change();
        frame.picture = self.shown + u64::from(!shown);
        if !frame.peeks.is_empty() {
            frame.peek_answers = Some(self.peek_answers.clone());
        }
        self.token_at = None;
        sink(frame);
        // Draws in the frame just sent may still use these.
        self.frame.evictions.append(&mut self.retired);
        self.frame.geometry_evictions.append(&mut self.retired_geometry);
        self.dirty = ALL_BLOCKS;
        self.geometry.begin_frame(self.frame_number + 1);
        if self.frame_number % 300 == 0 {
            if let Some(total) = self.timing.as_mut() {
                let stats = self.geometry.stats;
                eprintln!(
                    "[gx-timing] frames {}-{}: {:.3} ms a frame in the command stream; {} runs kept, {stats:?}",
                    self.frame_number - 299,
                    self.frame_number,
                    total.as_secs_f64() * 1000.0 / 300.0,
                    self.geometry.len(),
                );
                *total = std::time::Duration::ZERO;
            } else if self.geometry.checking() {
                eprintln!("[geometry-check] frame {}: {} runs kept, {:?}", self.frame_number, self.geometry.len(), self.geometry.stats);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn load_cp(register: u8, value: u32) -> Vec<u8> {
        let mut v = vec![op::LOAD_CP, register];
        v.extend(value.to_be_bytes());
        v
    }

    fn load_bp(register: u32, value: u32) -> Vec<u8> {
        let mut v = vec![op::LOAD_BP];
        v.extend((register << 24 | value).to_be_bytes());
        v
    }

    fn triangle() -> Vec<u8> {
        let mut stream = load_cp(0x50, 1 << 9);
        stream.extend(load_cp(0x70, 1 | 4 << 1));
        stream.extend([0x90, 0x00, 0x03]);
        stream.extend([0u8; 36]);
        stream
    }

    #[test]
    fn vertex_sizes_follow_the_descriptors() {
        let mut gx = CommandStream::new();
        gx.cp[0x50] = 1 << 9;
        gx.cp[0x70] = 1 | 4 << 1;
        assert_eq!(gx.vertex_size(0), 12);
        gx.cp[0x50] = 1 | 1 << 9 | 2 << 11 | 1 << 13;
        gx.cp[0x60] = 3;
        gx.cp[0x70] = 1 | 4 << 1 | 5 << 14;
        assert_eq!(gx.vertex_size(0), 1 + 12 + 1 + 4 + 2);
        gx.cp[0x50] = 0;
        gx.cp[0x60] = 1 << 2;
        gx.cp[0x80 + 3] = 1 | 3 << 1;
        assert_eq!(gx.vertex_size(3), 4);
    }

    #[test]
    fn stream_is_split_across_writes_and_markers_are_reported() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let mut markers = Vec::new();
        let mut stream = triangle();
        stream.extend(load_bp(0x47, 0x1234));
        stream.extend(load_bp(0x45, 2));
        for byte in &stream {
            gx.write(&[*byte], mem, &mut markers);
        }
        assert_eq!(markers, vec![Marker::Token { value: 0x1234, interrupt: false }, Marker::DrawDone]);
        assert_eq!((gx.stats.primitives, gx.stats.vertices, gx.stats.frames), (1, 3, 1));
        assert!(gx.pending.is_empty());
    }

    #[test]
    fn display_lists_are_followed() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let mut markers = Vec::new();
        let mut list = load_bp(0x48, 7);
        list.resize(32, 0);
        mem.write_bytes(0x8000_4000, &list);
        let mut call = vec![op::CALL_LIST];
        call.extend(0x8000_4000u32.to_be_bytes());
        call.extend(32u32.to_be_bytes());
        gx.write(&call, mem, &mut markers);
        assert_eq!(markers, vec![Marker::Token { value: 7, interrupt: true }]);
        assert_eq!(gx.stats.display_lists, 1);
    }

    #[test]
    fn draws_know_the_display_list_they_came_from() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        let tri = triangle();
        let (setup, draw) = tri.split_at(12);
        // A no-op first, so the draw sits one byte into the list.
        let mut list = vec![op::NOP];
        list.extend(draw);
        list.resize(64, op::NOP);
        mem.write_bytes(0x8000_4000, &list);
        let mut s = setup.to_vec();
        s.push(op::CALL_LIST);
        s.extend(0x8000_4000u32.to_be_bytes());
        s.extend(64u32.to_be_bytes());
        s.extend(show());
        s.extend(draw);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        let frames = frames.lock().unwrap();
        let source = |f: &Frame| f.commands.iter().find_map(|c| if let Command::Draw(d) = c { Some(d.source) } else { None });
        assert_eq!(source(&frames[0]), Some(0x8000_4001));
        assert_eq!(source(&frames[1]), Some(0));
    }

    #[test]
    fn bp_mask_limits_the_next_write() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let mut markers = Vec::new();
        let mut s = load_bp(0x41, 0xABCDEF);
        s.extend(load_bp(0xFE, 0x0000FF));
        s.extend(load_bp(0x41, 0x000012));
        s.extend(load_bp(0x40, 0x000003));
        gx.write(&s, mem, &mut markers);
        assert_eq!(gx.bp[0x41], 0xABCD12);
        assert_eq!(gx.bp[0x40], 3);
    }

    /// A triangle sampling map 0: an `fmt` texture of `w`×`h` at `address`.
    fn textured_triangle(address: u32, fmt: u32, w: u32, h: u32) -> Vec<u8> {
        let mut s = load_bp(0x28, 1 << 6);
        s.extend(load_bp(0x88, (w - 1) | (h - 1) << 10 | fmt << 20));
        s.extend(load_bp(0x94, address >> 5));
        s.extend(triangle());
        s
    }

    fn copy(address: u32, w: u32, h: u32, execute: u32) -> Vec<u8> {
        let mut s = load_bp(0x49, 0);
        s.extend(load_bp(0x4A, (w - 1) | (h - 1) << 10));
        s.extend(load_bp(0x4B, address >> 5));
        s.extend(load_bp(0x52, execute));
        s
    }

    fn show() -> Vec<u8> {
        copy(0x0020_0000, 640, 480, 1 << 14)
    }

    /// Whether a copy went to this memory, and was not written there.
    fn only_cleared(mem: Mem, address: u32, size: u32) -> bool {
        mem.bytes(address, size).unwrap().iter().all(|&b| b == CLEARED)
    }

    fn collect(gx: &mut CommandStream) -> Arc<Mutex<Vec<Frame>>> {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink_frames = frames.clone();
        gx.set_sink(Box::new(move |f| sink_frames.lock().unwrap().push(f)));
        frames
    }

    /// A renderer that hands every framebuffer copy asked for back with `texel` in every place.
    fn collect_answering(gx: &mut CommandStream, texel: [u8; 4]) -> Arc<Mutex<Vec<Frame>>> {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink_frames = frames.clone();
        gx.set_sink(Box::new(move |f| {
            for command in &f.commands {
                if let Command::ReadCopy(read) = command {
                    read.reply.try_send(texel.repeat((read.width * read.height) as usize)).unwrap();
                }
            }
            sink_frames.lock().unwrap().push(f)
        }));
        frames
    }

    fn bound(f: &Frame, i: usize) -> u64 {
        match &f.commands[i] {
            Command::Draw(d) => d.textures[0].id,
            other => panic!("not a draw: {other:?}"),
        }
    }

    #[test]
    fn copies_to_textures_stand_in_for_ram_until_it_changes() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;
        const HALF: u32 = 1 << 9;

        // Frame 1: an A8 copy at half size, read back as I8.
        let mut s = copy(address, 128, 64, A8 | HALF);
        s.extend(textured_triangle(address, texture::format::I8, 64, 32));
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        // Frame 2: the same copy and read; the texture stays the same one.
        gx.write(&s, mem, &mut markers);
        // Frame 3: the CPU has put something else there.
        mem.write_bytes(address, &[2u8; 32]);
        let mut s = textured_triangle(address, texture::format::I8, 64, 32);
        s.extend(show());
        gx.write(&s, mem, &mut markers);

        let frames = frames.lock().unwrap();
        let Command::CopyToTexture(c) = frames[0].commands[0] else { panic!("no copy: {:?}", frames[0].commands) };
        assert_eq!((c.format, c.width, c.height, c.half, c.depth, c.intensity), (7, 64, 32, true, false, false));
        assert_eq!(c.source, Rect { x: 0, y: 0, width: 128, height: 64 });
        assert_eq!(c.filter, CopyFilter { weights: [0, 0, 0], clamp_top: false, clamp_bottom: false });
        assert_eq!(bound(&frames[0], 1), c.id);
        assert!(frames[0].uploads.is_empty());
        assert!(matches!(frames[1].commands[0], Command::CopyToTexture(again) if again.id == c.id));
        assert_eq!(bound(&frames[1], 1), c.id);
        assert_ne!(bound(&frames[2], 0), c.id);
        assert_eq!(frames[2].uploads.len(), 1);
        // The copy is dropped once the frame that last used it is drawn.
        assert!(frames[2].evictions.is_empty());
        assert_eq!(gx.frame.evictions, vec![c.id]);
        assert_eq!(frames.len(), 3);
    }

    #[test]
    fn a_copy_read_as_another_texture_is_written_to_memory_first() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect_answering(&mut gx, [0x50, 0, 0, 0x50]);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;
        const HALF: u32 = 1 << 9;

        // An A8 copy at half size (stored as I8, 64×32), read as I8: its memory is cleared, and no more.
        let mut s = copy(address, 128, 64, A8 | HALF);
        s.extend(textured_triangle(address, texture::format::I8, 64, 32));
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        assert!(only_cleared(mem, address, 2048));
        // Read as IA4, which takes each of its bytes for four bits of alpha and four of
        // intensity: the copy is asked back and written where the console has it, the frame
        // ending for that before anything of the draw is in it.
        let mut s = textured_triangle(address, texture::format::IA4, 64, 32);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        assert!(mem.bytes(address, 2048).unwrap().iter().all(|&b| b == 0x50));
        // As I8 again, and as a texture that lies in the middle of it: the copy is still the
        // texture it was made as, and memory has it for any other.
        let mut s = textured_triangle(address, texture::format::I8, 64, 32);
        s.extend(textured_triangle(address + 1024, texture::format::I8, 16, 8));
        s.extend(show());
        gx.write(&s, mem, &mut markers);

        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 4);
        // The frame cut short is no picture of its own: it leads up to the second.
        assert_eq!(frames.iter().map(|f| (f.number, f.picture)).collect::<Vec<_>>(), [(1, 1), (2, 2), (3, 2), (4, 3)]);
        let Command::CopyToTexture(c) = frames[0].commands[0] else { panic!("no copy: {:?}", frames[0].commands) };
        assert!(matches!(&frames[1].commands[..], [Command::ReadCopy(read)] if (read.id, read.width, read.height) == (c.id, 64, 32)));
        assert!(frames[1].vertices.is_empty() && frames[1].indices.is_empty());
        // The draw, whole, in the frame after: its registers, its vertices and its texture.
        let Command::Draw(draw) = &frames[2].commands[0] else { panic!("no draw: {:?}", frames[2].commands) };
        assert_ne!(draw.textures[0].id, c.id);
        assert_eq!((draw.first_index, draw.index_count, frames[2].vertices.len()), (0, 3, 3 * VERTEX_SIZE));
        assert_eq!(draw.blocks.bp as usize + 256, draw.blocks.extra as usize);
        assert_eq!(frames[2].uploads.len(), 1);
        assert_eq!(frames[2].uploads[0].rgba[..4], [0, 0, 0, 0x55]);
        assert_eq!(bound(&frames[3], 0), c.id);
        assert_eq!(frames[3].uploads[0].rgba[..4], [0x50; 4]);
        assert!(frames.iter().all(|f| f.evictions.is_empty()) && gx.frame.evictions.is_empty());
    }

    #[test]
    fn memory_written_since_a_copy_is_not_the_copys_to_write() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect_answering(&mut gx, [0x50; 4]);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;

        // A copy, and later a small texture loaded into the memory it went to (which the game
        // has freed and handed out again): the texture is what memory holds, and the copy is gone.
        let mut s = copy(address, 64, 32, A8);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        mem.write_bytes(address + 64, &[0x33; 64]);
        let mut s = textured_triangle(address + 64, texture::format::I8, 8, 8);
        s.extend(show());
        gx.write(&s, mem, &mut markers);

        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 2);
        let Command::CopyToTexture(c) = frames[0].commands[0] else { panic!("no copy: {:?}", frames[0].commands) };
        assert!(frames.iter().all(|f| f.commands.iter().all(|c| !matches!(c, Command::ReadCopy(_)))));
        assert_eq!(frames[1].uploads[0].rgba[..4], [0x33; 4]);
        assert!(only_cleared(mem, address, 64));
        assert_eq!(gx.frame.evictions, vec![c.id]);
    }

    #[test]
    fn memory_loaded_again_as_it_was_before_a_copy_is_not_the_copys() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect_answering(&mut gx, [0x50; 4]);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;

        // A scene was here, and is freed; the picture is copied into its place, to fade it out; and that is freed, and the
        // same scene loaded where it was: every byte is as it was before the copy.
        let scene: Vec<u8> = (0..2048).map(|i| (i * 7) as u8).collect();
        mem.write_bytes(address, &scene);
        let mut s = copy(address, 64, 32, A8);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        assert_ne!(mem.bytes(address, 2048).unwrap(), scene, "the copy lands on it, as on the console");
        mem.write_bytes(address, &scene);
        let mut s = textured_triangle(address + 64, texture::format::I8, 8, 8);
        s.extend(show());
        gx.write(&s, mem, &mut markers);

        assert_eq!(mem.bytes(address, 2048).unwrap(), scene);
        assert!(frames.lock().unwrap().iter().all(|f| f.commands.iter().all(|c| !matches!(c, Command::ReadCopy(_)))));
    }

    #[test]
    fn a_copy_spaced_in_memory_leaves_what_is_between_its_rows() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        gx.set_sink(Box::new(drop));
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;
        // 64 wide in I8: a row of blocks is 8 lines of 32 bytes. Here the next is 16 after it.
        let mut s = load_bp(0x4D, 16);
        s.extend(copy(address, 64, 32, A8));
        gx.write(&s, mem, &mut Vec::new());
        let written = |line: u32| mem.bytes(address + 32 * line, 32).unwrap();
        assert!((0..128).all(|line| *written(line) == [if line % 16 < 8 { CLEARED } else { 0 }; 32]));
        // The last row starts well beyond the end of the packed data. Neither
        // checking nor writing it may interpret the gaps as part of the copy.
        mem.fill(address + 8 * 32, 0x77, 8 * 32);
        let frames = collect_answering(&mut gx, [0x50; 4]);
        gx.settle_copies(address + 112 * 32, 32, (texture::format::I8, 8, 4, 1), mem);
        assert_eq!(*written(112), [0x50; 32]);
        assert_eq!(*written(8), [0x77; 32]);
        assert_eq!(*written(120), [0; 32]);
        assert_eq!(frames.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_renderer_that_does_not_answer_is_asked_three_times() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        // Frames are dropped as they come: the wait for a copy ends at once.
        gx.set_sink(Box::new(drop));
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;
        let mut s = copy(address, 64, 32, A8);
        s.extend(textured_triangle(address, texture::format::IA4, 64, 32));
        s.extend(textured_triangle(address, texture::format::I4, 64, 32));
        s.extend(show());
        let started = std::time::Instant::now();
        gx.write(&s, mem, &mut markers);
        assert!(started.elapsed() < READBACK_WAIT);
        assert_eq!(gx.readback_failures, 2);
        assert!(only_cleared(mem, address, 2048));
        // The frame was ended for each of the two.
        assert_eq!(gx.frame_number, 3);
        // A third failure is the last: after it nothing is asked, and no frame ended for it.
        let mut s = textured_triangle(address, texture::format::IA4, 64, 32);
        s.extend(textured_triangle(address, texture::format::I4, 64, 32));
        gx.write(&s, mem, &mut markers);
        assert_eq!((gx.readback_failures, gx.frame_number), (READBACK_TRIES, 4));
    }

    #[test]
    fn a_draw_of_nothing_asks_for_no_copy() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect_answering(&mut gx, [0x50; 4]);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;
        // A copy, and a "triangle" of two vertices that would read it as another texture.
        let mut s = copy(address, 64, 32, A8);
        let tri = textured_triangle(address, texture::format::IA4, 64, 32);
        s.extend(&tri[..tri.len() - 39]);
        s.extend([0x90, 0x00, 0x02]);
        s.extend([0u8; 24]);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].commands.iter().all(|c| !matches!(c, Command::ReadCopy(_) | Command::Draw(_))));
        assert!(frames[0].vertices.is_empty());
    }

    #[test]
    fn every_copy_can_be_written_to_memory_and_read_from_there() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        gx.copies_to_ram = CopiesToRam::Always;
        let frames = collect_answering(&mut gx, [0x90, 0x90, 0x90, 0x40]);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const RA8: u32 = 3 << 4;
        const CLEAR: u32 = 1 << 11;

        let mut s = copy(address, 8, 4, RA8 | CLEAR);
        s.extend(textured_triangle(address, texture::format::IA8, 8, 4));
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        gx.write(&s, mem, &mut markers);

        // IA8: alpha, then intensity.
        assert_eq!(mem.bytes(address, 64).unwrap(), [0x40, 0x90].repeat(32));
        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 4);
        // The copy and its way back end a frame; the clear the copy asks for comes after.
        let [Command::CopyToTexture(c), Command::ReadCopy(read)] = &frames[0].commands[..] else { panic!("{:?}", frames[0].commands) };
        assert_eq!(read.id, c.id);
        assert!(matches!(frames[1].commands[0], Command::Clear(_)));
        // The texture is read from memory, not the renderer's copy, which is made again in place.
        assert_ne!(bound(&frames[1], 1), c.id);
        assert_eq!(frames[1].uploads[0].rgba[..4], [0x90, 0x90, 0x90, 0x40]);
        assert!(matches!(&frames[2].commands[0], Command::CopyToTexture(again) if again.id == c.id));
        assert_eq!(bound(&frames[3], 1), bound(&frames[1], 1));
    }

    #[test]
    fn the_test_card_draws_lines_points_and_emboss_and_leaves_the_registers_alone() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        gx.card = true;
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        // The game's own state: a triangle's, and a line width of its own.
        let mut s = load_bp(0x22, 0x12_3456);
        s.extend(triangle());
        gx.write(&s, mem, &mut markers);
        let before = (gx.cp, gx.bp, gx.xf.clone());
        gx.write(&show(), mem, &mut markers);
        // (The display copy's own registers were written by `show`.)
        let mut expected = before.1;
        for register in [0x49, 0x4A, 0x4B, 0x52] {
            expected[register] = gx.bp[register];
        }
        assert!(gx.cp == before.0 && gx.bp == expected && gx.xf == before.2);
        assert!(gx.copies.is_empty());

        let frames = frames.lock().unwrap();
        let frame = &frames[0];
        let draws: Vec<&Draw> = frame.commands.iter().filter_map(|c| if let Command::Draw(d) = c { Some(d) } else { None }).collect();
        let count = |topology| draws.iter().filter(|d| d.topology == topology).map(|d| d.index_count).sum::<u32>();
        // Four fans of six spokes, a zigzag of eight segments, two see-through lines, two
        // textured ones; five plain points and three textured; all as two triangles each.
        assert_eq!(count(Topology::Lines), 6 * (4 * 6 + 8 + 2 + 2));
        assert_eq!(count(Topology::Points), 6 * (5 + 3));
        // The game's triangle, the plate and four squares, and the embossed rectangle.
        assert_eq!(count(Topology::Triangles), 3 + 6 * 5 + 6);
        let Some(Command::CopyToTexture(copy)) = frame.commands.iter().find(|c| matches!(c, Command::CopyToTexture(_))) else { panic!("no copy") };
        assert_eq!((copy.format, copy.width, copy.height, copy.source), (4, 32, 32, Rect { x: 48, y: 64, width: 32, height: 32 }));
        assert!(copy.filter.is_none());
        // The textured draws sample the copy, and the embossed one has an emboss coordinate.
        let textured: Vec<&&Draw> = draws.iter().filter(|d| d.textures[0].id == copy.id).collect();
        assert_eq!(textured.len(), 4);
        let emboss = draws.last().unwrap();
        let xf = &frame.consts[emboss.blocks.xf_regs as usize..][..0x58];
        assert_eq!((xf[0x3F], xf[0x41] >> 4 & 7), (2, 1));
        // Line widths and point sizes reach the renderer in the pixel-side registers.
        let widths: Vec<u32> = draws.iter().filter(|d| d.topology == Topology::Lines).map(|d| frame.consts[d.blocks.bp as usize + 0x22] & 0xFF).collect();
        assert_eq!(widths, [6, 18, 36, 60, 12, 30, 48]);
        assert!(matches!(frame.commands.last(), Some(Command::Present { .. })));
        // The card's copy goes once the frame that used it is drawn.
        assert_eq!(gx.frame.evictions, vec![copy.id]);
    }

    #[test]
    fn a_copy_over_another_copy_replaces_it() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        // (What is left of the first copy is not written to memory: see `copy_to_texture`.)
        gx.copies_to_ram = CopiesToRam::Never;
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        let address = 0x0010_0000;
        const A8: u32 = 7 << 4;
        const RGB565: u32 = 4 << 4;
        const NO_SUCH_FORMAT: u32 = 5 << 4 | 1 << 3; // 0xD

        // An I8 128×64 copy (8 KiB), then an RGB565 copy over its second half, in a framebuffer
        // that keeps alpha.
        let mut s = copy(address, 128, 64, A8);
        s.extend(load_bp(0x43, 1));
        s.extend(copy(address + 4096, 64, 32, RGB565));
        s.extend(textured_triangle(address, texture::format::I8, 128, 64));
        s.extend(textured_triangle(address + 4096, texture::format::RGB565, 64, 32));
        // A copy in a format no texture reads still lands there.
        s.extend(copy(address + 4096, 64, 32, NO_SUCH_FORMAT));
        s.extend(textured_triangle(address + 4096, texture::format::RGB565, 64, 32));
        s.extend(show());
        gx.write(&s, mem, &mut markers);

        let frames = frames.lock().unwrap();
        let commands = &frames[0].commands;
        let (Command::CopyToTexture(first), Command::CopyToTexture(second)) = (&commands[0], &commands[1]) else {
            panic!("no copies: {commands:?}")
        };
        assert_ne!(first.id, second.id);
        assert!(!first.alpha && second.alpha);
        let bound: Vec<u64> = commands[2..]
            .iter()
            .filter_map(|c| match c {
                Command::Draw(d) => Some(d.textures[0].id),
                _ => None,
            })
            .collect();
        assert_eq!(bound.len(), 3);
        assert_ne!(bound[0], first.id);
        assert_eq!(bound[1], second.id);
        assert_ne!(bound[2], second.id);
        assert_eq!(gx.frame.evictions, vec![first.id, second.id]);
    }

    #[test]
    fn a_texture_read_without_smoothing_keeps_its_own_texels() {
        let mem = Mem::new();
        let key = sb4_hd::texture_key(texture::format::I8, 8, 4, &[0; 32], None);
        let copies = |mode: u32| {
            let mut gx = CommandStream::new();
            gx.set_hd_pack(Some(Arc::new(std::collections::HashSet::from([key]))));
            let frames = collect(&mut gx);
            let mut s = load_bp(0x80, mode);
            s.extend(textured_triangle(0x0010_0000, texture::format::I8, 8, 4));
            s.extend(show());
            gx.write(&s, mem, &mut Vec::new());
            let frames = frames.lock().unwrap();
            frames[0].uploads.iter().map(|u| u.hd).collect::<Vec<_>>()
        };
        assert_eq!(copies(1 << 4 | 4 << 5), [Some(crate::frame::HdCopy::Built(key))]);
        assert_eq!(copies(0), [None]);
    }

    #[test]
    fn framebuffer_offsets_wrap_around() {
        // As the SDK sends them, with 342 added to everything: no offset, and a small one.
        assert_eq!(wrapped_offset(342, 342, 981), 342);
        assert_eq!(wrapped_offset(342 - 64, 342, 501), 278);
        // Line 464, as the game asks for it: 1926 is 342 - 464, around 2048.
        let offset = wrapped_offset(1926, 342, 797);
        assert_eq!(342 - offset, 464);
        // Nothing is in the framebuffer either way.
        assert_eq!(wrapped_offset(1100, 0, 100), 1100);
    }

    #[test]
    fn the_steps_of_a_glow_are_made_at_the_consoles_resolution() {
        const RGB565: u32 = 4 << 4;
        const HALF: u32 = 1 << 9;
        let flat = |on: u32| [&[0x10, 0, 0, 0x10, 0x26][..], &on.to_be_bytes()].concat();
        let (scene, small, again, blurred) = (0x0010_0000, 0x0020_0000, 0x0028_0000, 0x0030_0000);
        let run = |pixel_format: u32, projection: u32, first: &[u8]| {
            let mem = Mem::new();
            let mut gx = CommandStream::new();
            gx.copies_to_ram = CopiesToRam::Never;
            let frames = collect(&mut gx);
            let mut s = load_bp(0x43, pixel_format);
            // The scene, and half a copy of it.
            s.extend(flat(0));
            s.extend(triangle());
            s.extend(copy(scene, 640, 456, RGB565 | HALF));
            // Drawn small, and copied twice; that drawn again, and copied.
            s.extend(flat(projection));
            s.extend(first);
            s.extend(textured_triangle(scene, texture::format::RGB565, 320, 228));
            s.extend(copy(small, 160, 114, RGB565));
            s.extend(copy(again, 160, 114, RGB565 | HALF));
            s.extend(textured_triangle(small, texture::format::RGB565, 160, 114));
            s.extend(copy(blurred, 160, 114, RGB565));
            // Over the whole picture: that is the picture again, not a step of a glow.
            s.extend(textured_triangle(blurred, texture::format::RGB565, 160, 114));
            s.extend(copy(scene, 640, 456, RGB565));
            s.extend(show());
            gx.write(&s, mem, &mut Vec::new());
            let frames = frames.lock().unwrap();
            let details: Vec<_> = frames[0].commands.iter().filter_map(|c| if let Command::CopyToTexture(c) = c { Some(c.detail) } else { None }).collect();
            (details, the_draws(&frames[0]).iter().map(|d| d.six_bits).collect::<Vec<_>>())
        };
        use CopyDetail::{Console, Internal};
        let (averaged, middle) = (Console { averaged: true }, Console { averaged: false });
        assert_eq!(run(1, 1, &[]), (vec![Internal, averaged, averaged, middle, Internal], vec![false, true, true, false]));
        // A framebuffer of eight bits a channel keeps them.
        assert_eq!(run(0, 1, &[]), (vec![Internal, averaged, averaged, middle, Internal], vec![false; 4]));
        // Things in space with a copy on them are no step of a glow.
        assert_eq!(run(1, 0, &[]), (vec![Internal; 5], vec![false; 4]));
        // Nor is a region something else was drawn in as well.
        let mut plain = load_bp(0x28, 0);
        plain.extend(triangle());
        assert_eq!(run(1, 1, &plain), (vec![Internal, Internal, Internal, averaged, Internal], vec![false, false, false, true, false]));
    }

    const LIST: u32 = 0x8000_4000;
    const ARRAY: u32 = 0x8000_2000;

    /// Registers for draws of indexed positions (8-bit indices, `format` for the components).
    fn indexed_setup(format: u32) -> Vec<u8> {
        let mut s = load_cp(0x50, 2 << 9);
        s.extend(load_cp(0x70, 1 | format << 1));
        s.extend(load_cp(0xA0, ARRAY & 0x3FFF_FFFF));
        s.extend(load_cp(0xB0, 12));
        s
    }

    fn call_list(address: u32, size: u32) -> Vec<u8> {
        let mut s = vec![op::CALL_LIST];
        s.extend(address.to_be_bytes());
        s.extend(size.to_be_bytes());
        s
    }

    /// A display list of one triangle over three indices, padded with no-ops.
    fn write_triangle_list(mem: Mem, indices: [u8; 3]) {
        let mut list = vec![0x90, 0, 3];
        list.extend(indices);
        list.resize(32, op::NOP);
        mem.write_bytes(LIST, &list);
    }

    fn write_array(mem: Mem, positions: &[[f32; 3]]) {
        let bytes: Vec<u8> = positions.iter().flatten().flat_map(|v| v.to_be_bytes()).collect();
        mem.write_bytes(ARRAY, &bytes);
    }

    fn the_draws(frame: &Frame) -> Vec<&Draw> {
        frame.commands.iter().filter_map(|c| if let Command::Draw(d) = c { Some(d) } else { None }).collect()
    }

    fn positions(vertices: &[u8]) -> Vec<[f32; 3]> {
        vertices.chunks(VERTEX_SIZE).map(|v| std::array::from_fn(|i| f32::from_le_bytes(v[4 * i..4 * i + 4].try_into().unwrap()))).collect()
    }

    /// Runs `frames` frames that each call the list once, with the array as `array`.
    fn play(gx: &mut CommandStream, mem: Mem, frames: usize) {
        let mut markers = Vec::new();
        for _ in 0..frames {
            let mut s = indexed_setup(4);
            s.extend(call_list(LIST, 32));
            s.extend(show());
            gx.write(&s, mem, &mut markers);
        }
    }

    const ARRAY_A: [[f32; 3]; 4] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [2.0, 2.0, 2.0]];

    #[test]
    fn an_unchanged_list_is_kept_and_drawn_from_what_was_kept() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        write_array(mem, &ARRAY_A);
        write_triangle_list(mem, [0, 1, 2]);
        play(&mut gx, mem, 14);

        let frames = frames.lock().unwrap();
        // Kept as soon as it is seen, once, and drawn from that.
        let kept = &frames[0];
        assert_eq!(kept.geometry_uploads.len(), 1);
        assert!(kept.vertices.is_empty());
        let id = kept.geometry_uploads[0].id;
        assert_eq!(positions(&kept.geometry_uploads[0].vertices), [ARRAY_A[0], ARRAY_A[1], ARRAY_A[2]]);
        assert_eq!(kept.geometry_uploads[0].indices, [0, 1, 2]);
        for f in frames.iter() {
            let draws = the_draws(f);
            assert_eq!(draws.len(), 1);
            assert_eq!((draws[0].geometry, draws[0].index_count, draws[0].source), (id, 3, LIST));
        }
        assert!(frames[1..].iter().all(|f| f.geometry_uploads.is_empty() && f.vertices.is_empty()));
        assert_eq!((gx.stats.primitives, gx.stats.vertices), (14, 42));
    }

    #[test]
    fn a_changed_list_or_array_is_decoded_again_and_kept_again() {
        for change in ["list", "array"] {
            let mem = Mem::new();
            let mut gx = CommandStream::new();
            let frames = collect(&mut gx);
            write_array(mem, &ARRAY_A);
            write_triangle_list(mem, [0, 1, 2]);
            play(&mut gx, mem, 12);
            let id = frames.lock().unwrap()[0].geometry_uploads[0].id;
            let moved = [ARRAY_A[0], ARRAY_A[1], [5.0, 5.0, 5.0], ARRAY_A[3]];
            let expected = match change {
                "list" => {
                    write_triangle_list(mem, [3, 1, 2]);
                    [ARRAY_A[3], ARRAY_A[1], ARRAY_A[2]]
                }
                _ => {
                    write_array(mem, &moved);
                    [moved[0], moved[1], moved[2]]
                }
            };
            play(&mut gx, mem, 12);
            let frames = frames.lock().unwrap();
            // The first frame after the change is drawn from fresh vertices; the next one drops the old run.
            assert!(frames[12].geometry_evictions.is_empty(), "{change}");
            assert_eq!(frames[13].geometry_evictions, [id], "{change}");
            assert!(the_draws(&frames[12]).iter().all(|d| d.geometry == 0), "{change}");
            assert_eq!(positions(&frames[12].vertices), expected, "{change}");
            // Once the memory has settled again it is kept again, as another run.
            assert!(frames[13..22].iter().all(|f| f.geometry_uploads.is_empty() && !f.vertices.is_empty()), "{change}");
            let again = &frames[22].geometry_uploads;
            assert_eq!(again.len(), 1, "{change}");
            assert_ne!(again[0].id, id, "{change}");
            assert_eq!(positions(&again[0].vertices), expected, "{change}");
        }
    }

    #[test]
    fn an_array_rewritten_within_a_frame_is_never_drawn_stale() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        let (first, second) = (ARRAY_A, [[9.0, 9.0, 9.0], [8.0, 8.0, 8.0], [7.0, 7.0, 7.0], [6.0, 6.0, 6.0]]);
        write_triangle_list(mem, [0, 1, 2]);
        // The same list, called twice a frame over arrays that differ and are the same each frame.
        for _ in 0..30 {
            write_array(mem, &first);
            let mut s = indexed_setup(4);
            s.extend(call_list(LIST, 32));
            gx.write(&s, mem, &mut markers);
            write_array(mem, &second);
            let mut s = call_list(LIST, 32);
            s.extend(show());
            gx.write(&s, mem, &mut markers);
        }
        let frames = frames.lock().unwrap();
        let mut kept = std::collections::HashMap::new();
        for f in frames.iter() {
            for up in &f.geometry_uploads {
                kept.insert(up.id, (positions(&up.vertices), up.indices.clone()));
            }
            let streamed = (positions(&f.vertices), f.indices.clone());
            // The positions the frame draws, in order.
            let mut drawn = Vec::new();
            for d in the_draws(f) {
                let (vertices, indices) = if d.geometry == 0 { &streamed } else { &kept[&d.geometry] };
                drawn.extend((d.first_index..d.first_index + d.index_count).map(|i| vertices[indices[i as usize] as usize]));
            }
            assert_eq!(drawn, [first[0], first[1], first[2], second[0], second[1], second[2]], "frame {}", f.number);
        }
    }

    #[test]
    fn other_descriptors_make_another_run_from_the_same_list() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        write_array(mem, &ARRAY_A);
        write_triangle_list(mem, [0, 1, 2]);
        play(&mut gx, mem, 12);
        let id = frames.lock().unwrap()[0].geometry_uploads[0].id;
        // Positions as 16-bit integers with no fraction instead of floats.
        let mut s = indexed_setup(3);
        s.extend(call_list(LIST, 32));
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        play(&mut gx, mem, 1);
        let frames = frames.lock().unwrap();
        let (other, back) = (&frames[12], &frames[13]);
        assert_eq!(other.geometry_uploads.len(), 1);
        let other_id = other.geometry_uploads[0].id;
        assert_ne!(other_id, id);
        assert_eq!(the_draws(other)[0].geometry, other_id);
        assert_ne!(positions(&other.geometry_uploads[0].vertices), positions(&frames[0].geometry_uploads[0].vertices));
        // Back to the first: the run kept for it is used again, nothing is made.
        assert!(back.geometry_uploads.is_empty());
        assert_eq!(the_draws(back)[0].geometry, id);
    }

    #[test]
    fn runs_not_used_for_a_long_time_are_dropped() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        write_array(mem, &ARRAY_A);
        write_triangle_list(mem, [0, 1, 2]);
        play(&mut gx, mem, 12);
        let id = frames.lock().unwrap()[0].geometry_uploads[0].id;
        for _ in 0..700 {
            gx.write(&show(), mem, &mut markers);
        }
        let frames = frames.lock().unwrap();
        let dropped: Vec<usize> = frames.iter().enumerate().filter(|(_, f)| f.geometry_evictions == [id]).map(|(i, _)| i).collect();
        // Last used in frame 12; dropped by the first sweep (every 60 frames) 600 frames after.
        assert_eq!(dropped, [(12 + 600usize).div_ceil(60) * 60 - 1]);
    }

    #[test]
    fn one_sided_alpha_tests_cut_shapes_out() {
        let test = |op: u32, a: u32, b: u32| cuts_out(op << 22 | b << 19 | a << 16 | 0x80_80);
        assert!(test(0, 6, 3)); // at least, and at most
        assert!(test(0, 4, 7)); // above, and anything
        assert!(test(1, 6, 0)); // at least, or never
        assert!(!test(0, 7, 7)); // off
        assert!(!test(1, 6, 7)); // or anything
        assert!(!test(0, 5, 7)); // different from
        assert!(!test(2, 6, 3)); // one but not the other
    }

    #[test]
    fn z_textures_write_depth_only_when_depth_is_tested_after_texturing() {
        let mut gx = CommandStream::new();
        gx.bp[bp::ZTEX_MODE] = 2 << 2 | 2; // replace, 24-bit
        gx.bp[bp::DEPTH_MODE] = 1 | 7 << 1 | 1 << 4;
        assert!(gx.render_state().depth_from_texture);
        gx.bp[bp::PE_CONTROL] = 1 << 6; // depth tested before texturing
        assert!(!gx.render_state().depth_from_texture);
        gx.bp[bp::PE_CONTROL] = 0;
        gx.bp[bp::DEPTH_MODE] = 0;
        assert!(!gx.render_state().depth_from_texture);
        gx.bp[bp::DEPTH_MODE] = 1;
        gx.bp[bp::ZTEX_MODE] = 2;
        assert!(!gx.render_state().depth_from_texture);
    }

    #[test]
    fn display_copy_sends_a_frame_with_its_draws() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink_frames = frames.clone();
        gx.set_sink(Box::new(move |f| sink_frames.lock().unwrap().push(f)));
        let mut markers = Vec::new();
        let mut s = triangle();
        s.extend(triangle()); // same state: merged into one draw
        s.extend(load_bp(0x49, 0));
        s.extend(load_bp(0x4A, 639 | 479 << 10));
        s.extend(load_bp(0x41, 1 << 3 | 1 << 4));
        s.extend(load_bp(0x52, 1 << 14 | 1 << 11));
        gx.write(&s, mem, &mut markers);

        let frames = frames.lock().unwrap();
        assert_eq!(frames.len(), 1);
        let f = &frames[0];
        assert_eq!(f.vertices.len(), 6 * VERTEX_SIZE);
        assert!(matches!(&f.commands[0], Command::Draw(d) if d.index_count == 6));
        assert!(matches!(f.commands[1], Command::Present { source: Rect { width: 640, height: 480, .. }, .. }));
        assert!(matches!(f.commands[2], Command::Clear(c) if c.clear_color && c.clear_alpha && c.depth.is_none()));
    }

    fn resolve(frames: &[Frame]) -> Vec<(u64, Vec<[f32; 3]>, Vec<u64>)> {
        let mut kept = std::collections::HashMap::new();
        let mut out = Vec::new();
        for f in frames {
            for up in &f.geometry_uploads {
                kept.insert(up.id, (positions(&up.vertices), up.indices.clone()));
            }
            let streamed = (positions(&f.vertices), f.indices.clone());
            let mut drawn = Vec::new();
            let mut ids = Vec::new();
            for d in the_draws(f) {
                ids.push(d.geometry);
                let (vertices, indices) = if d.geometry == 0 { &streamed } else { &kept[&d.geometry] };
                drawn.extend((d.first_index..d.first_index + d.index_count).map(|i| vertices[indices[i as usize] as usize]));
            }
            // Draws of geometry the same frame also evicts would be dropped by the renderer.
            let lost: Vec<u64> = ids.iter().copied().filter(|i| f.geometry_evictions.contains(i)).collect();
            out.push((f.number, drawn, lost));
        }
        out
    }

    #[test]
    fn what_the_game_reads_of_the_picture_goes_with_the_frame_at_the_token() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames: Arc<Mutex<Vec<Frame>>> = Arc::default();
        let sent = frames.clone();
        gx.set_sink(Box::new(move |frame| sent.lock().unwrap().push(frame)));
        let mut markers = Vec::new();
        gx.write(&triangle(), mem, &mut markers);
        gx.write(&load_bp(0x48, 7), mem, &mut markers);
        // The callback runs a little late, with the next draw sent: that does not join the one before the token.
        gx.write(&triangle(), mem, &mut markers);
        assert_eq!(gx.peek(320, 200, true), peek::FAR, "nothing was handed back yet");
        assert_eq!(gx.peek(321, 200, false), peek::BLACK);
        gx.write(&load_bp(0x52, 1 << 14), mem, &mut markers);
        let frames = frames.lock().unwrap();
        let frame = &frames[0];
        assert_eq!(frame.commands.iter().filter(|c| matches!(c, Command::Draw(_))).count(), 2);
        assert_eq!(frame.peeks.iter().map(|p| (p.at, p.x, p.y, p.depth)).collect::<Vec<_>>(), [(1, 320, 200, true), (1, 321, 200, false)]);
        frame.peek_answers.as_ref().unwrap().give(frame.number, &[(frame.peeks[0], 0x12_3456), (frame.peeks[1], 0x0102_0304)]);
        assert_eq!(gx.peek(320, 200, true), 0x12_3456);
        assert_eq!(gx.peek(321, 200, false), 0x0102_0304);
    }

    #[test]
    fn a_list_called_again_after_its_array_was_rewritten_is_drawn_fresh() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        let second = [[9.0, 9.0, 9.0], [8.0, 8.0, 8.0], [7.0, 7.0, 7.0], [6.0, 6.0, 6.0]];
        write_array(mem, &ARRAY_A);
        write_triangle_list(mem, [0, 1, 2]);
        play(&mut gx, mem, 20);
        let mut s = indexed_setup(4);
        s.extend(call_list(LIST, 32));
        gx.write(&s, mem, &mut markers);
        write_array(mem, &second);
        let mut s = call_list(LIST, 32);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        let r = resolve(&frames.lock().unwrap());
        let last = r.last().unwrap();
        assert!(last.2.is_empty(), "draw of evicted geometry in same frame: {:?}", last);
        assert_eq!(last.1, [ARRAY_A[0], ARRAY_A[1], ARRAY_A[2], second[0], second[1], second[2]]);
    }

    #[test]
    fn an_array_rewritten_in_the_frame_its_run_was_kept_is_not_missed() {
        let mem = Mem::new();
        let mut gx = CommandStream::new();
        let frames = collect(&mut gx);
        let mut markers = Vec::new();
        let second = [[9.0, 9.0, 9.0], [8.0, 8.0, 8.0], [7.0, 7.0, 7.0], [6.0, 6.0, 6.0]];
        write_array(mem, &ARRAY_A);
        write_triangle_list(mem, [0, 1, 2]);
        play(&mut gx, mem, 10);
        // frame 11 is where it gets kept
        let mut s = indexed_setup(4);
        s.extend(call_list(LIST, 32));
        gx.write(&s, mem, &mut markers);
        write_array(mem, &second);
        let mut s = call_list(LIST, 32);
        s.extend(show());
        gx.write(&s, mem, &mut markers);
        let r = resolve(&frames.lock().unwrap());
        assert_eq!(r.last().unwrap().1, [ARRAY_A[0], ARRAY_A[1], ARRAY_A[2], second[0], second[1], second[2]]);
    }
}
