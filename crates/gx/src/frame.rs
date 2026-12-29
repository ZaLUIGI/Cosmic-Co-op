//! What the command stream hands to the renderer: one frame's draws, clears and copies, with the
//! vertex, index and register data they refer to.
//!
//! Register state travels as raw register words (`consts`): the renderer's shaders decode the
//! same bit fields the hardware does, so nothing here needs to know what a TEV stage means.

/// A rectangle in embedded-framebuffer pixels (640×528 at native resolution).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topology {
    Triangles,
    /// Triangles too, two a segment, whose vertices the vertex shader moves apart into the
    /// rectangle the hardware draws a line as (see [`crate::vertex::primitive`]).
    Lines,
    /// The same for points: two triangles each, moved apart into a square.
    Points,
}

/// Where each register block of a draw starts in [`Frame::consts`], in words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Blocks {
    /// Position and texture matrices (transform memory 0x000–0x0FF).
    pub matrices: u32,
    /// Normal matrices (0x400–0x45F).
    pub normals: u32,
    /// Post-transform texture matrices (0x500–0x5FF).
    pub post: u32,
    /// Lights (0x600–0x67F).
    pub lights: u32,
    /// Transform registers (0x1000–0x1057).
    pub xf_regs: u32,
    /// The 256 pixel-side registers.
    pub bp: u32,
    /// Values the registers cannot hold on their own: see [`extra`].
    pub extra: u32,
    /// Render-target pixels per framebuffer pixel across (an `f32`'s bits). The command stream
    /// leaves it 0; the renderer fills it in, and the ones after it.
    pub x_scale: u32,
    /// The texture units whose mip level is picked as at the console's resolution (a bit each:
    /// the low eight for all channels, the next eight for alpha only), and render-target pixels
    /// per console pixel across and down (`f32` bits) to do it by. Bit 16: the colour written is
    /// cut to six bits a channel ([`Draw::six_bits`]).
    pub native_lod: u32,
    pub native_x: u32,
    pub native_y: u32,
    /// Samples a pixel of the render target, in the low eight bits; above them the renderer's
    /// own bits (see uber.wgsl's `samples`).
    pub samples: u32,
    /// A console pixel's width in framebuffer pixels across (an `f32`'s bits): 1, or less where
    /// the picture is wider than the console's and the framebuffer is stretched over it. Lines
    /// and points are widened across by that much less.
    pub pixel_x: u32,
    /// With an HDR render target, whose colour channels hold the signal divided down to make
    /// room above white: what the colour a draw writes is multiplied by (an `f32`'s bits). 0
    /// without one, where colour is written as it is.
    pub out_scale: u32,
    /// The texture units that hold framebuffer copies made of such a render target (a bit
    /// each), and what their colour is multiplied by to read it (an `f32`'s bits).
    pub hdr_units: u32,
    pub copy_scale: u32,
    /// Motion vectors, for the upscalers that work over time (0: none, and the words after it
    /// mean nothing): bit 0, they are wanted; bits 1-3, what the draw writes of them (see
    /// `motion_out` in the renderer's shader). Then where the draw's matrices and transform
    /// registers as they were in the picture shown before start in [`Frame::consts`] (and the
    /// words that follow it); where this picture's shift of a part of a pixel starts there,
    /// across and down, in render-target pixels (`f32` bits; not here, as it is another for each
    /// picture, and the draws' words are kept for several); and half the viewport's width and
    /// height in them (`f32` bits).
    pub motion: u32,
    pub prev_matrices: u32,
    pub prev_xf_regs: u32,
    pub jitter: u32,
    pub view_x: u32,
    pub view_y: u32,
    /// VR's immersive view: where this eye's words start in [`Frame::consts`] (the low 31 bits;
    /// 0: none). Twelve words of a 3×4 matrix by rows, from the game's view to the eye's (in the
    /// game's units), the first four projection parameters of the eye's own lens, then the
    /// interface's panel: half its width and height and how far in front it is; then the eye's
    /// near plane, in the game's units (0: the game's own); then more for the interface's panel
    /// (`EYE_WORDS` in the renderer has them all). A draw with a
    /// perspective projection is seen through them; with bit 31, a draw of the game's interface
    /// is put on the panel; any other flat draw is left as it is.
    pub eye: u32,
}

