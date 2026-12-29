//! Ultrawide: the game's own 16:9 support, widened to any aspect ratio.
//!
//! With the console set to 16:9 the game draws a 640×456 framebuffer that the video interface
//! stretches to 16:9. It then works in a "layout width" of 812 units by 456 (608 in 4:3): the
//! camera's aspect ratio is that width over the height, some full-screen 2D spans it, and so does
//! the pointer. The port asks for a layout width that matches the picture's aspect ratio instead,
//! so everything that follows that width widens with it, and the renderer draws the 640-pixel
//! framebuffer correspondingly wider. Culling keeps its own copy of the 16:9 shape and is changed
//! to match.
//!
//! Menus and the HUD are layouts made for a 608×456 (4:3) screen and drawn across the whole
//! picture. Their "location adjust" panes anchor parts of the screen: an anchor's position spreads
//! with the picture, so a counter placed near the 4:3 edge sits near the 16:9 edge, while what
//! hangs from it is narrowed by 608/812 to keep its shape. The port narrows by 608 over the wider
//! layout width instead, and then either leaves the anchors where they spread to (HUD at the
//! screen edges) or pulls them in to where they sit on a 16:9 screen (HUD in a centred 16:9
//! area). On top of that:
//!
//! - Backdrops: pictures made to cover a whole 16:9 screen (810 to 832 units wide under an
//!   anchor: menu backdrops, cinema bars) are stretched to cover the wider one, edge to edge.
//!   They are known by their own size, so text or a glow that grows through that width as it
//!   pops in is never taken for one.
//! - Banners: groups of panes with no anchor at all ("You got a Star!", "Welcome to the
//!   Galaxy!", "Time's up!") would stretch with the picture; they are narrowed about the group's
//!   position, which is left where it is. Their lettering, which the console stretches from 4:3
//!   to 16:9 already, gets the shape it was made in; pictures get their 16:9 shape. Pictures
//!   wide enough to cover the picture are left to cover it.
//! - An anchor inside an anchor (the pointer's arrows) is narrowed by the console's 608/812, not
//!   the port's, so the two levels together keep the console's shape.
//! - In the centred HUD, a pane hanging from an anchor the layout docks to the screen is not drawn
//!   while it lies wholly outside the 16:9 area, where the console's screen edge hides it, so
//!   panels the game parks just past that edge (the low-battery notice, a menu's Exit label) do
//!   not sit beside it. Nothing is cut: a pane reaching into the 16:9 area, such as the title
//!   logo's glow or a panel sliding in, is drawn whole. Layouts that code moves around the
//!   picture (the pointer, speech balloons) are left alone.
//!
//! A picture narrower than 16:9, down to 4:3, gets a narrower layout width the same way, down to
//! the 608 the game itself uses on a console set to 4:3, where everything is as that console has
//! it: the HUD is at the picture's edges (there is no 16:9 area to keep it in), pictures made
//! to cover a 16:9 screen are left to run past the sides, and nothing is narrowed but lettering
//! and the pointer's arrows, by less and less. No picture is narrower than 4:3: a narrower
//! window or custom ratio shows a 4:3 picture with bars above and below.
//!
//! A few 3D models are framed to cover a 16:9 picture and no more: the sky on the prologue's
//! story-book page, the galaxy and space screen wipes (only a 16:9 hexagon of them is solid),
//! the scenario select's sky and the heat-shimmer board. They are widened in x to cover the
//! wider picture. The wipe with Mario's head cut out of it opens until a 16:9 picture is inside
//! the head and no further; it is made bigger, both ways, so that it opens past a wider one.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sb4_code::at;
use sb4_runtime::{Cpu, Mem, ps::Ps};

/// The game's layout width on a 16:9 console.
const NATIVE_WIDTH: u32 = 812;

/// The aspect ratio the game's 16:9 mode stands for.
pub const NATIVE_ASPECT: f64 = 16.0 / 9.0;

/// The width of the space layouts are made in, and drawn across the whole picture.
const LAYOUT_SPACE_WIDTH: f32 = 608.0;

/// The narrowing anchored panes get on a 16:9 console (608/812), in the game's constant data.
/// Its only reader is the layout setup at 0x8047bb20, which hands it to each layout's draw info.
const HUD_SCALE: u32 = at(0x807e_14f4);

/// Layout units across a 16:9 picture for each unit layouts are made in (812/608), in the game's
/// constant data. Its only reader, at 0x8047c8d0, places the sparkles and glows that go with a
/// pane (a star bit collected by its counter) where the pane is.
const EFFECT_SCALE: u32 = at(0x807e_14f8);

/// Half the 16:9 layout width (406), in the game's constant data. Its only reader, at 0x80493cf0,
/// makes the point in the middle of the screen the pointer starts from.
const SCREEN_CENTRE_X: u32 = at(0x807e_1738);

/// nw4r layout draw info: the anchors' narrowing across (from [`HUD_SCALE`]), the flag byte,
/// and its "location adjust" bit.
const DRAW_INFO_ADJUST_X: u32 = 0x44;
const DRAW_INFO_FLAGS: u32 = 0x50;
const DRAW_INFO_LOCATION_ADJUST: u8 = 0x20;

/// nw4r layout pane (as `Pane::CalculateMtx` at 0x805a7390 and `Pane::Draw` at 0x805a7690 read
/// it). Children are a linked list: the list's node is at `PANE_CHILDREN`, each child's at
/// `PANE_LINK` into the child, and each node starts with the next one.
const PANE_LINK: u32 = 0x04;
const PANE_PARENT: u32 = 0x0c;
const PANE_CHILDREN: u32 = 0x14;
const PANE_TRANSLATE_X: u32 = 0x2c;
const PANE_SCALE_X: u32 = 0x44;
const PANE_WIDTH: u32 = 0x4c;
/// The pane's matrix into the layout's view, 3×4 row-major; row 0 gives x.
const PANE_GLOBAL_MATRIX: u32 = 0x84;
const PANE_BASE_POSITION: u32 = 0xba;
const PANE_FLAGS: u32 = 0xbb;
const PANE_NAME: u32 = 0xbc;
const PANE_VISIBLE: u8 = 0x01;
const PANE_LOCATION_ADJUST: u8 = 0x04;
/// The class of a plain pane, which draws nothing itself, and of a picture (the others are text
/// and windows).
const NULL_PANE_VTABLE: u32 = at(0x8070_c3a0);
const PICTURE_VTABLE: u32 = at(0x8070_c468);
/// The class of a pane of text.
const TEXT_VTABLE: u32 = at(0x8070_c4e0);