/// Layout of the "extra" block.
pub mod extra {
    /// TEV colour registers PREV, C0, C1, C2 as four signed 11-bit (r, g, b, a) each.
    pub const COLORS: usize = 0;
    /// TEV konstant colours K0–K3, four (r, g, b, a) each.
    pub const KONST: usize = 16;
    pub const SIZE: usize = 32;
}

/// The fixed-function state a draw needs beyond its shaders' registers. Kept small and
/// hashable so the renderer can look up pipelines by it and merge consecutive draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RenderState {
    /// Blend mode register (pixel engine 0x41), with [`CONSTANT_ALPHA`].
    pub blend: u32,
    /// Depth mode register (0x40).
    pub depth: u32,
    /// 0 none, 1 back, 2 front, 3 all.
    pub cull: u8,
    /// The framebuffer keeps an alpha channel (pixel format RGBA6_Z24).
    pub has_alpha: bool,
    /// Viewport x, y, width, height in framebuffer pixels, as f32 bits.
    pub viewport: [u32; 4],
    pub scissor: Rect,
    /// Depth comes from a texture (a "Z texture"), so the pixel shader writes it.
    pub depth_from_texture: bool,
    /// The alpha test cuts a shape out of an unblended surface (leaves, flowers, hair), so its
    /// edge can be smoothed by multisampling.
    pub cutout: bool,
}

/// In [`RenderState::blend`], beyond the register's bits: the alpha written is a constant (register
/// 0x42), which goes into the framebuffer as it is, whatever the colours are blended with. The
/// game sets alpha to 0 that way where it draws see-through things, and shadows, which it draws by
/// the framebuffer's alpha, then leave those alone.
pub const CONSTANT_ALPHA: u32 = 1 << 16;

/// Ids of framebuffer copies have this bit set, apart from the texture cache's.
pub const COPY_ID: u64 = 1 << 63;

/// A texture bound to one of the eight texture units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextureBinding {
    /// Texture id from a [`TextureUpload`]; 0 means "nothing bound".
    pub id: u64,
    /// Sampler: wrap modes, filters, LOD bias and range, packed by [`sampler`].
    pub sampler: u32,
}

/// Sampler word layout.
pub mod sampler {
    /// 0 clamp, 1 repeat, 2 mirror.
    pub fn wrap_s(s: u32) -> u32 {
        s & 3
    }
    pub fn wrap_t(s: u32) -> u32 {
        (s >> 2) & 3
    }
    pub fn mag_linear(s: u32) -> bool {
        (s >> 4) & 1 != 0
    }
    /// 0 no mipmaps, 1 nearest mip, 2 linear between mips.
    pub fn mip_mode(s: u32) -> u32 {
        (s >> 5) & 3
    }
    pub fn min_linear(s: u32) -> bool {
        (s >> 7) & 1 != 0
    }
    /// LOD bias in 1/32 steps (signed 8 bits).
    pub fn lod_bias(s: u32) -> f32 {
        ((s >> 8) as u8 as i8) as f32 / 32.0
    }
    /// Highest LOD in 1/16 steps.
    pub fn max_lod(s: u32) -> f32 {
        ((s >> 16) & 0xFF) as f32 / 16.0
    }
    /// Lowest LOD in 1/16 steps.
    pub fn min_lod(s: u32) -> f32 {
        ((s >> 24) & 0xFF) as f32 / 16.0
    }

    /// The same sampler with both wrap modes clamp.
    pub fn clamped(s: u32) -> u32 {
        s & !0xF
    }

    pub fn pack(mode0: u32, mode1: u32) -> u32 {
        let wrap = mode0 & 0xF;
        let filters = mode0 & 0xF0;
        let bias = (mode0 >> 9) & 0xFF;
        let min_lod = mode1 & 0xFF;
        let max_lod = (mode1 >> 8) & 0xFF;
        wrap | filters | bias << 8 | max_lod << 16 | min_lod << 24
    }
}

#[derive(Clone, Debug)]
pub struct Draw {
    /// Where the draw command came from: its address in the display list that held it, or 0
    /// when the game wrote it to the graphics pipe directly. A model's draws come from the same
    /// display lists every frame, so this finds a draw again in the next frame.
    pub source: u32,
    pub topology: Topology,
    /// Range in [`Frame::indices`].
    pub first_index: u32,
    pub index_count: u32,
    pub blocks: Blocks,
    pub state: RenderState,
    pub textures: [TextureBinding; 8],
    /// The kept geometry (see [`GeometryUpload`]) this draw reads, or 0 for a draw that reads
    /// this frame's own `vertices` and `indices`. For kept geometry, `first_index` counts from
    /// the start of its indices, which count from the start of its vertices.
    pub geometry: u64,
    /// What it draws is part of a glow being worked out (see [`CopyDetail::Console`]) in a
    /// framebuffer that keeps six bits a channel, and is cut to them as the console cuts it: a
    /// glow adds many faint pictures up, and what each loses shows.
    pub six_bits: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Clear {
    pub rect: Rect,
    /// RGBA 0–255, when colour (or alpha) is cleared.
    pub color: [u8; 4],
    pub clear_color: bool,
    pub clear_alpha: bool,
    /// Depth 0–1, when depth is cleared.
    pub depth: Option<f32>,
}

/// A framebuffer region copied into a texture. The Wii writes the copy to RAM in a texture
/// format; here it stays on the GPU, as the RGBA texture the game will read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureCopy {
    /// The texture's id; draws bind it like an uploaded texture.
    pub id: u64,
    pub source: Rect,
    /// The copy format (pixel engine 0x52 bits 3–6, reordered): see [`copy_format`].
    pub format: u32,
    /// Each texel averages a 2×2 block, so the texture is half the source size.
    pub half: bool,
    /// Intensity formats take luma (the Y of YUV) rather than red.
    pub intensity: bool,
    /// The source is the depth buffer.
    pub depth: bool,
    /// The framebuffer keeps alpha (pixel format RGBA6_Z24). Without it, copies read alpha as
    /// opaque, whatever draws left in the alpha channel.
    pub alpha: bool,
    /// Size in texels.
    pub width: u32,
    pub height: u32,
    pub filter: CopyFilter,
    pub detail: CopyDetail,
}

/// How finely a framebuffer copy is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopyDetail {
    /// At the internal resolution, as finely as the framebuffer is drawn.
    #[default]
    Internal,
    /// At the console's resolution: a step of a glow, which the game works out by drawing copies
    /// small and copying them again. It keeps what is brighter than a limit and blurs that over
    /// a number of texels: drawn finer, more is over the limit (a console pixel is the average
    /// of what is in it) and the blur is narrower, so the glow would come out stronger the
    /// higher the resolution. `averaged`: what the copy is made from was finer than the
    /// console's, so each texel is the average of what lies in it; otherwise what lies in its
    /// middle, which is what the console has there.
    Console { averaged: bool },
}

/// The copy filter: what a framebuffer copy makes of each line from it and the lines above and
/// below (pixel engine registers 0x53 and 0x54, and bits 0 and 1 of the copy command).
///
/// The registers hold seven weights in 64ths, which the hardware lays over the sample rows of
/// three lines: the first two over the line above, the next three over the line itself and the
/// last two over the line below. With one sample a pixel, as here, each line's weights add up.
/// Colour and depth copies are both filtered, the three colour channels (for depth: its three
/// bytes) each on their own, and alpha is not: Dolphin has this from hardware tests. The SDK's
/// "no filter" is 0, 64, 0; its deflicker filter for interlaced pictures is 16, 32, 16.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CopyFilter {
    /// The weights of the line above, the line itself and the line below, in 64ths (each at
    /// most 189; together they may come to more or less than 64, which brightens or darkens).
    pub weights: [u8; 3],
    /// Above the first line of the copy is that line again, and below the last line the last
    /// (as the SDK always asks). Otherwise the filter reads the framebuffer beyond the copy.
    pub clamp_top: bool,
    pub clamp_bottom: bool,
}

impl Default for CopyFilter {
    fn default() -> Self {
        CopyFilter::NONE
    }
}

impl CopyFilter {
    /// Every line as it is.
    pub const NONE: CopyFilter = CopyFilter { weights: [0, 64, 0], clamp_top: true, clamp_bottom: true };

    /// From the two coefficient registers and the copy command.
    pub fn from_registers(coefficients0: u32, coefficients1: u32, execute: u32) -> CopyFilter {
        let w = |i: u32| (if i < 4 { coefficients0 >> (6 * i) } else { coefficients1 >> (6 * (i - 4)) } & 63) as u8;
        CopyFilter { weights: [w(0) + w(1), w(2) + w(3) + w(4), w(5) + w(6)], clamp_top: execute & 1 != 0, clamp_bottom: execute & 2 != 0 }
    }