/// How wide, as a share of a 16:9 screen, a pane must be on a 16:9 console to count as made to
/// cover it. The game's backdrops are 810 to 832 units wide, against 812 for the screen.
const COVERS_16_9: std::ops::RangeInclusive<f32> = 0.97..=1.1;

/// A pane not under any anchor this wide (in 608 units) covers the picture whatever its width.
const COVERS_PICTURE: f32 = 0.97 * LAYOUT_SPACE_WIDTH;

/// Backdrops are stretched this little bit past the picture's edges, so rounding never leaves a
/// hairline.
const OVERSCAN: f32 = 1.002;



/// The layout width in use.
static LAYOUT_WIDTH: AtomicU32 = AtomicU32::new(NATIVE_WIDTH);

/// The HUD's anchors stay where they spread to, at the edges of a wider picture.
static HUD_AT_EDGES: AtomicBool = AtomicBool::new(false);

/// How far outside the picture a thing may be, in the game's units, and still be drawn: 0 as the
/// console has it.
static CULL_MARGIN: AtomicU32 = AtomicU32::new(0);

/// The margin with path tracing on: a thing just outside the picture casts its shadow into it and
/// lights what is in it. (Mario is about 170 units tall; most of what stands about is under 1000.)
const TRACED_MARGIN: u32 = 2000;

/// VR's views all round (immersive, full dive): the head looks all round from the game's camera,
/// so what is beside and behind it is drawn too, as far as this (in the game's units: about
/// 200 m); and the cutscenes' cinema bars are not drawn, as there is no edge of a screen for
/// them to frame.
const ALL_ROUND_MARGIN: u32 = 20_000;
/// Full dive: the game's camera turns with the head and sees as wide as the headset, so the
/// game's own culling holds, but for what the headset sees above and below the game's 16:9 and
/// the head's turn since the frame was made: this far (about 20 m).
const DIVE_MARGIN: u32 = 2_000;

/// Development aid: print every layout pane's placement while set.
static TRACE: AtomicBool = AtomicBool::new(false);

/// Set while the story-book page's camera works out its projection: it keeps the 16:9 shape.
static STORY_PAGE_CAMERA: AtomicBool = AtomicBool::new(false);

/// Where the scene draw's call to set the story-book page's 15° field of view returns to.
const STORY_PAGE_FOVY_RETURN: u32 = at(0x8045_251c);

/// Development aid: print every layout pane's placement while `on` (`--trace-panes`).
pub fn trace(on: bool) {
    TRACE.store(on, Ordering::Relaxed);
}

unsafe extern "Rust" {
    /// GX `GXBegin(primitive, format, vertices)`.
    safe fn fn_805cc730(c: &mut Cpu);
    /// Writes a vertex's position (f1, f2, f3) to the graphics pipe.
    safe fn fn_80063f20(c: &mut Cpu);
    /// The render mode's framebuffer height (456).
    safe fn fn_8001c5f0(c: &mut Cpu);
    /// nw4r `Pane::CalculateMtx(this, drawInfo)`: the pane's matrices, then its children's.
    safe fn orig_fn_805a7390(c: &mut Cpu);
    /// Sets the camera's vertical field of view (f1) and rebuilds its projection.
    safe fn orig_fn_8001cf00(c: &mut Cpu);
    /// Makes the planes things are culled by, out to a distance (f1), at `r4`.
    safe fn orig_fn_80231210(c: &mut Cpu);
    /// The prologue actor's `init(this, placement)`: makes its models and layouts.
    safe fn orig_fn_80141060(c: &mut Cpu);
    /// nw4r `Pane::Draw(this, drawInfo)`: if the pane is visible, the pane itself (`DrawSelf`,
    /// from its class), then its children.
    safe fn orig_fn_805a7690(c: &mut Cpu);
    /// The screen wipes' `init(this)`: makes their camera and their three models.
    safe fn orig_fn_80454010(c: &mut Cpu);
    /// The scenario select layout's appearance: places its sky model and starts its animations.
    safe fn orig_fn_8048d650(c: &mut Cpu);
    /// The heat-shimmer board's placement in front of the camera, every frame.
    safe fn orig_fn_80474780(c: &mut Cpu);
    /// The width kept clear of the screen's edges, in layout units.
    safe fn orig_fn_80058590(c: &mut Cpu);
    /// Framebuffer position to layout units, and back.
    safe fn orig_fn_80058780(c: &mut Cpu);
    safe fn orig_fn_80058840(c: &mut Cpu);
}

/// The prologue actor's sky model (`PeachPrologueSky`), as a field of the actor.
const PROLOGUE_SKY: u32 = 0x94;
/// How much wider than the picture the prologue's sky is made.
const PROLOGUE_SKY_MARGIN: f32 = 1.1;
/// An actor's scale (x, y, z), after its translation and rotation.
const ACTOR_SCALE_X: u32 = 0x2c;
/// The screen wipes' models (clouds, galaxy, space), as fields of the wipes. Each is a model
/// placed at the origin before the wipes' own camera.
const WIPE_MODELS: [u32; 3] = [0x2c, 0x30, 0x34];
/// The wipes that are layouts: the window pane with the hole in it, the pane it hangs from, and
/// how wide a picture (an aspect ratio) is inside the hole at its widest, where the wipe stops and
/// stays, still drawn. Mario's head clears 16:9 by a hair: past that the notch between his cap's
/// peak and his nose is in the picture. The round one clears 3.9. (Bowser's face, at a death,
/// fades out as it opens, and needs none of this.)
const LAYOUT_WIPES: [(&[u8], &[u8], f32); 2] = [(b"WinMario", b"WipeMario", NATIVE_ASPECT as f32), (b"Ring", b"WipeRing", 3.9)];
/// The scenario select layout's sky model (`ScenarioSelectSky`), as a field of the layout.
const SCENARIO_SKY: u32 = 0x6c;
/// The framebuffer's width, which the whole picture's width is drawn in.
const FRAME_WIDTH: f32 = 640.0;
/// The framebuffer height the camera's aspect ratio is over.
const FRAME_HEIGHT: f32 = 456.0;