    /// Whether a copy comes out as the framebuffer is: nothing of the lines above and below,
    /// and all of the line itself.
    pub fn is_none(&self) -> bool {
        self.weights == [0, 64, 0]
    }

    /// Whether lines are mixed with those above or below them.
    pub fn mixes(&self) -> bool {
        self.weights[0] != 0 || self.weights[2] != 0
    }

    /// Whether the picture comes out as bright as it went in: the weights come to 64.
    pub fn keeps_brightness(&self) -> bool {
        self.weights.iter().map(|&w| u32::from(w)).sum::<u32>() == 64
    }

    /// One channel (0–255) of a pixel from the same channel of the pixels above, at and below
    /// it, as the hardware's integers have it.
    pub fn apply(&self, above: u8, at: u8, below: u8) -> u8 {
        let [a, b, c] = self.weights.map(u32::from);
        ((u32::from(above) * a + u32::from(at) * b + u32::from(below) * c) >> 6).min(255) as u8
    }
}

/// The gamma a display copy is brightened by (bits 7 and 8 of the copy command): each colour
/// channel is raised to the power 1 over it. Dolphin finds the hardware does this for copies to
/// the display only, not for copies to textures, and that the fourth value is 2.2 as well.
pub fn copy_gamma(execute: u32) -> f32 {
    match execute >> 7 & 3 {
        0 => 1.0,
        1 => 1.7,
        _ => 2.2,
    }
}

/// Framebuffer copy formats.
pub mod copy_format {
    /// Intensity or red, 4 bits (depth: the top 4 bits).
    pub const R4: u32 = 0x0;
    /// Intensity or red, 8 bits (depth: the top 8 bits).
    pub const R8: u32 = 0x1;
    pub const RA4: u32 = 0x2;
    /// Intensity or red, and alpha (depth: the top 16 bits).
    pub const RA8: u32 = 0x3;
    pub const RGB565: u32 = 0x4;
    pub const RGB5A3: u32 = 0x5;
    /// (depth: all 24 bits)
    pub const RGBA8: u32 = 0x6;
    pub const A8: u32 = 0x7;
    pub const R8_ONLY: u32 = 0x8;
    /// (depth: the middle 8 bits)
    pub const G8: u32 = 0x9;
    /// (depth: the low 8 bits)
    pub const B8: u32 = 0xA;
    pub const RG8: u32 = 0xB;
    /// (depth: the low 16 bits)
    pub const GB8: u32 = 0xC;
}

#[derive(Clone, Debug)]
pub enum Command {
    Draw(Draw),
    Clear(Clear),
    /// The framebuffer region is finished and goes to the screen, through the copy filter and
    /// brightened by `gamma` (1, 1.7 or 2.2: see [`copy_gamma`]).
    Present { source: Rect, filter: CopyFilter, gamma: f32 },
    CopyToTexture(TextureCopy),
    ReadCopy(CopyRead),
}

/// A framebuffer copy asked back from the renderer, to be written into the game's memory as
/// the console's copy is: the texture `id` as it is once the commands before this one are
/// drawn, as RGBA8 of `width`×`height` texels, row by row, each texel the average of what the
/// renderer keeps for it. The answer goes into `reply`; the command stream waits for it, so the
/// frame is cut after this command. Dropping the command unanswered (a frame never drawn) ends
/// the wait.
#[derive(Clone, Debug)]
pub struct CopyRead {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub reply: std::sync::mpsc::SyncSender<Vec<u8>>,
}

/// A texture decoded to RGBA8, all mip levels back to back, each `max(w >> i, 1)` wide.
#[derive(Clone, Debug)]
pub struct TextureUpload {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    /// The channels whose mip levels are not smaller copies of each other but painted to change
    /// with distance, so they must be picked as the console picks them, whatever the resolution.
    pub painted_mips: crate::texture::PaintedMips,
    pub rgba: Vec<u8>,
    /// The larger copy to show in its place once it is loaded. `rgba` is shown until then, and
    /// if it cannot be loaded.
    pub hd: Option<HdCopy>,
    /// The key the HD pack knows the texture by (`sb4_hd::texture_key`), where that was worked
    /// out: what the pack says the texture's surface is made of goes by it (see
    /// `sb4_hd::materials`), whether or not the pack's copy is shown.
    pub content: Option<u64>,
}

/// A larger copy of a texture, and where it is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HdCopy {
    /// The HD texture pack built from the game's own textures has it, under this key (see
    /// `sb4_hd::texture_key`).
    Built(u64),
    /// The player's own texture pack has it: the file's number in the pack (see
    /// `sb4_hd::community::Pack`). `content` is the key the built pack knows the texture by,
    /// when that was worked out: the pictures made at run time (button prompts) go by it.
    /// `fall_back`: where the picture is refused (it cannot be read, or is too large), the built
    /// pack's copy under `content` stands in, when it has one. Not for a texture read without
    /// smoothing (`Copies::Players` in `texture.rs`), which keeps its own texels then.
    Community { file: u32, content: Option<u64>, fall_back: bool },
}

/// The vertices and indices of a run of draws that never change, to keep on the GPU and draw
/// again in later frames by `id` (see [`Draw::geometry`]).
#[derive(Clone, Debug)]
pub struct GeometryUpload {
    pub id: u64,
    /// Vertices in the [`crate::vertex::Vertex`] layout.
    pub vertices: Vec<u8>,
    /// Indices into `vertices`.
    pub indices: Vec<u32>,
}

static VR_HEAD: std::sync::Mutex<Option<[f32; 4]>> = std::sync::Mutex::new(None);

/// VR's full dive: the head's turn the game's camera is turned by now, kept with each frame the
/// game finishes from now on, so the headset turns its pictures only by the head's turn since.
pub fn set_vr_head(head: Option<[f32; 4]>) {
    *VR_HEAD.lock().unwrap() = head;
}

pub(crate) fn vr_head() -> Option<[f32; 4]> {
    *VR_HEAD.lock().unwrap()
}

/// VR's full dive, the window in third person: from the game's camera as full dive puts it (at
/// Mario's eyes) to the game's own camera (3×4 by rows), and the game's own field of view up and
/// down, in degrees.
pub type VrThirdPerson = ([f32; 12], f32);

static VR_THIRD: std::sync::Mutex<Option<VrThirdPerson>> = std::sync::Mutex::new(None);

/// VR's full dive, the window in third person: the game's own camera now (see
/// [`VrThirdPerson`]), kept with each frame the game finishes from now on.
pub fn set_vr_third_person(third: Option<VrThirdPerson>) {
    *VR_THIRD.lock().unwrap() = third;
}

pub(crate) fn vr_third_person() -> Option<VrThirdPerson> {
    *VR_THIRD.lock().unwrap()
}

/// Everything the renderer needs for one frame, in submission order.
#[derive(Default)]
pub struct Frame {
    /// Vertices in the [`crate::vertex::Vertex`] layout.
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    pub consts: Vec<u32>,
    pub commands: Vec<Command>,
    /// Textures to create before running the commands.
    pub uploads: Vec<TextureUpload>,
    /// Textures no longer referenced by anything.
    pub evictions: Vec<u64>,
    /// Geometry to keep, to make before running the commands.
    pub geometry_uploads: Vec<GeometryUpload>,
    /// Kept geometry no longer referenced by anything.
    pub geometry_evictions: Vec<u64>,
    /// Sequence number, counting from 1.
    pub number: u64,
    /// Which picture this is, counting display copies from 1; a frame that ends before a
    /// display copy (one cut for a copy to be handed back, or for its length) has the number of
    /// the picture it leads up to. Frame dumps, scripted presses and traces go by it, so that
    /// they come at the same point whether or not frames are cut.
    pub picture: u64,
    /// When the console would first show it (the start of the display's next field when the
    /// game finished it), if known.
    pub due: Option<std::time::Instant>,
    /// The player's texture pack, when the frame is the first whose textures were decided with
    /// another (`Some(None)`: none from this frame on). Every texture decided with the one
    /// before is in `evictions`; the renderer reads copies from this pack from this frame on.
    pub texture_pack: Option<Option<std::sync::Arc<sb4_hd::community::Pack>>>,
    /// Pixels of the picture the game reads as it is drawn, in the order of the commands, and
    /// where the renderer hands them back (see [`crate::peek`]).
    pub peeks: Vec<crate::peek::Peek>,
    pub peek_answers: Option<std::sync::Arc<crate::peek::Answers>>,
    /// VR's full dive: the head's turn the game's camera was turned by for this frame (see
    /// [`set_vr_head`]), as a quaternion (x, y, z, w) in the seat's space.
    pub vr_head: Option<[f32; 4]>,
    /// VR's full dive, the window in third person: the game's own camera for this frame (see
    /// [`set_vr_third_person`]).
    pub vr_third_person: Option<VrThirdPerson>,
    /// Where the buffers go when the frame has been drawn, to be used for a later frame.
    pool: Option<std::sync::Arc<FramePool>>,
}