/// How much to widen in x a model that covers a picture `covers` wide (an aspect ratio) before
/// the camera, so it covers the picture with `margin` to spare; 1 if it already does.
fn model_stretch(width: u32, covers: f32, margin: f32) -> f32 {
    if width <= NATIVE_WIDTH {
        return 1.0;
    }
    (width as f32 / FRAME_HEIGHT / covers * margin).max(1.0)
}

/// Widens a model in x by [`model_stretch`].
fn widen_model(mem: Mem, model: u32, covers: f32, margin: f32) {
    let stretch = model_stretch(LAYOUT_WIDTH.load(Ordering::Relaxed), covers, margin);
    if model != 0 && stretch != 1.0 {
        mem.wf32(model + ACTOR_SCALE_X, mem.rf32(model + ACTOR_SCALE_X) * stretch);
    }
}

/// The screen wipes between areas. The galaxy and space wipes are a tunnel of see-through
/// clouds around a solid hexagon exactly as wide as a 16:9 picture, so a wider picture would
/// show the scene through its sides; the cloud wipe's sky falls just short of 32:9 in the
/// corners. All three are widened, with a little to spare.
#[unsafe(no_mangle)]
pub fn hle_wipe_init(c: &mut Cpu) {
    let (wipes, mem) = (c.r[3], c.mem);
    orig_fn_80454010(c);
    for field in WIPE_MODELS {
        widen_model(mem, mem.r32(wipes + field), NATIVE_ASPECT as f32, 1.02);
    }
}

/// How much bigger to draw `pane` if it is a wipe with a hole in it ([`LAYOUT_WIPES`]), so that the
/// hole opens past a picture `width` layout units wide; 1 for any other pane.
fn wipe_stretch(mem: Mem, pane: u32, width: u32) -> f32 {
    let wipe = LAYOUT_WIPES.iter().find(|(name, _, _)| named(mem, pane, name));
    let Some(&(_, holder, covers)) = wipe else { return 1.0 };
    let parent = mem.r32(pane + PANE_PARENT);
    if parent != 0 && named(mem, parent, holder) { model_stretch(width, covers, 1.02) } else { 1.0 }
}

/// The scenario select's appearance. Its backdrop is a flat sky model before a camera of its
/// own, covering a picture 1.83 wide: widened to cover the whole picture.
#[unsafe(no_mangle)]
pub fn hle_scenario_sky(c: &mut Cpu) {
    let (layout, mem) = (c.r[3], c.mem);
    orig_fn_8048d650(c);
    widen_model(mem, mem.r32(layout + SCENARIO_SKY), 1.83, 1.03);
}

/// The heat-shimmer board, a flat model placed in front of the camera every frame that
/// distorts what is behind it (lava, the desert). It covers a picture 1.93 wide at the usual
/// field of view, so a wider one would shimmer only in its middle; it is widened, with a
/// tenth to spare for cameras that see wider.
#[unsafe(no_mangle)]
pub fn hle_shimmer_board(c: &mut Cpu) {
    let (board, mem) = (c.r[3], c.mem);
    orig_fn_80474780(c);
    widen_model(mem, board, 1.93, 1.1);
}

/// The layout width for a picture of the given aspect ratio: the 16:9 width scaled by how much
/// wider the picture is, so the camera and the full-screen 2D keep the vertical extent and shape
/// they have on a 16:9 console, rounded to an even number so its centre is a whole unit.
pub fn layout_width(aspect: f64) -> u32 {
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { NATIVE_ASPECT };
    let (wide, narrow) = (f64::from(NATIVE_WIDTH), f64::from(LAYOUT_SPACE_WIDTH));
    let width = if aspect >= NATIVE_ASPECT {
        wide * aspect / NATIVE_ASPECT
    } else {
        // From the game's own two widths, 812 at 16:9 and 608 at 4:3 (which are not quite in
        // that proportion), evenly in between. The picture is never narrower than 4:3 (the
        // window shows it with bars above and below); asked for one, this gives 608.
        const STANDARD: f64 = 4.0 / 3.0;
        narrow + (wide - narrow) * ((aspect - STANDARD) / (NATIVE_ASPECT - STANDARD)).max(0.0)
    };
    2 * (width / 2.0).round() as u32
}

/// Sets the picture's aspect ratio, and whether the HUD goes to the edges of a wider picture
/// (or stays in a centred 16:9 area). Call it once the game's code is in memory and before it
/// starts: the game reads the width while it sets up its cameras and layouts.
pub fn configure(mem: &Mem, aspect: f64, hud_at_edges: bool) {
    let width = layout_width(aspect);
    LAYOUT_WIDTH.store(width, Ordering::Relaxed);
    HUD_AT_EDGES.store(hud_at_edges, Ordering::Relaxed);
    mem.wf32(HUD_SCALE, LAYOUT_SPACE_WIDTH / width as f32);
    mem.wf32(EFFECT_SCALE, width as f32 / LAYOUT_SPACE_WIDTH);
    mem.wf32(SCREEN_CENTRE_X, width as f32 / 2.0);
}

/// Moves the HUD to the edges of a wider picture, or back into its centred 16:9 area, while
/// the game runs (the settings menu's HUD placement): the layouts read it every frame.
pub fn set_hud_at_edges(on: bool) {
    HUD_AT_EDGES.store(on, Ordering::Relaxed);
}