impl Frame {
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty() && self.uploads.is_empty() && self.evictions.is_empty() && self.geometry_uploads.is_empty()
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.take() {
            pool.give(Frame {
                vertices: std::mem::take(&mut self.vertices),
                indices: std::mem::take(&mut self.indices),
                consts: std::mem::take(&mut self.consts),
                commands: std::mem::take(&mut self.commands),
                uploads: std::mem::take(&mut self.uploads),
                evictions: std::mem::take(&mut self.evictions),
                geometry_uploads: std::mem::take(&mut self.geometry_uploads),
                geometry_evictions: std::mem::take(&mut self.geometry_evictions),
                peeks: std::mem::take(&mut self.peeks),
                peek_answers: None,
                number: 0,
                picture: 0,
                due: None,
                texture_pack: None,
                vr_head: None,
                vr_third_person: None,
                pool: None,
            });
        }
    }
}

/// Frames whose buffers have been drawn and can be filled again, so that building a frame
/// does not allocate (and the system does not fault in) tens of megabytes every time. A frame
/// from [`FramePool::take`] returns here by itself when it is dropped, on whichever thread
/// that happens.
#[derive(Default)]
pub struct FramePool {
    spent: std::sync::Mutex<Vec<Frame>>,
}

/// Spent frames kept: a few more than are ever in flight.
const POOLED_FRAMES: usize = 8;

impl FramePool {
    /// An empty frame, with the buffers of a spent one if there is one.
    pub fn take(self: &std::sync::Arc<Self>) -> Frame {
        let mut frame = self.spent.lock().unwrap().pop().unwrap_or_default();
        frame.pool = Some(self.clone());
        frame
    }

    fn give(&self, mut frame: Frame) {
        frame.vertices.clear();
        frame.indices.clear();
        frame.consts.clear();
        frame.commands.clear();
        frame.uploads.clear();
        frame.evictions.clear();
        frame.geometry_uploads.clear();
        frame.geometry_evictions.clear();
        frame.peeks.clear();
        let mut spent = self.spent.lock().unwrap();
        if spent.len() < POOLED_FRAMES {
            spent.push(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_filter_is_read_from_its_registers() {
        // What the SDK writes for "no filter": 21, 22 and 21 over the line itself.
        let none = CopyFilter::from_registers(0x59_5000, 0x00_0015, 3);
        assert_eq!(none, CopyFilter::NONE);
        assert!(none.is_none());
        assert_eq!(none.apply(10, 200, 30), 200);
        // Its deflicker filter for interlaced pictures: 8, 8, 10, 12, 10, 8, 8.
        let deflicker = CopyFilter::from_registers(8 | 8 << 6 | 10 << 12 | 12 << 18, 10 | 8 << 6 | 8 << 12, 0);
        assert_eq!(deflicker, CopyFilter { weights: [16, 32, 16], clamp_top: false, clamp_bottom: false });
        assert_eq!(deflicker.apply(0, 255, 0), 127);
        assert_eq!(deflicker.apply(255, 255, 255), 255);
        assert_eq!(deflicker.apply(100, 50, 3), 50);
        // The game's own for some copies: half the line above, half the line itself.
        let half = CopyFilter::from_registers(32 | 32 << 12, 0, 1);
        assert_eq!((half.weights, half.clamp_top, half.clamp_bottom), ([32, 32, 0], true, false));
        assert!(half.mixes() && half.keeps_brightness() && !half.is_none());
        assert!(!none.mixes() && none.keeps_brightness());
        // Weights that come to more than 64 brighten, and stop at white.
        let bright = CopyFilter::from_registers(63 << 12 | 63 << 18, 63, 3);
        assert_eq!(bright.weights, [0, 189, 0]);
        assert_eq!((bright.apply(0, 40, 0), bright.apply(0, 200, 0)), (118, 255));
    }

    #[test]
    fn gamma_is_one_of_three() {
        assert_eq!([0u32, 1, 2, 3].map(|g| copy_gamma(g << 7 | 0x7F)), [1.0, 1.7, 2.2, 2.2]);
    }
}