/// With path tracing on, what is a little outside the picture is drawn too (and so moves), as its
/// shadow may be inside: the game leaves it out, and the shadow came and went at the picture's edge
/// with the thing itself. Read every frame, so it can change while the game runs.
pub fn set_path_tracing(on: bool) {
    // (`SB4_CULL_MARGIN`: development aid, another margin.)
    let margin = std::env::var("SB4_CULL_MARGIN").ok().and_then(|v| v.parse().ok()).unwrap_or(TRACED_MARGIN);
    CULL_MARGIN.store(if on { margin } else { 0 }, Ordering::Relaxed);
}

/// VR's immersive view and full dive: what is beside and behind the game's camera is drawn too.
fn immersive_margin() -> u32 {
    static MARGIN: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    match sb4_input::vr_view() {
        sb4_input::VR_THEATER => return 0,
        // (Not while the window shows the game's own camera, which sees round Mario.)
        sb4_input::VR_FULL_DIVE if crate::full_dive::head_turns_camera() && !sb4_input::vr_third_person() => return DIVE_MARGIN,
        _ => {}
    }
    // (`SB4_IMMERSIVE_MARGIN`: development aid, another margin.)
    *MARGIN.get_or_init(|| std::env::var("SB4_IMMERSIVE_MARGIN").ok().and_then(|v| v.parse().ok()).unwrap_or(ALL_ROUND_MARGIN))
}

/// How much wider than 16:9 the picture is.
fn widening() -> f32 {
    LAYOUT_WIDTH.load(Ordering::Relaxed) as f32 / NATIVE_WIDTH as f32
}

/// The width kept clear of the screen's edges (`r3`), in layout units: the same share of the
/// wider picture.
#[unsafe(no_mangle)]
pub fn hle_safe_width(c: &mut Cpu) {
    orig_fn_80058590(c);
    c.r[3] = (c.r[3] as i32 as f32 * widening()).round() as i32 as u32;
}

/// The left edge of that width (`r3`): centred in the layout width.
#[unsafe(no_mangle)]
pub fn hle_safe_left(c: &mut Cpu) {
    hle_safe_width(c);
    c.r[3] = ((LAYOUT_WIDTH.load(Ordering::Relaxed) as i32 - c.r[3] as i32) / 2) as u32;
}

/// The right edge of that width (`r3`).
#[unsafe(no_mangle)]
pub fn hle_safe_right(c: &mut Cpu) {
    hle_safe_width(c);
    c.r[3] = ((LAYOUT_WIDTH.load(Ordering::Relaxed) as i32 + c.r[3] as i32) / 2) as u32;
}

/// A position in the framebuffer (`r4`: x, y) in layout units (into `r3`). The game works it out
/// with the 16:9 width written into the code.
#[unsafe(no_mangle)]
pub fn hle_to_screen(c: &mut Cpu) {
    let (out, mem) = (c.r[3], c.mem);
    orig_fn_80058780(c);
    mem.wf32(out, mem.rf32(out) * widening());
}

/// A position in layout units (`r4`: x, y) in the framebuffer (into `r3`).
#[unsafe(no_mangle)]
pub fn hle_to_framebuffer(c: &mut Cpu) {
    let (out, mem) = (c.r[3], c.mem);
    orig_fn_80058840(c);
    mem.wf32(out, mem.rf32(out) / widening());
}

/// The game's layout width (`r3`): 608 or 812 by the console's aspect setting; here the width
/// for the picture's aspect ratio.
#[unsafe(no_mangle)]
pub fn hle_layout_width(c: &mut Cpu) {
    let story_page = STORY_PAGE_CAMERA.load(Ordering::Relaxed);
    c.r[3] = if story_page { NATIVE_WIDTH } else { LAYOUT_WIDTH.load(Ordering::Relaxed) };
}

/// The prologue actor's setup. The picture on the story-book page is its sky model, three flat
/// planes of stars and clouds that the opening's camera frames to exactly 16:9, so a wider
/// picture would show past their sides. The model is widened to match: x scale × W/812, and a
/// tenth more, since the camera is not quite centred on the model and the widening is about
/// the model's own origin.
#[unsafe(no_mangle)]
pub fn hle_prologue_init(c: &mut Cpu) {
    let (actor, mem) = (c.r[3], c.mem);
    orig_fn_80141060(c);
    let width = LAYOUT_WIDTH.load(Ordering::Relaxed);
    let sky = mem.r32(actor + PROLOGUE_SKY);
    if width > NATIVE_WIDTH && sky != 0 {
        let scale = mem.rf32(sky + ACTOR_SCALE_X);
        mem.wf32(sky + ACTOR_SCALE_X, scale * width as f32 / NATIVE_WIDTH as f32 * PROLOGUE_SKY_MARGIN);
    }
}

/// The camera's field-of-view setter. The prologue's story-book page (also the Tico and Koopa
/// story pages and the ending's) is drawn in a pass of its own: the scene draw narrows the
/// field of view to 15°, which rebuilds the projection, draws the page, then puts it back.
/// The page is framed to cover a 16:9 picture and no more, so a wider picture would show the
/// scene behind it at the sides. For that one projection the camera keeps the 16:9 shape, so
/// the page is drawn stretched across the whole picture; the page shows a copy of the
/// framebuffer, which stretches with it. Culling stays wide.
#[unsafe(no_mangle)]
pub fn hle_set_fovy(c: &mut Cpu) {
    // (In a narrower picture the page runs past the sides, as on a console set to 4:3.)
    let story_page = c.lr == STORY_PAGE_FOVY_RETURN && LAYOUT_WIDTH.load(Ordering::Relaxed) > NATIVE_WIDTH;
    STORY_PAGE_CAMERA.store(story_page, Ordering::Relaxed);
    orig_fn_8001cf00(c);
    STORY_PAGE_CAMERA.store(false, Ordering::Relaxed);
}

/// The aspect ratio the culling frustum is built with (`f1`): 812 over the framebuffer height
/// on the console, whatever the aspect setting; here the layout width over that height, the same
/// ratio the camera's projection uses.
#[unsafe(no_mangle)]
pub fn hle_cull_aspect(c: &mut Cpu) {
    fn_8001c5f0(c);
    let height = f64::from(c.r[3]);
    c.f[1] = Ps::s(f64::from(LAYOUT_WIDTH.load(Ordering::Relaxed)) / height);
}

/// The six planes the game culls by (`r4`: for each, the way in and how far along it the plane
/// is), for one of its eight distances (`f1`). Each moves out by the margin.
#[unsafe(no_mangle)]
pub fn hle_cull_frustum(c: &mut Cpu) {
    let planes = c.r[4];
    orig_fn_80231210(c);
    // (Path tracing can be on in the settings of a card that traces nothing.)
    let traced = if sb4_render::traces_light() { CULL_MARGIN.load(Ordering::Relaxed) } else { 0 };
    let margin = traced.max(immersive_margin());
    if margin > 0 {
        for plane in 0..6 {
            let distance = planes + plane * 16 + 12;
            c.mem.wf32(distance, c.mem.rf32(distance) - margin as f32);
        }
    }
}

/// The circle that fades out Mario's shadow towards the edge of the square it is drawn in, 160
/// pixels of the framebuffer, before it is copied and laid on the ground (`r3`: the centre, `f1`:
/// the radius, `r4` and `r5`: the colours in the middle and at the rim, `r6`: its corners). The
/// game gives it in layout units, so on a wide screen it is too narrow for the square, and an arm
/// held out past it leaves a hard-edged piece of shadow. Here it is as wide as it is high in the
/// framebuffer, whatever the screen's shape.
#[unsafe(no_mangle)]
pub fn hle_shadow_edge(c: &mut Cpu) {
    const TRIANGLE_FAN: u32 = 0xa0;
    const PIPE: u32 = 0xcc00_8000;
    let mem = c.mem;
    let centre = [0, 4, 8].map(|o| mem.rf32(c.r[3] + o));
    let (radius, middle, rim, corners) = (c.f[1].0 as f32, c.r[4], c.r[5], c.r[6].max(3));
    let across = radius * LAYOUT_WIDTH.load(Ordering::Relaxed) as f32 / FRAME_WIDTH;
    let vertex = |c: &mut Cpu, x: f32, y: f32, color: u32| {
        (c.f[1], c.f[2], c.f[3]) = (Ps::s(f64::from(x)), Ps::s(f64::from(y)), Ps::s(f64::from(centre[2])));
        fn_80063f20(c);
        mem.w32(PIPE, color);
    };
    // (Marked, with the light traced: see `shadow_swap`.)
    let marked = crate::shadow_swap::mark_shadow_picture(c);
    (c.r[3], c.r[4], c.r[5]) = (TRIANGLE_FAN, 0, corners + 2);
    fn_805cc730(c);
    vertex(c, centre[0], centre[1], middle);
    for i in 0..=corners {
        let (sin, cos) = (std::f32::consts::TAU * i as f32 / corners as f32).sin_cos();
        vertex(c, centre[0] - across * cos, centre[1] + radius * sin, rim);
    }
    if marked {
        crate::shadow_swap::unmark(c);
    }
}

/// Whether a pane `width` units wide in the layout's view, under an anchor, was made to cover a
/// 16:9 screen; `widen` is the layout width over the 16:9 one.
fn covers_16_9(width: f32, widen: f32) -> bool {
    COVERS_16_9.contains(&(width * widen / LAYOUT_SPACE_WIDTH))
}

/// How much to stretch a backdrop `width` units wide in the layout's view so it covers the
/// picture edge to edge: by the widening, and by a little more for one that falls a unit or two
/// short of the 16:9 screen on the console (810 wide against 812).
fn backdrop_stretch(width: f32, widen: f32) -> f32 {
    let share = width * widen / LAYOUT_SPACE_WIDTH;
    widen * (1.0 / share).max(1.0) * OVERSCAN
}

/// Whether any of `pane`'s ancestors is an anchor.
fn anchored_above(mem: Mem, pane: u32) -> bool {
    let mut p = mem.r32(pane + PANE_PARENT);
    // Layouts are shallow; the bound only guards against a damaged tree.
    for _ in 0..64 {
        if p == 0 {
            return false;
        }
        if mem.r8(p + PANE_FLAGS) & PANE_LOCATION_ADJUST != 0 {
            return true;
        }
        p = mem.r32(p + PANE_PARENT);
    }
    false
}

/// Whether an anchored pane is a picture of a 16:9 screen's width at its own size: a backdrop,
/// if it is drawn that wide too.
fn backdrop_sized(mem: Mem, pane: u32) -> bool {
    mem.r32(pane) == PICTURE_VTABLE && COVERS_16_9.contains(&(mem.rf32(pane + PANE_WIDTH) / NATIVE_WIDTH as f32))
}

/// Whether `pane` or anything under it is an anchor.
fn holds_anchor(mem: Mem, pane: u32) -> bool {
    let mut stack = vec![pane];
    let mut visited = 0;
    while let Some(p) = stack.pop() {
        visited += 1;
        // A damaged tree is left alone, as if anchored.
        if visited > 4096 || p == 0 {
            return true;
        }
        if mem.r8(p + PANE_FLAGS) & PANE_LOCATION_ADJUST != 0 {
            return true;
        }
        let list = p + PANE_CHILDREN;
        let mut node = mem.r32(list);
        for _ in 0..1024 {
            if node == list || node == 0 {
                break;
            }
            stack.push(node - PANE_LINK);
            node = mem.r32(node);
        }
    }
    false
}

/// Whether everything drawn in the pane tree `group` is text, and there is some.
fn all_text(mem: Mem, group: u32) -> bool {
    let mut stack = vec![group];
    let (mut visited, mut text) = (0, false);
    while let Some(p) = stack.pop() {
        visited += 1;
        if visited > 4096 || p == 0 {
            return false;
        }
        match mem.r32(p) {
            TEXT_VTABLE => text = true,
            NULL_PANE_VTABLE => {}
            _ => return false,
        }
        let list = p + PANE_CHILDREN;
        let mut node = mem.r32(list);
        for _ in 0..1024 {
            if node == list || node == 0 {
                break;
            }
            stack.push(node - PANE_LINK);
            node = mem.r32(node);
        }
    }
    text
}

/// For a pane under no anchor: the top-level group it belongs to (the root pane's child it hangs
/// from, or itself), if that group holds no anchor at all. `None` for the root pane.
fn free_group(mem: Mem, pane: u32) -> Option<u32> {
    let mut group = pane;
    for _ in 0..64 {
        let parent = mem.r32(group + PANE_PARENT);
        if parent == 0 {
            return None;
        }
        if mem.r32(parent + PANE_PARENT) == 0 {
            return (!holds_anchor(mem, group)).then_some(group);
        }
        group = parent;
    }
    None
}

/// Scales what a global matrix maps to across by `factor`, about `origin` (in the layout's view).
fn narrow(mem: Mem, matrix: u32, origin: f32, factor: f32) {
    for i in 0..3 {
        mem.wf32(matrix + 4 * i, mem.rf32(matrix + 4 * i) * factor);
    }
    let x = mem.rf32(matrix + 12);
    mem.wf32(matrix + 12, origin + (x - origin) * factor);
}

/// A layout pane's matrices, widened: see the module notes. The game calls this for every pane
/// of every layout it draws, each frame, parents before children.
#[unsafe(no_mangle)]
pub fn hle_pane_matrix(c: &mut Cpu) {
    let width = LAYOUT_WIDTH.load(Ordering::Relaxed);
    let (pane, info, mem) = (c.r[3], c.r[4], c.mem);
    if width == NATIVE_WIDTH || mem.r8(info + DRAW_INFO_FLAGS) & DRAW_INFO_LOCATION_ADJUST == 0 {
        orig_fn_805a7390(c);
        if TRACE.load(Ordering::Relaxed) {
            trace_pane(mem, pane, info, false);
        }
        return;
    }
    let widen = width as f32 / NATIVE_WIDTH as f32;
    let anchor = mem.r8(pane + PANE_FLAGS) & PANE_LOCATION_ADJUST != 0;
    let under_anchor = anchored_above(mem, pane);
    // A top-level anchor's position is in the whole picture's units: pull it in to where it sits
    // in a centred 16:9 area. Anchors further down are placed inside an anchor already.
    // (A picture narrower than 16:9 has no such area: its HUD is at its edges.)
    let pulled_in = (anchor && !under_anchor && widen > 1.0 && !HUD_AT_EDGES.load(Ordering::Relaxed)).then(|| {
        let x = mem.rf32(pane + PANE_TRANSLATE_X);
        mem.wf32(pane + PANE_TRANSLATE_X, x / widen);
        x
    });
    // A banner of nothing but text is narrowed as a whole, at its group: some are animated letter
    // by letter, each placed from the group's matrix and not from the text pane's.
    let banner = (!anchor && !under_anchor).then(|| free_group(mem, pane)).flatten().filter(|&group| all_text(mem, group));
    let narrowed = (banner == Some(pane)).then(|| {
        let scale = mem.rf32(pane + PANE_SCALE_X);
        mem.wf32(pane + PANE_SCALE_X, scale * LAYOUT_SPACE_WIDTH / width as f32);
        scale
    });
    // An anchor inside an anchor: its outer anchor has made up for the wider picture already.
    let nested = (anchor && under_anchor).then(|| {
        let adjust = mem.rf32(info + DRAW_INFO_ADJUST_X);
        // (The console's own narrowing at that width: none at 4:3.)
        mem.wf32(info + DRAW_INFO_ADJUST_X, LAYOUT_SPACE_WIDTH / width.min(NATIVE_WIDTH) as f32);
        adjust
    });
    orig_fn_805a7390(c);
    if let Some(scale) = narrowed {
        mem.wf32(pane + PANE_SCALE_X, scale);
    }
    if let Some(x) = pulled_in {
        mem.wf32(pane + PANE_TRANSLATE_X, x);
    }
    if let Some(adjust) = nested {
        mem.wf32(info + DRAW_INFO_ADJUST_X, adjust);
    }
    // The children have their matrices from this pane's by now, so changing this pane's own
    // matrix changes only what it draws itself.
    let m = pane + PANE_GLOBAL_MATRIX;
    if anchor || under_anchor {
        let drawn = mem.rf32(pane + PANE_WIDTH) * mem.rf32(m).hypot(mem.rf32(m + 16));
        // (In a narrower picture a backdrop runs past the sides as it is.)
        if widen > 1.0 && backdrop_sized(mem, pane) && covers_16_9(drawn, widen) {
            narrow(mem, m, 0.0, backdrop_stretch(drawn, widen));
        }
        // A wipe grows about its own middle, both ways, so the hole keeps its shape.
        let grown = wipe_stretch(mem, pane, width);
        if grown != 1.0 {
            for i in [0, 1, 4, 5] {
                mem.wf32(m + 4 * i, mem.rf32(m + 4 * i) * grown);
            }
        }
    } else if banner.is_some() {
        // Narrowed with its group.
    } else if mem.r32(pane) == TEXT_VTABLE {
        // Text beside an anchor rather than under one (the countdown's "GO!") is a banner too:
        // it is narrowed about the pane it hangs from.
        let about = free_group(mem, pane).unwrap_or_else(|| mem.r32(pane + PANE_PARENT));
        if about != 0 {
            narrow(mem, m, mem.rf32(about + PANE_GLOBAL_MATRIX + 12), LAYOUT_SPACE_WIDTH / width as f32);
        }
    } else if widen > 1.0 && mem.r32(pane) != NULL_PANE_VTABLE && mem.rf32(pane + PANE_WIDTH) < COVERS_PICTURE {
        if let Some(group) = free_group(mem, pane) {
            // The group's matrix is as laid out still: it is narrowed once its children are.
            let origin = mem.rf32(group + PANE_GLOBAL_MATRIX + 12);
            narrow(mem, m, origin, 1.0 / widen);
        }
    }
    if TRACE.load(Ordering::Relaxed) {
        trace_pane(mem, pane, info, anchor || under_anchor);
    }
}

/// The left and right edges in the layout's view of a pane `size` units big, placed by `base`
/// (nw4r's base position: across + 3 × down) and drawn with matrix row 0 `[m00, m01, _, m03]`.
fn drawn_across(size: (f32, f32), base: u8, row0: [f32; 4]) -> (f32, f32) {
    let (w, h) = size;
    let left = match base % 3 {
        0 => 0.0,
        1 => -w / 2.0,
        _ => -w,
    };
    let top = match base / 3 {
        0 => 0.0,
        1 => h / 2.0,
        _ => h,
    };
    let xs = [(left, top), (left + w, top), (left, top - h), (left + w, top - h)].map(|(x, y)| row0[0] * x + row0[1] * y + row0[3]);
    (xs.iter().copied().fold(f32::INFINITY, f32::min), xs.iter().copied().fold(f32::NEG_INFINITY, f32::max))
}

/// Whether edges `(left, right)` in the layout's view lie wholly outside the centred 16:9 area of
/// a picture `width` layout units wide (the view is ±304 across the whole picture).
fn outside_16_9((left, right): (f32, f32), width: u32) -> bool {
    let half = LAYOUT_SPACE_WIDTH / 2.0 * NATIVE_WIDTH as f32 / width as f32;
    right <= -half || left >= half
}

/// Whether a pane hangs from (or is) an anchor that its layout docks to the screen: one whose
/// parent sits at the layout's origin, unscaled. The pointer's anchor hangs from a root pane the
/// game moves to where the remote points, so it is not docked.
fn docked(mem: Mem, pane: u32) -> bool {
    let mut top_anchor = None;
    let mut p = pane;
    for _ in 0..64 {
        if p == 0 {
            break;
        }
        if mem.r8(p + PANE_FLAGS) & PANE_LOCATION_ADJUST != 0 {
            top_anchor = Some(p);
        }
        p = mem.r32(p + PANE_PARENT);
    }
    let Some(anchor) = top_anchor else { return false };
    let parent = mem.r32(anchor + PANE_PARENT);
    if parent == 0 {
        return true;
    }
    let m = parent + PANE_GLOBAL_MATRIX;
    (mem.rf32(m) - 1.0).abs() < 1e-3 && mem.rf32(m + 12).abs() < 0.5
}

/// A layout pane drawn, with its children. In the centred HUD, a docked pane wholly outside the
/// 16:9 area is not drawn itself: see the module notes. For the call it takes the class of a
/// plain pane, which draws nothing itself; its children are drawn as usual.
#[unsafe(no_mangle)]
pub fn hle_pane_draw(c: &mut Cpu) {
    let width = LAYOUT_WIDTH.load(Ordering::Relaxed);
    let (pane, info, mem) = (c.r[3], c.r[4], c.mem);
    let class = mem.r32(pane);
    let hidden = width > NATIVE_WIDTH
        && !HUD_AT_EDGES.load(Ordering::Relaxed)
        && class != NULL_PANE_VTABLE
        && mem.r8(info + DRAW_INFO_FLAGS) & DRAW_INFO_LOCATION_ADJUST != 0
        && mem.r8(pane + PANE_FLAGS) & PANE_VISIBLE != 0
        && !backdrop_sized(mem, pane)
        && docked(mem, pane)
        && outside_16_9(pane_across(mem, pane), width);
    let bar = sb4_input::vr_view() != sb4_input::VR_THEATER && cinema_bar(mem, pane);
    if !hidden && !bar {
        orig_fn_805a7690(c);
        return;
    }
    if TRACE.load(Ordering::Relaxed) {
        let why = if bar { "a cinema bar, in VR's view all round" } else { "past the 16:9 edge" };
        eprintln!("[panes] {info:08x} {:<16} not drawn: {why}", pane_name(mem, pane));
    }
    mem.w32(pane, NULL_PANE_VTABLE);
    orig_fn_805a7690(c);
    mem.w32(pane, class);
}

/// Whether `pane` is one of the cutscenes' two cinema bars: the pictures `FrameU` and `FrameD`
/// of the `CinemaFrame` pane (`LayoutData/CinemaFrame.arc`).
fn cinema_bar(mem: Mem, pane: u32) -> bool {
    if mem.r32(pane) != PICTURE_VTABLE {
        return false;
    }
    let parent = mem.r32(pane + PANE_PARENT);
    (named(mem, pane, b"FrameU") || named(mem, pane, b"FrameD")) && parent != 0 && named(mem, parent, b"CinemaFrame")
}

/// Whether a pane's name is `name` (without making a string of it: asked of every picture drawn).
fn named(mem: Mem, pane: u32, name: &[u8]) -> bool {
    name.iter().enumerate().all(|(i, &b)| mem.r8(pane + PANE_NAME + i as u32) == b) && (name.len() >= 16 || mem.r8(pane + PANE_NAME + name.len() as u32) == 0)
}

/// A pane's name, for tracing.
fn pane_name(mem: Mem, pane: u32) -> String {
    (0..16).map(|i| mem.r8(pane + PANE_NAME + i)).take_while(|&b| b != 0).map(char::from).collect()
}

/// A pane's left and right edges in the layout's view, as last laid out.
fn pane_across(mem: Mem, pane: u32) -> (f32, f32) {
    let m = pane + PANE_GLOBAL_MATRIX;
    let size = (mem.rf32(pane + PANE_WIDTH), mem.rf32(pane + PANE_WIDTH + 4));
    drawn_across(size, mem.r8(pane + PANE_BASE_POSITION), [mem.rf32(m), mem.rf32(m + 4), 0.0, mem.rf32(m + 12)])
}

/// Prints where a pane landed: its name, class (vtable), flags, size, and its left and right
/// edges in the layout's view (±304 is the picture's edge).
fn trace_pane(mem: Mem, pane: u32, info: u32, anchored: bool) {
    let name = pane_name(mem, pane);
    let (w, h) = (mem.rf32(pane + PANE_WIDTH), mem.rf32(pane + PANE_WIDTH + 4));
    let (left, right) = pane_across(mem, pane);
    let flags = mem.r8(pane + PANE_FLAGS);
    eprintln!(
        "[panes] {info:08x} {name:<16} vt {:08x} flags {flags:02x}{} size {w:.0}x{h:.0} x {left:.1}..{right:.1}",
        mem.r32(pane),
        if anchored { " anchored" } else { "" },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_widened_to_cover_the_picture() {
        let width = |aspect: f32| (aspect * FRAME_HEIGHT) as u32;
        // 16:9 and narrower are left as they are.
        assert_eq!(model_stretch(NATIVE_WIDTH, 1.0, 1.02), 1.0);
        assert_eq!(model_stretch(width(4.0 / 3.0), 1.0, 1.02), 1.0);
        // A model framed to 16:9 at 32:9: twice as wide, and a little more.
        assert!((model_stretch(width(32.0 / 9.0), 16.0 / 9.0, 1.02) - 2.04).abs() < 0.01);
        // Wide enough already: as it is.
        assert_eq!(model_stretch(width(21.0 / 9.0), 3.0, 1.0), 1.0);
        // The scenario select's sky covers 21:9 and 32:9 once widened.
        for aspect in [21.0 / 9.0, 64.0 / 27.0, 32.0 / 9.0] {
            assert!(1.83 * model_stretch(width(aspect), 1.83, 1.03) >= aspect);
        }
    }

    #[test]
    fn a_wipe_opens_past_a_wider_picture() {
        // Half the width of the picture inside each hole at its widest, in layout units: to the
        // notch in Mario's head, and to the round wipe's rim at the picture's corners.
        let round = (925.0f32 * 925.0 - 228.0 * 228.0).sqrt();
        for (inside, (_, _, covers)) in [411.0, round].into_iter().zip(LAYOUT_WIPES) {
            assert_eq!(model_stretch(NATIVE_WIDTH, covers, 1.02), 1.0);
            for aspect in [21.0 / 9.0, 64.0 / 27.0, 32.0 / 9.0, 48.0 / 9.0] {
                let width = layout_width(aspect);
                assert!(inside * model_stretch(width, covers, 1.02) >= width as f32 / 2.0, "{covers} at {aspect}");
            }
        }
        // The round wipe is wide enough already for 32:9.
        assert_eq!(model_stretch(layout_width(32.0 / 9.0), LAYOUT_WIPES[1].2, 1.02), 1.0);
    }

    #[test]
    fn widths_follow_the_aspect_ratio() {
        assert_eq!(layout_width(16.0 / 9.0), 812);
        assert_eq!(layout_width(64.0 / 27.0), 1082);
        assert_eq!(layout_width(32.0 / 9.0), 1624);
        // Narrower than 16:9, down to the game's own 4:3 width; narrower still keeps that.
        assert_eq!(layout_width(16.0 / 10.0), 730);
        assert_eq!(layout_width(4.0 / 3.0), 608);
        assert_eq!(layout_width(5.0 / 4.0), 608);
        assert_eq!(layout_width(1.5), 684);
        assert_eq!(layout_width(f64::NAN), 812);
    }

    #[test]
    fn backdrops_reach_the_edges() {
        // At 32:9 an anchored pane is narrowed by 608/1624; stretched, an 812-wide one spans
        // the 608-unit picture and a little more, and so does an 810-wide one.
        for units in [810.0f32, 812.0, 832.0] {
            let drawn = units * 608.0 / 1624.0;
            let spans = drawn * backdrop_stretch(drawn, 2.0);
            assert!(spans >= 608.0, "{units} wide spans {spans}");
            assert!(spans <= 608.0 * 1.03 * OVERSCAN, "{units} wide spans {spans}");
        }
    }

    #[test]
    fn panes_are_placed_by_their_base_position() {
        let at = |base, row0| drawn_across((100.0, 40.0), base, row0);
        let plain = [1.0, 0.0, 0.0, 10.0];
        assert_eq!(at(0, plain), (10.0, 110.0));
        assert_eq!(at(4, plain), (-40.0, 60.0));
        assert_eq!(at(8, plain), (-90.0, 10.0));
        // Turned a quarter: across comes from the height.
        assert_eq!(at(4, [0.0, -1.0, 0.0, 0.0]), (-20.0, 20.0));
    }

    #[test]
    fn only_panes_wholly_past_the_16_9_edge_are_outside() {
        // At 32:9 the 16:9 area is ±152 of the view's ±304.
        assert!(outside_16_9((153.0, 200.0), 1624));
        assert!(outside_16_9((-250.0, -152.0), 1624));
        assert!(!outside_16_9((140.0, 200.0), 1624));
        // A glow across the whole area.
        assert!(!outside_16_9((-215.0, 215.0), 1624));
        assert!(!outside_16_9((153.0, 200.0), 812));
    }

    #[test]
    fn only_16_9_wide_panes_are_stretched() {
        // At 32:9 an anchored pane is narrowed by 608/1624.
        let narrowed = |units: f32| units * 608.0 / 1624.0;
        assert!(covers_16_9(narrowed(812.0), 2.0));
        assert!(covers_16_9(narrowed(832.0), 2.0));
        // A dialog, and a wipe made far bigger than the screen.
        assert!(!covers_16_9(narrowed(700.0), 2.0));
        assert!(!covers_16_9(narrowed(2359.0), 2.0));
    }
}
