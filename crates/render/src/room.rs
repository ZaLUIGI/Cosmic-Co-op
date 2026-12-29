//! The VR theater's room: one of the game's world maps, or Starship Mario, round the screen,
//! drawn from the game's own models, textures and animations.
//!
//! The models are read from the player's copy of the game (its `files` folder) and placed as
//! the game places them: a world's scenery all round, its map's routes, and its galaxies'
//! miniatures on the map's points, from the map's own tables, every galaxy shown open; or
//! Starship Mario with its parts, seen from its deck. Each model is lit with the game's own light set
//! for its kind, from the stage's light data. Each eye's picture is written as GX commands into
//! a graphics command stream of the room's own, with guest memory of its own holding the model
//! files, so the room is drawn exactly as the game draws (and with the HD texture pack's copies
//! where the game's would be).

use sb4_formats::archive::Archive;
use sb4_formats::bcsv::{Table, Value};
use sb4_gx::{Command, CommandStream, Frame};
use sb4_j3d::anim::{ColorAnim, ColorReg, JointAnim, MaterialColorAnim, ShapeVisibility, TexAnim, TexPattern, TexSrt};
use sb4_j3d::feed::{self, Light, Lighting, Picture};
use sb4_j3d::math::{self, Mtx};
use sb4_j3d::Model;
use sb4_runtime::Mem;
use sb4_settings::VrTheme;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

/// Set in every id the room's frames carry (textures, kept geometry, frame numbers), so they
/// never meet the game's own in the renderer.
pub const ROOM_IDS: u64 = 1 << 62;

/// The nearest and farthest anything is drawn, in metres and game units.
const NEAR_METRES: f32 = 0.05;
const FAR_UNITS: f32 = 1.5e6;

/// Where the room's model files go in its guest memory: two halves of MEM2, taken in turn, so
/// that a new room is written where the one before was not.
const HALVES: [u32; 2] = [0x1000_0000, 0x1200_0000];
const HALF_SIZE: u32 = 0x0200_0000;

/// The picture's own light, for what the game's light sets do not cover: from above, a little
/// from the side and behind the seat.
const LIGHT: [f32; 3] = [0.3, -1.0, -0.6];

/// The game's animations run at 60 frames a second.
const ANIMATION_FPS: f64 = 60.0;

/// A model and its animations, read from an archive.
struct Loaded {
    model: Model,
    joints: Option<JointAnim>,
    textures: Option<(TexAnim, Vec<Option<u16>>)>,
    colors: Option<(ColorAnim, Vec<Option<u16>>)>,
    material_colors: Option<(MaterialColorAnim, Vec<Option<u16>>)>,
    patterns: Option<(TexPattern, Vec<Option<u16>>)>,
    visibility: Option<ShapeVisibility>,
    /// The frame its texture, colour, material colour and texture pattern animations are
    /// stopped at, when they are lists of looks the game picks from and not motion (see
    /// [`Anims::held`]).
    held: Option<u16>,
}

/// Which of the game's light sets a model is lit with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LightKind {
    /// The picture's own light: the skies, which the game does not light.
    Own,
    /// Planets, and the world maps' routes and galaxies.
    Planet,
    /// Objects and characters.
    Strong,
    /// The player, and the player's marker on a world map.
    Player,
}

/// A stage's light sets, from the game's light data.
#[derive(Default)]
struct Lights {
    planet: Option<Lighting>,
    strong: Option<Lighting>,
    player: Option<Lighting>,
}

impl Lights {
    fn get(&self, kind: LightKind) -> Option<&Lighting> {
        match kind {
            LightKind::Own => None,
            LightKind::Planet => self.planet.as_ref(),
            LightKind::Strong => self.strong.as_ref(),
            LightKind::Player => self.player.as_ref(),
        }
    }
}

/// A model placed in the room.
struct Piece {
    loaded: usize,
    /// Model space to room space; for a sky, to the eye's position in the room.
    world: Mtx,
    sky: bool,
    light: LightKind,
    /// Carried by a joint of an earlier piece (its place in the pieces, and the joint), as
    /// the game hangs one model on another: `world` is then its place in that joint's space.
    /// The carrier is a piece with a place of its own: not a sky, nor carried itself.
    on: Option<(usize, u16)>,
}

/// What a room is made of, read from the game's files.
struct Scene {
    theme: VrTheme,
    loaded: Vec<Loaded>,
    pieces: Vec<Piece>,
    lights: Lights,
    /// Where the seat is in the room, in game units, and which way it faces (radians about Y;
    /// 0 is down -Z).
    seat: [f32; 3],
    yaw: f32,
    /// Game units to the metre: how big the place seems.
    scale: f32,
}

/// A scene in the room's memory: where each model's file is.
struct Placed {
    scene: Scene,
    bases: Vec<u32>,
    /// For each skinned model: where its normals, posed anew for every picture, are kept, and
    /// which draw matrix each of them moves with (see [`pose_normals`]).
    normals: Vec<Option<(u32, Vec<Option<u16>>)>>,
}

/// Every model's joints as their animations have them at one moment: the same for both eyes,
/// so worked out once a frame. For each of the scene's loaded models (empty for one nothing
/// shows): its joints' local matrices, the joints' matrices in model space, and its draw
/// matrices' values; and how it looks.
struct Posed {
    frame_no: f64,
    looks: Vec<Looks>,
    local: Vec<Vec<Mtx>>,
    world: Vec<Vec<Mtx>>,
    draws: Vec<Vec<Mtx>>,
}

/// What a model's animations change of how it looks at a moment: its materials' texture places,
/// colours, textures and material colours, and its shapes that are not drawn.
#[derive(Default)]
struct Looks {
    tex: Vec<(u16, u8, TexSrt)>,
    colors: Vec<(u16, ColorReg, [i16; 4])>,
    patterns: Vec<(u16, u8, u16)>,
    material_colors: Vec<(u16, [u8; 4])>,
    hidden: Vec<u16>,
}

impl Looks {
    fn of(loaded: &Loaded, frame_no: f64) -> Looks {
        // A list of looks is shown at the frame the game stops it on; motion runs.
        let look = loaded.held.map_or(frame_no, f64::from);
        let mut looks = Looks::default();
        if let Some((anim, materials)) = &loaded.textures {
            looks.tex.extend(anim.at(look).zip(materials).filter_map(|((_, slot, srt), m)| m.map(|m| (m, slot, srt))));
        }
        if let Some((anim, materials)) = &loaded.colors {
            looks.colors.extend(anim.at(look).zip(materials).filter_map(|((_, reg, rgba), m)| m.map(|m| (m, reg, rgba))));
        }
        if let Some((anim, materials)) = &loaded.patterns {
            looks.patterns.extend(anim.at(look).zip(materials).filter_map(|((_, map, texture), m)| m.map(|m| (m, map, texture))));
        }
        if let Some((anim, materials)) = &loaded.material_colors {
            looks.material_colors.extend(anim.at(look).zip(materials).filter_map(|((_, rgba), m)| m.map(|m| (m, rgba))));
        }
        if let Some(visibility) = &loaded.visibility {
            looks.hidden.extend(visibility.hidden(frame_no));
        }
        looks
    }
}

impl Posed {
    fn of(placed: &Placed, frame_no: f64) -> Posed {
        let scene = &placed.scene;
        // The models drawn, carrying others or posing their normals.
        let mut needed: Vec<bool> = placed.normals.iter().map(Option::is_some).collect();
        needed.resize(scene.loaded.len(), false);
        for piece in &scene.pieces {
            needed[piece.loaded] = true;
            if let Some((carrier, _)) = piece.on
                && let Some(carrier) = scene.pieces.get(carrier)
            {
                needed[carrier.loaded] = true;
            }
        }
        let mut posed = Posed { frame_no, looks: Vec::new(), local: Vec::new(), world: Vec::new(), draws: Vec::new() };
        for (loaded, needed) in scene.loaded.iter().zip(needed) {
            posed.looks.push(if needed { Looks::of(loaded, frame_no) } else { Looks::default() });
            let (local, world, draws) = if needed {
                let local = pose_of(loaded, frame_no);
                let world = loaded.model.world_matrices(&local);
                let draws = loaded.model.draw_matrix_values(&world);
                (local, world, draws)
            } else {
                Default::default()
            };
            posed.local.push(local);
            posed.world.push(world);
            posed.draws.push(draws);
        }
        posed
    }
}

/// [`Room::settled`], of what it goes by: the theme of the room `shown`, the one `wanted`,
/// whether one is being read (`loading`) and whether the wanted one could not be had (`failed`).
/// A room chosen and not yet there is still to come, though the one before is shown meanwhile:
/// a picture that came back from black with that one would show the change.
fn settled(shown: Option<VrTheme>, wanted: VrTheme, loading: bool, failed: bool) -> bool {
    failed || (!loading && shown == Some(wanted))
}

/// The room.
pub struct Room {
    files: PathBuf,
    stream: CommandStream,
    mem: Mem,
    frames: Receiver<Frame>,
    placed: Option<Placed>,
    /// Its models as they were posed for the last picture (see [`Posed`]).
    posed: Option<Posed>,
    /// The theme wanted, and the scene being read on a thread of its own (one at a time: the
    /// wanted one is read next if it changed meanwhile).
    wanted: VrTheme,
    loading: Option<(VrTheme, Receiver<Result<Scene, String>>)>,
    /// When the wanted theme could not be read (a file locked for a moment, a thread that
    /// ended): choosing it again reads it again, a few seconds on at the soonest.
    failed: Option<Instant>,
    half: usize,
    started: Instant,
    /// The room's textures whose mip levels are painted (see [`with_small_levels`]).
    painted: HashSet<u64>,
    /// Starship Mario is seen from its helm (see [`HELM_SEAT`]), not its deck's seat.
    helm: bool,
}

impl Room {
    /// A room showing `theme`, read from the game's `files` folder; with `hd_keys`, the HD
    /// pack's textures where it has them. It is empty (black) until the theme has been read.
    /// With `texture_pack`, the player's own texture pack too: its pictures come before the HD
    /// pack's copies, as in the game.
    pub fn new(files: PathBuf, theme: VrTheme, hd_keys: Option<Arc<HashSet<u64>>>, texture_pack: Option<Arc<sb4_hd::community::Pack>>) -> Room {
        let mut stream = CommandStream::new();
        stream.set_community_pack(texture_pack);
        let (tx, frames) = channel();
        stream.set_sink(Box::new(move |frame| {
            let _ = tx.send(frame);
        }));
        stream.set_hd_pack(hd_keys);
        // Development aid, `SB4_VR_TRACE=<first>-<last>`: the room's own frames in that range
        // are traced as the game's are with `--trace-gx`.
        if let Some((first, last)) = std::env::var("SB4_VR_TRACE").ok().and_then(|v| {
            let (a, b) = v.split_once('-').unwrap_or((&v, &v));
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        }) {
            stream.set_trace(first..=last);
        }
        let mut room = Room {
            files,
            stream,
            mem: Mem::new(),
            frames,
            placed: None,
            posed: None,
            wanted: theme,
            loading: None,
            failed: None,
            half: 0,
            started: Instant::now(),
            painted: HashSet::new(),
            helm: false,
        };
        room.load(theme);
        room
    }

    /// Whether there is nothing more to wait for: the room wanted is the one shown, or it could
    /// not be read or placed (the room before stays then, or none, with the screen in it).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn settled(&self) -> bool {
        settled(self.placed.as_ref().map(|placed| placed.scene.theme), self.wanted, self.loading.is_some(), self.failed.is_some())
    }

    /// Whether a theme has been read and is shown.
    pub fn ready(&self) -> bool {
        self.placed.is_some()
    }

    /// Starship Mario seen from its helm (`true`) or its deck's seat, from now on.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn set_helm(&mut self, helm: bool) {
        self.helm = helm;
    }

    /// Shows `theme` from now on (once it has been read; the room before stays until then).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set_theme(&mut self, theme: VrTheme) {
        // (The same theme again, where it could not be read: once more, not at every call.)
        let again = self.loading.is_none() && self.failed.is_some_and(|at| at.elapsed() >= std::time::Duration::from_secs(3));
        if theme != self.wanted || again {
            self.wanted = theme;
            self.failed = None;
            // Flicking through the themes reads only the one stopped at, after the one being read.
            if self.loading.is_none() {
                self.load(theme);
            }
        }
    }

    fn load(&mut self, theme: VrTheme) {
        let (tx, rx) = channel();
        let files = self.files.clone();
        let spawned = std::thread::Builder::new().name("vr-room".into()).spawn(move || {
            let _ = tx.send(read_scene(&files, theme));
        });
        self.loading = spawned.is_ok().then_some((theme, rx));
        if self.loading.is_none() {
            // (No thread to read it on: not read, as far as whoever waits for it goes.)
            self.failed = Some(Instant::now());
        }
    }

    /// Takes a scene that has finished being read, and puts its models in memory.
    fn take_loaded(&mut self) {
        let Some((theme, rx)) = &self.loading else { return };
        let read = match rx.try_recv() {
            Ok(read) => Some(read),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        let theme = *theme;
        self.loading = None;
        if theme != self.wanted {
            // Another theme was chosen meanwhile.
            self.load(self.wanted);
            return;
        }
        let scene = match read {
            Some(Ok(scene)) => scene,
            Some(Err(e)) => {
                eprintln!("[vr] the room could not be read: {e}");
                self.failed = Some(Instant::now());
                return;
            }
            None => {
                self.failed = Some(Instant::now());
                return;
            }
        };
        debug_assert_eq!(scene.theme, theme);
        // (The half the room shows is not written in: the other is, and is the room's once all of
        // it is placed there. A scene that does not fit leaves the shown one as it was.)
        let half = (self.half + 1) % HALVES.len();
        let start = HALVES[half];
        let mut next = start;
        let mut bases = Vec::with_capacity(scene.loaded.len());
        let mut normals = Vec::with_capacity(scene.loaded.len());
        for loaded in &scene.loaded {
            // A skinned model's normals get room of their own after its file, apart from it and
            // from the next model by the size of the pieces of memory the command stream watches
            // for change (256 bytes): they are written anew for every picture, and a display
            // list sharing such a piece with them would be read anew every time too.
            let users = Some(&loaded.model).filter(|m| m.skinned()).and_then(Model::normal_users);
            let posed = users.as_ref().and_then(|users| loaded.model.posed_normals(users, &[])).map_or(0, |n| n.len() as u32);
            let apart = if posed > 0 { 256 } else { 32 };
            let len = loaded.model.bytes.len() as u32;
            let normals_at = (next + len).next_multiple_of(apart);
            if normals_at + posed > start + HALF_SIZE {
                eprintln!("[vr] the room's models do not fit in its memory");
                self.failed = Some(Instant::now());
                return;
            }
            self.mem.write_bytes(next, &loaded.model.bytes);
            bases.push(next);
            normals.push(users.filter(|_| posed > 0).map(|users| (normals_at, users)));
            next = (normals_at + posed).next_multiple_of(apart);
        }
        self.half = half;
        self.placed = Some(Placed { scene, bases, normals });
        self.posed = None;
    }

    /// The room as one eye sees it at `at`: its GX frame, made by the room's command stream.
    /// `units` is the picture's size in GX units ([`crate::renderer::Renderer::eye_units`]).
    pub fn frame(&mut self, view: &sb4_xr::View, units: (u32, u32), at: Instant) -> Option<Frame> {
        self.take_loaded();
        let frame_no = at.saturating_duration_since(self.started).as_secs_f64() * ANIMATION_FPS;
        // Once for both eyes, which see the same moment.
        if let Some(placed) = &self.placed
            && self.posed.as_ref().is_none_or(|p| p.frame_no != frame_no)
        {
            let posed = Posed::of(placed, frame_no);
            pose_normals(placed, &posed, self.mem);
            self.posed = Some(posed);
        }
        let seat = self.placed.as_ref().filter(|p| self.helm && p.scene.theme == VrTheme::Starship).map(|_| (HELM_SEAT, HELM_YAW));
        let picture = picture_posed(self.placed.as_ref().zip(self.posed.as_ref()), view, units, seat);
        let mut markers = Vec::new();
        self.stream.write(&picture.bytes, self.mem, &mut markers);
        let mut frame = None;
        while let Ok(f) = self.frames.try_recv() {
            frame = Some(f);
        }
        let mut frame = frame?;
        with_small_levels(&mut frame, &mut self.painted);
        namespace(&mut frame);
        Some(frame)
    }
}

/// A model's joints as its animation has them `frame_no` frames after the room started.
fn pose_of(loaded: &Loaded, frame_no: f64) -> Vec<Mtx> {
    match &loaded.joints {
        Some(anim) => anim.pose(&loaded.model, frame_no),
        None => loaded.model.rest_pose(),
    }
}

/// Writes every skinned model's normals, turned into model space as the model is `posed`, to
/// their place in the room's memory, for the pictures of that moment to read (the game does
/// this for its skinned models each frame; see `Model::posed_normals`).
fn pose_normals(placed: &Placed, posed: &Posed, mem: Mem) {
    for ((loaded, normals), draws) in placed.scene.loaded.iter().zip(&placed.normals).zip(&posed.draws) {
        let Some((at, users)) = normals else { continue };
        if let Some(normals) = loaded.model.posed_normals(users, draws) {
            mem.write_bytes(*at, &normals);
        }
    }
}

/// One eye's picture of a placed scene (of nothing, before one has been read), `frame_no`
/// animation frames after the room started, as GX commands. A skinned model's normals are
/// read where [`pose_normals`] writes them: it has to have run for the same moment.
#[cfg(test)]
fn picture(placed: Option<&Placed>, view: &sb4_xr::View, units: (u32, u32), frame_no: f64) -> feed::Commands {
    let posed = placed.map(|placed| Posed::of(placed, frame_no));
    picture_posed(placed.zip(posed.as_ref()), view, units, None)
}

/// [`picture`], with the scene's models as [`Posed`] at `frame_no`, from `seat` (a place and turn
/// in place of the scene's own).
fn picture_posed(placed: Option<(&Placed, &Posed)>, view: &sb4_xr::View, units: (u32, u32), seat: Option<([f32; 3], f32)>) -> feed::Commands {
    let (eye_in_room, scale) = match placed.map(|(placed, _)| placed) {
        Some(p) => (eye_in_room(&p.scene, view, seat), p.scene.scale),
        None => (eye_in_room_default(view), 100.0),
    };
    let fov = view.fov;
    let eye = feed::Eye {
        view: math::inverse(&eye_in_room).unwrap_or(math::IDENTITY),
        projection: feed::perspective(fov.angle_left, fov.angle_right, fov.angle_up, fov.angle_down, NEAR_METRES * scale, FAR_UNITS),
        width: units.0,
        height: units.1,
    };
    let mut picture = Picture::begin(eye, LIGHT);
    if let Some((placed, posed)) = placed {
        let scene = &placed.scene;
        let eye_at = [eye_in_room[0][3], eye_in_room[1][3], eye_in_room[2][3]];
        for piece in &scene.pieces {
            let loaded = &scene.loaded[piece.loaded];
            let pose = &posed.local[piece.loaded];
            let looks = &posed.looks[piece.loaded];
            let world = match piece.on {
                // Carried: the carrier's place, its joint as it is posed now, then its own.
                Some((carrier, joint)) => {
                    // Without its carrier it has no place: not drawn.
                    let Some(carrier) = scene.pieces.get(carrier) else { continue };
                    let joints = &posed.world[carrier.loaded];
                    let joint = joints.get(joint as usize).copied().unwrap_or(math::IDENTITY);
                    math::mul(&math::mul(&carrier.world, &joint), &piece.world)
                }
                None if piece.sky => math::mul(&math::translation(eye_at), &piece.world),
                None => piece.world,
            };
            picture.draw(&feed::Instance {
                model: &loaded.model,
                base: placed.bases[piece.loaded],
                world,
                pose,
                draw_matrices: Some(&posed.draws[piece.loaded]),
                tex: &looks.tex,
                colors: &looks.colors,
                patterns: &looks.patterns,
                material_colors: &looks.material_colors,
                lighting: scene.lights.get(piece.light),
                normals: placed.normals[piece.loaded].as_ref().map(|n| n.0),
                hidden: &looks.hidden,
                // The game draws a sky, see-through layers and all, before anything else.
                sky: piece.sky,
            });
        }
    }
    picture.finish()
}

/// The highest level of detail a room's texture is sampled down to: past any texture's last.
const SMALLEST_LEVEL: u32 = 10 * 16;

/// Gives a room frame's textures every mip level down to one texel, and has its draws use
/// them, blending between levels.
///
/// The game draws most of these textures at one size, from a camera that keeps its distance, and
/// stores many with no smaller levels. The room shows them from a seat that turns and leans, a
/// sky's stars or clouds far smaller than their texels: without smaller levels they
/// sparkle with every movement of the head. Textures whose levels are painted (to fade with
/// distance) are left as the game samples them; `painted` remembers which those are.
fn with_small_levels(frame: &mut Frame, painted: &mut HashSet<u64>) {
    for id in &frame.evictions {
        painted.remove(id);
    }
    for upload in &mut frame.uploads {
        if upload.painted_mips != Default::default() {
            painted.insert(upload.id);
            continue;
        }
        painted.remove(&upload.id);
        add_small_levels(upload);
    }
    for command in &mut frame.commands {
        let Command::Draw(draw) = command else { continue };
        for t in draw.textures.iter_mut().filter(|t| t.id != 0 && !painted.contains(&t.id)) {
            t.sampler = small_levels_sampler(t.sampler);
        }
    }
}

/// A sampler word that reads every level a texture has, blending between them, where the
/// game's read one level or stopped at the game's smallest. Point-sampled textures stay so.
fn small_levels_sampler(word: u32) -> u32 {
    use sb4_gx::frame::sampler;
    if !sampler::min_linear(word) {
        return word;
    }
    // Linear between mips (mode 2), from the largest level to the smallest.
    (word & !(3 << 5) & !(0xFF << 16) & !(0xFF << 24)) | 2 << 5 | SMALLEST_LEVEL << 16
}

/// Adds the levels a texture upload lacks, each half the one before, down to one texel. Colour
/// is weighted by alpha, so see-through texels do not darken what is beside them; except in a
/// texture whose every texel has one value for colour and alpha alike (the intensity formats),
/// where alpha is brightness, not cover, and weighting by it would keep a faint star or glow at
/// full brightness however small it is drawn.
fn add_small_levels(upload: &mut sb4_gx::frame::TextureUpload) {
    let intensity = upload.rgba.chunks_exact(4).all(|p| p[0] == p[3] && p[1] == p[3] && p[2] == p[3]);
    let size = |level: u32| ((upload.width >> level).max(1) as usize, (upload.height >> level).max(1) as usize);
    let levels = upload.levels.max(1);
    let mut start: usize = (0..levels - 1).map(|l| size(l).0 * size(l).1 * 4).sum();
    let (mut w, mut h) = size(levels - 1);
    if upload.rgba.len() != start + w * h * 4 {
        return;
    }
    let mut level = levels;
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = Vec::with_capacity(nw * nh * 4);
        for y in 0..nh {
            for x in 0..nw {
                let (mut sum, mut weighted) = ([0u32; 4], [0u32; 3]);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                    let p = &upload.rgba[start + (sy * w + sx) * 4..][..4];
                    for c in 0..4 {
                        sum[c] += p[c] as u32;
                    }
                    for c in 0..3 {
                        weighted[c] += p[c] as u32 * p[3] as u32;
                    }
                }
                for c in 0..3 {
                    next.push(if sum[3] > 0 && !intensity { ((weighted[c] + sum[3] / 2) / sum[3]) as u8 } else { ((sum[c] + 2) / 4) as u8 });
                }
                next.push(((sum[3] + 2) / 4) as u8);
            }
        }
        start += w * h * 4;
        upload.rgba.extend_from_slice(&next);
        (w, h) = (nw, nh);
        level += 1;
    }
    upload.levels = level;
}

/// Marks every id in a room frame with [`ROOM_IDS`].
fn namespace(frame: &mut Frame) {
    frame.number |= ROOM_IDS;
    for u in &mut frame.uploads {
        u.id |= ROOM_IDS;
    }
    for id in frame.evictions.iter_mut().chain(frame.geometry_evictions.iter_mut()) {
        *id |= ROOM_IDS;
    }
    for g in &mut frame.geometry_uploads {
        g.id |= ROOM_IDS;
    }
    for c in &mut frame.commands {
        match c {
            Command::Draw(d) => {
                for t in d.textures.iter_mut().filter(|t| t.id != 0) {
                    t.id |= ROOM_IDS;
                }
                if d.geometry != 0 {
                    d.geometry |= ROOM_IDS;
                }
            }
            Command::CopyToTexture(t) => t.id |= ROOM_IDS,
            _ => {}
        }
    }
}

/// Where the eye is in the room, in game units, looking down its -Z: the seat's place and
/// turn, then the eye's place in the seat's space (metres, scaled) and its turn.
fn eye_in_room(scene: &Scene, view: &sb4_xr::View, seat: Option<([f32; 3], f32)>) -> Mtx {
    let (at, yaw) = seat.unwrap_or((scene.seat, scene.yaw));
    let seat = math::mul(&math::translation(at), &math::rotation_y(yaw));
    math::mul(&seat, &eye_in_seat(view, scene.scale))
}

fn eye_in_room_default(view: &sb4_xr::View) -> Mtx {
    eye_in_seat(view, 100.0)
}

fn eye_in_seat(view: &sb4_xr::View, scale: f32) -> Mtx {
    let (q, p) = (view.pose.orientation, view.pose.position);
    math::from_pose([q.x, q.y, q.z, q.w], [p.x * scale, p.y * scale, p.z * scale])
}

// ---------------------------------------------------------------------------------------------
// The themes
// ---------------------------------------------------------------------------------------------

/// How big the world maps seem (game units to the metre).
const WORLD_SCALE: f32 = 250.0;

/// Where the seat is in each world map's room, worlds 1 to 6 and S, and which way it faces
/// (degrees to the left of -Z).
///
/// The game's screen stands straight ahead of the seat at eye height and hides what is behind
/// it, and a world map is a strip of galaxies some 400 m long at this size and 60 m deep. Seen
/// from its near side looking in, as the room first had it, the galaxies in view stood behind
/// the screen and the rest were specks far off to both sides, with nothing behind the seat.
/// Each seat here is among the galaxies, about level with them (they float 10 m over the
/// route, which runs below), where the most of them stand large to both sides of the screen
/// and none behind it or in the player's face, and it faces a calm part of the sky, so that
/// the world's sun, nebula or black hole is found by looking round and does not glare round
/// the picture. They were found by scoring every place and direction on a grid for that (what
/// each galaxy's size in view is, how much of it the screen hides, whether both sides have
/// their share), and picked from pictures of the best few of each world; a test holds them to
/// it.
const WORLD_SEATS: [([f32; 3], f32); 7] = [
    // By the start of the route: Starship Mario's marker to the left, the galaxies trailing
    // off to the right.
    ([-47_000.0, 3_200.0, 2_900.0], -15.0),
    ([-6_000.0, 2_300.0, 0.0], 0.0),
    ([13_000.0, 2_600.0, -3_000.0], 165.0),
    ([-25_000.0, 3_200.0, 0.0], 0.0),
    ([-23_000.0, 2_000.0, 800.0], 0.0),
    ([-7_000.0, 3_200.0, 0.0], 0.0),
    ([4_000.0, 2_600.0, 6_000.0], 165.0),
];

/// A world map's miniature galaxies stand this far above their points unless the map says;
/// the player's marker floats as high.
const MINIATURE_LIFT: f32 = 2_500.0;

/// The route models are a strip 1000 units long down +X.
const ROUTE_LINE_LENGTH: f32 = 1000.0;

/// Starship Mario at about a person's size, and the seat: standing on the ship's main deck
/// (its floor, from the ship's collision file, is level at 2120 from the bow garden back to
/// the helm; the eyes are 1.6 m over it), on the path by the middle garden, facing across the
/// ship to port (down -X). The screen stands against the open sky over the rail; Lubba is to
/// the left of it seven metres off with the wheel beyond him, a Luma and the chimney to the
/// right with the bow garden, and the star list board and the tree are behind. At the helm,
/// where the seat first was, facing the bow, the screen hid the deck with its chimney and
/// tree, Lubba stood over the seat four metres off and the wheel was at the player's back.
/// The player asked to be on the ship itself: a seat tried above the stern, looking over the
/// whole deck as the game's camera does, was turned down for that.
const SHIP_SCALE: f32 = 100.0;
const SHIP_DECK: f32 = 2_120.0;
const SHIP_SEAT: [f32; 3] = [100.0, SHIP_DECK + 160.0, 700.0];
const SHIP_YAW: f32 = std::f32::consts::FRAC_PI_2;

/// Starship Mario's helm, where the player stands while a galaxy and its star are picked: on the
/// yellow world map panel right behind the wheel (its rim spans 1538 to 1746 down the ship, the
/// panel from 1139), facing it and the stern, the screen over the panel's far end.
const HELM_SEAT: [f32; 3] = [0.0, SHIP_DECK + 160.0, 1430.0];
const HELM_YAW: f32 = std::f32::consts::PI;

/// Reads a theme's models and where they go.
fn read_scene(files: &Path, theme: VrTheme) -> Result<Scene, String> {
    let mut reader = Reader { objects: files.join("ObjectData"), loaded: Vec::new(), keys: Vec::new() };
    let mut pieces = Vec::new();
    let (stage, seat, yaw, scale) = match theme.world() {
        Some(world) => {
            read_world(&mut reader, &mut pieces, world)?;
            let (seat, faces) = WORLD_SEATS[(usize::from(world).max(1) - 1).min(WORLD_SEATS.len() - 1)];
            (format!("WorldMap{world:02}Galaxy"), seat, faces.to_radians(), WORLD_SCALE)
        }
        None => {
            read_ship(&mut reader, &mut pieces)?;
            ("MarioFaceShipGalaxy".to_string(), SHIP_SEAT, SHIP_YAW, SHIP_SCALE)
        }
    };
    let lights = read_lights(files, &stage);
    Ok(Scene { theme, loaded: reader.loaded, pieces, lights, seat, yaw, scale })
}

fn piece(loaded: usize, world: Mtx, light: LightKind) -> Piece {
    Piece { loaded, world, sky: false, light, on: None }
}

/// Places a model, unturned, at `at`.
fn place(reader: &mut Reader, pieces: &mut Vec<Piece>, name: &str, anims: Anims, at: [f32; 3], light: LightKind) {
    match reader.load_with(name, anims) {
        Ok(loaded) => pieces.push(piece(loaded, math::translation(at), light)),
        Err(e) => eprintln!("[vr] {e}"),
    }
}

/// A world map as the room shows it: the world's scenery all round, the map's routes and
/// points, the parts on them, the galaxies' miniatures (every one shown, and open) and the
/// player's marker at the start. The seat is in [`WORLD_SEATS`].
///
/// The scenery is `WorldMapNNSky`: the world's suns, planets and galaxies as the game sets them
/// round Starship Mario while the ship is in that world, made to be looked at in every direction
/// from the middle. The map screen's own backdrop (`WorldMapNNModel` under the stars of
/// `VR_GrandGalaxy`) is the same scenery built as a stage set for the map's camera, far off and
/// facing one way: from a seat among the routes its textures are stretched into streaks, its
/// sheets of cloud and bands of stars end in straight cuts behind the seat, and its largest
/// pieces fill the view. Drawn together, as the room first drew them, the two put everything
/// there twice and laid two shells of deep space at almost one distance, which flickered against
/// each other as the head moved.
fn read_world(reader: &mut Reader, pieces: &mut Vec<Piece>, world: u8) -> Result<(), String> {
    let scenery = reader.load(&format!("WorldMap{world:02}Sky"))?;
    pieces.push(Piece { sky: true, ..piece(scenery, math::IDENTITY, LightKind::Own) });

    let map = reader.archive(&format!("WorldMap{world:02}"))?;
    let points = map_points(&map);

    // Every point and route open; the routes a hungry Luma made in its colour.
    for point in points.values() {
        let colors = if point.color_change { "TicoBuild" } else { "Normal" };
        place(reader, pieces, "MiniRoutePoint", Anims { visibility: Some("Open"), colors: Some(colors), ..Anims::DEFAULT }, point.at, LightKind::Planet);
    }
    for link in map_links(&map) {
        let (Some(a), Some(b)) = (points.get(&link.a), points.get(&link.b)) else { continue };
        let (dx, dz) = (b.at[0] - a.at[0], b.at[2] - a.at[2]);
        let length = (dx * dx + dz * dz).sqrt();
        if length < 1.0 {
            continue;
        }
        let colors = if link.color_change { "TicoBuild" } else { "Normal" };
        match reader.load_with("MiniRouteLine", Anims { visibility: Some("Open"), colors: Some(colors), ..Anims::DEFAULT }) {
            Ok(loaded) => {
                let world = math::from_srt([length / ROUTE_LINE_LENGTH, 1.0, 1.0], [0.0, (-dz).atan2(dx), 0.0], a.at);
                pieces.push(piece(loaded, world, LightKind::Planet));
            }
            Err(e) => eprintln!("[vr] {e}"),
        }
    }

    // What stands on the points.
    for (kind, index) in map_parts(&map) {
        let Some(point) = points.get(&index) else { continue };
        let lifted = [point.at[0], point.at[1] + MINIATURE_LIFT, point.at[2]];
        match kind.as_str() {
            "WorldWarpPoint" => place(reader, pieces, "MiniWorldWarpPoint", Anims { joints: Some("Open"), textures: Some("Open"), ..Anims::DEFAULT }, point.at, LightKind::Planet),
            // A star gate stands on its point as a block, wider than the point, until the player
            // has the stars for it; opened (`Open.bck`), it shrinks to nothing and the map shows
            // the bare point from then on. Everything here is shown open, so no gate is placed:
            // drawn waiting (`Standby.bck`), World S's first gate filled the view below the seat.
            "StarCheckPoint" => {}
            "StarPieceMine" => place(reader, pieces, "MiniStarPieceMine", Anims::DEFAULT, point.at, LightKind::Planet),
            "TicoRouteCreator" => {
                let before = pieces.len();
                place(reader, pieces, "MiniTicoMaster", Anims::DEFAULT, lifted, LightKind::Planet);
                if pieces.len() > before {
                    star_bits(reader, pieces, before);
                }
            }
            "EarthenPipe" => place(reader, pieces, "MiniEarthenPipe", Anims::DEFAULT, point.at, LightKind::Planet),
            _ => {}
        }
    }

    // The galaxies, at their smaller size (the game grows the one being pointed at).
    for (name, at, scale) in miniatures(&map, &points) {
        match reader.load(&name) {
            Ok(loaded) => pieces.push(piece(loaded, math::mul(&math::translation(at), &math::scale(scale)), LightKind::Planet)),
            Err(e) => eprintln!("[vr] {e}"),
        }
    }

    // Starship Mario's marker where the world's route starts.
    if let Some(start) = points.get(&0) {
        let at = [start.at[0], start.at[1] + MINIATURE_LIFT, start.at[2]];
        place(reader, pieces, "MiniPlayerRocket", Anims { joints: Some("Wait"), colors: Some(""), ..Anims::DEFAULT }, at, LightKind::Player);
    }
    Ok(())
}

/// The star bits a hungry Luma holds up on its two sticks: the game's star bit model on the
/// joints the Luma's model has for them (`StarPieceL`, `StarPieceR`, which also give their size),
/// with the star bit's look for the world map (`WorldMap.btk`). A star bit's colour is one frame
/// of `StarPieceCC`, six in all, which the game picks as it makes one; which two this Luma holds
/// is not in its files, so the first two are taken.
fn star_bits(reader: &mut Reader, pieces: &mut Vec<Piece>, luma: usize) {
    for (joint, color) in [("StarPieceL", 0), ("StarPieceR", 1)] {
        let model = &reader.loaded[pieces[luma].loaded].model;
        let Some(joint) = model.joints.iter().position(|j| j.name == joint) else { continue };
        let anims = Anims { joints: Some(""), textures: Some("WorldMap"), colors: Some(""), material_colors: Some("StarPieceCC"), held: Some(color), ..Anims::DEFAULT };
        match reader.load_with("StarPiece", anims) {
            Ok(loaded) => pieces.push(Piece { on: Some((luma, joint as u16)), ..piece(loaded, math::IDENTITY, pieces[luma].light) }),
            Err(e) => eprintln!("[vr] {e}"),
        }
    }
}

/// Starship Mario as the hub's stage places it once it has changed into the ship: the hull and
/// its core, the dressing room, the helm with its wheel and panel, the chimney, the tree, the
/// jets, the star list board, Lubba by the wheel and a Luma; under the first world map's sky.
fn read_ship(reader: &mut Reader, pieces: &mut Vec<Piece>) -> Result<(), String> {
    if let Ok(loaded) = reader.load("WorldMap01Sky") {
        pieces.push(Piece { sky: true, ..piece(loaded, math::scale(1.5), LightKind::Own) });
    }
    let deg = |d: f32| d.to_radians();
    let none = Some("");
    let parts: [(&str, Anims, [f32; 3], [f32; 3], LightKind); 14] = [
        ("MarioFaceShipPlanet", Anims::DEFAULT, [0.0, 0.0, 200.0], [0.0; 3], LightKind::Planet),
        ("MarioFaceShipPlanetCore", Anims::DEFAULT, [0.0, 0.0, 200.0], [0.0; 3], LightKind::Planet),
        // The dressing room's colour and texture animations are three looks, one a frame (its
        // stone ring plain, red or green, and the sign on it): the game stops on the first
        // while nobody is changing. Played, the ring flashed through all three 20 times a second.
        ("ChangeRoom", Anims { joints: Some("Wait"), colors: Some("ChangeRoom"), textures: Some("ChangeRoom"), held: Some(0), ..Anims::DEFAULT }, [0.0, 0.0, 200.0], [0.0; 3], LightKind::Strong),
        ("ItemRoomDoor", Anims::DEFAULT, [0.0, 0.0, 200.0], [0.0; 3], LightKind::Strong),
        ("WorldMapAccessPanel", Anims { joints: none, colors: Some("Yellow"), ..Anims::DEFAULT }, [-3.0, 2116.0, 1595.0], [0.0; 3], LightKind::Strong),
        ("MarioFaceShipRudder", Anims::DEFAULT, [0.0, 2293.0, 1595.0], [0.0; 3], LightKind::Strong),
        ("MarioFaceShipChimney", Anims::DEFAULT, [-780.0, 1440.0, -910.0], [0.0; 3], LightKind::Strong),
        ("PoleTreeB", Anims::DEFAULT, [900.0, 1565.0, -700.0], [0.0; 3], LightKind::Strong),
        ("MarioFaceShipJet", Anims::DEFAULT, [1414.64, 547.74, -589.55], [-39.69, 0.01, 263.79], LightKind::Strong),
        ("MarioFaceShipJet", Anims::DEFAULT, [5.78, 787.28, -1385.69], [78.27, -178.61, 1.55], LightKind::Strong),
        ("MarioFaceShipJet", Anims::DEFAULT, [-1396.05, 539.52, -557.99], [-28.17, -11.94, 89.23], LightKind::Strong),
        ("StarListBoard", Anims::DEFAULT, [469.8, 2100.0, 1031.3], [180.0, -30.0, 180.0], LightKind::Strong),
        // Lubba as he waits in the game: mouth shut (`Close.bva`; `Open.bva` is for talking) and
        // eyes open (his own texture pattern; the model's eye material names the shut eye).
        (
            "Meister",
            Anims { joints: Some("MeisterAnim/Wait"), visibility: Some("MeisterAnim/Close"), patterns: Some("MeisterAnim/Meister"), ..Anims::DEFAULT },
            [-401.2, 2130.0, 1201.7],
            [0.0, 157.5, 0.0],
            LightKind::Strong,
        ),
        ("Tico", Anims { joints: Some("Wait"), colors: none, ..Anims::DEFAULT }, [-547.0, 2130.0, -51.0], [0.0, 124.0, 0.0], LightKind::Strong),
    ];
    for (name, anims, at, rotation, light) in parts {
        match reader.load_with(name, anims) {
            Ok(loaded) => pieces.push(piece(loaded, math::from_srt([1.0; 3], rotation.map(deg), at), light)),
            Err(e) if name == "MarioFaceShipPlanet" => return Err(e),
            Err(e) => eprintln!("[vr] {e}"),
        }
    }
    Ok(())
}

/// The animations a model is shown with. Each names a file in the model's archive without its
/// extension, or `"Archive/Name"` for one in another archive, or `""` for none; left out, the
/// one named like the model, or the archive's only one of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anims<'a> {
    joints: Option<&'a str>,
    textures: Option<&'a str>,
    colors: Option<&'a str>,
    visibility: Option<&'a str>,
    /// The material colour animation, by name only: none unless asked for.
    material_colors: Option<&'a str>,
    /// The texture pattern animation, by name only: none unless asked for.
    patterns: Option<&'a str>,
    /// The frame the texture, colour, material colour and texture pattern animations are
    /// stopped at, for the ones that are not motion but a list of looks of which the game shows
    /// one (a star bit's six colours, the dressing room's three). Played, they flash through
    /// every look.
    held: Option<u16>,
}

impl Anims<'_> {
    const DEFAULT: Anims<'static> = Anims { joints: None, textures: None, colors: None, visibility: Some(""), material_colors: Some(""), patterns: Some(""), held: None };
}

/// Reads models from `ObjectData`, each with its animations once.
struct Reader {
    objects: PathBuf,
    loaded: Vec<Loaded>,
    keys: Vec<String>,
}

impl Reader {
    fn archive(&self, name: &str) -> Result<Archive, String> {
        let path = sb4_look::gamefiles::replaced(self.objects.join(format!("{name}.arc")));
        let bytes = std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Archive::open(bytes).ok_or_else(|| format!("{name}.arc is not an archive"))
    }

    fn load(&mut self, name: &str) -> Result<usize, String> {
        self.load_with(name, Anims::DEFAULT)
    }

    /// The model named like its archive, with the animations `anims` picks.
    fn load_with(&mut self, name: &str, anims: Anims) -> Result<usize, String> {
        let key = format!("{name} {anims:?}");
        if let Some(i) = self.keys.iter().position(|k| *k == key) {
            return Ok(i);
        }
        let archive = self.archive(name)?;
        let file = archive
            .find_suffix(&format!("/{name}.bdl"))
            .or_else(|| archive.find_suffix(&format!("{name}.bdl")))
            .or_else(|| archive.find_suffix(&format!("{name}.bmd")))
            .ok_or_else(|| format!("{name}.arc holds no model {name}"))?;
        let model = Model::parse(archive.bytes(file).to_vec()).ok_or_else(|| format!("{name}'s model could not be read"))?;
        let joints = self.animation(&archive, name, anims.joints, "bck").and_then(|d| JointAnim::parse(&d));
        let textures = self.animation(&archive, name, anims.textures, "btk").and_then(|d| TexAnim::parse(&d)).map(|anim| {
            let materials = materials_of(&model, anim.entries.iter().map(|e| e.material.as_str()));
            (anim, materials)
        });
        let colors = self.animation(&archive, name, anims.colors, "brk").and_then(|d| ColorAnim::parse(&d)).map(|anim| {
            let materials = materials_of(&model, anim.entries.iter().map(|e| e.material.as_str()));
            (anim, materials)
        });
        let visibility = self.animation(&archive, name, anims.visibility, "bva").and_then(|d| ShapeVisibility::parse(&d));
        let material_colors = anims.material_colors.filter(|pick| !pick.is_empty()).and_then(|pick| {
            let anim = MaterialColorAnim::parse(&self.animation(&archive, name, Some(pick), "bpk")?)?;
            let materials = materials_of(&model, anim.entries.iter().map(|e| e.material.as_str()));
            Some((anim, materials))
        });
        let patterns = anims.patterns.filter(|pick| !pick.is_empty()).and_then(|pick| {
            let anim = TexPattern::parse(&self.animation(&archive, name, Some(pick), "btp")?)?;
            let materials = materials_of(&model, anim.entries.iter().map(|e| e.material.as_str()));
            Some((anim, materials))
        });
        self.loaded.push(Loaded { model, joints, textures, colors, material_colors, patterns, visibility, held: anims.held });
        self.keys.push(key);
        Ok(self.loaded.len() - 1)
    }

    /// One animation file's bytes, as [`Anims`] picks it.
    fn animation(&self, archive: &Archive, name: &str, pick: Option<&str>, ext: &str) -> Option<Vec<u8>> {
        let named = |archive: &Archive, file: &str| {
            archive.find_suffix(&format!("/{file}.{ext}")).or_else(|| archive.find_suffix(&format!("{file}.{ext}"))).map(|f| archive.bytes(f).to_vec())
        };
        match pick {
            Some("") => None,
            Some(pick) => match pick.split_once('/') {
                Some((other, file)) => named(&self.archive(other).ok()?, file),
                None => named(archive, pick),
            },
            None => named(archive, name).or_else(|| {
                let mut all = archive.with_extension(ext);
                let first = all.next();
                first.filter(|_| all.next().is_none()).map(|f| archive.bytes(f).to_vec())
            }),
        }
    }
}

/// The model's material named by each of `names`, if it has one.
fn materials_of<'a>(model: &Model, names: impl Iterator<Item = &'a str>) -> Vec<Option<u16>> {
    names.map(|n| model.material(n).map(|m| m as u16)).collect()
}

/// A world map's point.
struct Point {
    at: [f32; 3],
    /// Its route is drawn in the colour of one a hungry Luma made.
    color_change: bool,
}

/// A yes-or-no cell of the game's tables: "o" or "x".
fn yes(table: &Table, row: usize, column: &str) -> bool {
    table.text(row, column) == Some("o")
}

/// A world map's points that are in use: index to point.
fn map_points(map: &Archive) -> HashMap<u32, Point> {
    let Some(table) = map.find_suffix("pointpos.bcsv").and_then(|f| Table::decode(map.bytes(f))) else {
        return Default::default();
    };
    (0..table.len())
        .filter(|&row| table.text(row, "Valid") != Some("x"))
        .filter_map(|row| {
            let index = table.int(row, "Index")? as u32;
            let at = [number(&table, row, "PointPosX")?, number(&table, row, "PointPosY")?, number(&table, row, "PointPosZ")?];
            Some((index, Point { at, color_change: yes(&table, row, "ColorChange") }))
        })
        .collect()
}

/// A route between two of a world map's points.
struct Link {
    a: u32,
    b: u32,
    color_change: bool,
}

fn map_links(map: &Archive) -> Vec<Link> {
    let Some(table) = map.find_suffix("pointlink.bcsv").and_then(|f| Table::decode(map.bytes(f))) else {
        return Vec::new();
    };
    (0..table.len())
        .filter_map(|row| {
            Some(Link {
                a: table.int(row, "PointIndexA")? as u32,
                b: table.int(row, "PointIndexB")? as u32,
                color_change: yes(&table, row, "IsColorChange"),
            })
        })
        .collect()
}

/// What stands on a world map's points: (kind, point).
fn map_parts(map: &Archive) -> Vec<(String, u32)> {
    let Some(table) = map.find_suffix("pointparts.bcsv").and_then(|f| Table::decode(map.bytes(f))) else {
        return Vec::new();
    };
    (0..table.len()).filter_map(|row| Some((table.text(row, "PartsTypeName")?.to_string(), table.int(row, "PointIndex")? as u32))).collect()
}

/// A world map's galaxies' miniatures: archive name, place and scale.
fn miniatures(map: &Archive, points: &HashMap<u32, Point>) -> Vec<(String, [f32; 3], f32)> {
    let Some(table) = map.find_suffix("galaxy.bcsv").and_then(|f| Table::decode(map.bytes(f))) else {
        return Vec::new();
    };
    (0..table.len())
        .filter_map(|row| {
            let name = table.text(row, "MiniatureName")?.to_string();
            let point = points.get(&(table.int(row, "PointPosIndex")? as u32))?.at;
            let offset = ["PosOffsetX", "PosOffsetY", "PosOffsetZ"].map(|c| number(&table, row, c));
            let offset = match offset {
                [Some(x), Some(y), Some(z)] => [x, y, z],
                _ => [0.0, MINIATURE_LIFT, 0.0],
            };
            let scale = number(&table, row, "ScaleMin").unwrap_or(1.0);
            Some((name, [point[0] + offset[0], point[1] + offset[1], point[2] + offset[2]], scale))
        })
        .collect()
}

fn number(table: &Table, row: usize, column: &str) -> Option<f32> {
    match table.value(row, column)? {
        Value::Float(v) => Some(*v),
        Value::Int(v) => Some(*v as f32),
        Value::Text(_) => None,
    }
}

/// The places of the game's lights that go with the camera, of every set in its light data:
/// the game gives those to the graphics chip as they are written there, in the camera's space
/// (so that what is seen is lit from where it is seen), and the others by where the camera
/// sees them. None where the light data cannot be read.
pub(crate) fn lights_with_camera(files: &Path) -> sb4_gx::hash::FastSet<[u32; 3]> {
    let mut with = sb4_gx::hash::FastSet::default();
    // (A mod's own light data, where one is on, as the game reads it.)
    let open = |path: PathBuf| std::fs::read(sb4_look::gamefiles::replaced(path)).ok().and_then(Archive::open);
    let Some(data) = open(files.join("LightData/LightData.arc")).and_then(|arc| Table::decode(arc.bytes(arc.find_suffix("lightdata.bcsv")?))) else {
        return with;
    };
    for row in 0..data.len() {
        for kind in ["Player", "Strong", "Weak", "Planet"] {
            for i in 0..2 {
                if data.int(row, &format!("{kind}Light{i}FollowCamera")).unwrap_or(0) == 0 {
                    continue;
                }
                if let [Some(x), Some(y), Some(z)] = ["X", "Y", "Z"].map(|c| number(&data, row, &format!("{kind}Light{i}Pos{c}"))) {
                    with.insert([x.to_bits(), y.to_bits(), z.to_bits()]);
                }
            }
        }
    }
    with
}

/// A stage's light sets: the light data's row for the area light the stage names.
fn read_lights(files: &Path, stage: &str) -> Lights {
    let open = |path: PathBuf| std::fs::read(sb4_look::gamefiles::replaced(path)).ok().and_then(Archive::open);
    let Some(name) = open(files.join(format!("StageData/{stage}/{stage}Light.arc"))).and_then(|arc| {
        let table = Table::decode(arc.bytes(arc.find_suffix("light.bcsv")?))?;
        Some(table.text_bytes(0, "AreaLightName")?.to_vec())
    }) else {
        eprintln!("[vr] {stage} names no light");
        return Lights::default();
    };
    let Some(data) = open(files.join("LightData/LightData.arc")).and_then(|arc| Table::decode(arc.bytes(arc.find_suffix("lightdata.bcsv")?))) else {
        eprintln!("[vr] the light data could not be read");
        return Lights::default();
    };
    let Some(row) = (0..data.len()).find(|&row| data.text_bytes(row, "AreaLightName") == Some(&name[..])) else {
        eprintln!("[vr] {stage}'s light is not in the light data");
        return Lights::default();
    };
    let byte = |column: String| data.int(row, &column).map(|v| v.clamp(0, 255) as u8);
    let set = |kind: &str| -> Option<Lighting> {
        let light = |i: u32| -> Option<Light> {
            let color = ["R", "G", "B", "A"].map(|c| byte(format!("{kind}Light{i}Color{c}")));
            let position = ["X", "Y", "Z"].map(|c| number(&data, row, &format!("{kind}Light{i}Pos{c}")));
            Some(Light {
                color: [color[0]?, color[1]?, color[2]?, color[3]?],
                position: [position[0]?, position[1]?, position[2]?],
                follows_eye: data.int(row, &format!("{kind}Light{i}FollowCamera")).unwrap_or(0) != 0,
            })
        };
        let ambient = ["R", "G", "B", "A"].map(|c| byte(format!("{kind}Ambient{c}")));
        Some(Lighting {
            lights: [light(0)?, light(1)?],
            alpha2: byte(format!("{kind}Alpha2"))?,
            ambient: [ambient[0]?, ambient[1]?, ambient[2]?, ambient[3]?],
        })
    };
    Lights { planet: set("Planet"), strong: set("Strong"), player: set("Player") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_chosen_is_waited_for_and_one_that_cannot_be_had_is_not() {
        let (grass, ship) = (VrTheme::World1, VrTheme::Starship);
        // The first room: not until it is read; then it is.
        assert!(!settled(None, ship, true, false));
        assert!(settled(Some(ship), ship, false, false));
        // Another one chosen: the one before is still shown, and is not what is waited for,
        // neither while the new one is read nor in the moment before its reading starts.
        assert!(!settled(Some(ship), grass, true, false));
        assert!(!settled(Some(ship), grass, false, false));
        assert!(settled(Some(grass), grass, false, false));
        // Flicking on while one is read: the one stopped at is read next.
        assert!(!settled(Some(grass), grass, true, false));
        // What could not be read or placed is not waited for, with a room before or none.
        assert!(settled(Some(ship), grass, false, true));
        assert!(settled(None, ship, false, true));
    }

    /// The game's files, where `sb4` extracts them in a checkout; the tests that need them
    /// pass without looking when they are not there.
    fn game_files() -> Option<PathBuf> {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extracted/DATA/files");
        files.join("ObjectData/WorldMap01Sky.arc").exists().then_some(files)
    }

    fn straight_ahead() -> sb4_xr::View {
        let half = 50f32.to_radians();
        sb4_xr::View {
            pose: sb4_xr::Posef::IDENTITY,
            fov: sb4_xr::Fovf { angle_left: -half, angle_right: half, angle_up: half, angle_down: -half },
        }
    }

    #[test]
    fn every_theme_is_read_and_drawn_from_the_games_files() {
        let Some(files) = game_files() else { return };
        for theme in VrTheme::ALL {
            let scene = read_scene(&files, theme).unwrap_or_else(|e| panic!("{}: {e}", theme.label()));
            let skies = scene.pieces.iter().filter(|p| p.sky).count();
            assert!(skies >= 1, "{}: no sky", theme.label());
            assert!(scene.pieces.len() > skies, "{}: nothing but sky", theme.label());
            // Every theme is lit with its stage's own light sets.
            for (kind, set) in [("planet", &scene.lights.planet), ("strong", &scene.lights.strong), ("player", &scene.lights.player)] {
                assert!(set.is_some(), "{}: no {kind} light", theme.label());
            }
            if theme.world().is_some() {
                // The seven galaxies' miniatures (some share one), the routes and their points.
                assert!(scene.pieces.len() - skies >= 8, "{}: {} pieces", theme.label(), scene.pieces.len());
                let routes = scene.pieces.iter().filter(|p| scene.loaded[p.loaded].model.material("OpenMat_v").is_some()).count();
                assert!(routes > 4, "{}: {routes} route pieces", theme.label());
            }

            let mut room = Room::new(files.clone(), theme, None, None);
            let started = Instant::now();
            while room.placed.is_none() {
                assert!(started.elapsed().as_secs() < 30, "{}: not read in time", theme.label());
                room.take_loaded();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            for _ in 0..2 {
                let frame = room.frame(&straight_ahead(), (1024, 1024), Instant::now()).expect("a frame");
                assert!(frame.number & ROOM_IDS != 0);
                let draws: Vec<_> = frame
                    .commands
                    .iter()
                    .filter_map(|c| match c {
                        Command::Draw(d) => Some(d),
                        _ => None,
                    })
                    .collect();
                assert!(draws.len() > 10, "{}: {} draws", theme.label(), draws.len());
                assert!(frame.commands.iter().any(|c| matches!(c, Command::Present { .. })), "{}: never shown", theme.label());
                assert!(draws.iter().flat_map(|d| d.textures.iter()).all(|t| t.id == 0 || t.id & ROOM_IDS != 0));
                assert!(frame.uploads.iter().all(|u| u.id & ROOM_IDS != 0));
            }
        }
    }

    /// Development aid: lists what a theme's sky and large models are made of, shape by shape, with
    /// where each lies as seen from the seat (degrees to the right of straight ahead, degrees up,
    /// distance in game units). `SB4_ROOM_LIST=<theme>` picks the theme:
    /// `cargo test -p sb4-render lists_a_themes_shapes -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints a listing; needs SB4_ROOM_LIST"]
    fn lists_a_themes_shapes() {
        let Some(files) = game_files() else { return };
        let theme = VrTheme::from(std::env::var("SB4_ROOM_LIST").unwrap_or_default());
        let scene = read_scene(&files, theme).unwrap();
        println!("{}: seat {:?}, {} pieces", theme.label(), scene.seat, scene.pieces.len());
        let mut listed = Vec::new();
        for piece in &scene.pieces {
            let model = &scene.loaded[piece.loaded].model;
            // Skies and anything large; each model once, however often it is placed.
            let large = model.shapes.iter().any(|s| (0..3).any(|k| s.bounds[1][k] - s.bounds[0][k] > 20_000.0));
            if !(piece.sky || large) || listed.contains(&(piece.loaded, piece.world)) {
                continue;
            }
            listed.push((piece.loaded, piece.world));
            let draws = model.draw_matrix_values(&model.world_matrices(&model.rest_pose()));
            println!("piece (sky {}, light {:?}), {} shapes, {} textures", piece.sky, piece.light, model.shapes.len(), model.textures.len());
            for &(s, m) in &model.draws {
                let (shape, material) = (&model.shapes[s as usize], &model.materials[m as usize]);
                let joint = shape.packets.first().and_then(|p| p.slots.first().copied().flatten()).and_then(|d| draws.get(d as usize).copied()).unwrap_or(math::IDENTITY);
                let to_room = math::mul(&piece.world, &joint);
                let (mut az, mut el, mut dist) = ([f32::MAX, f32::MIN], [f32::MAX, f32::MIN], [f32::MAX, f32::MIN]);
                for corner in 0..8 {
                    let p = [0, 1, 2].map(|k| shape.bounds[(corner >> k) & 1][k]);
                    let mut at = math::transform(&to_room, p);
                    if !piece.sky {
                        at = [at[0] - scene.seat[0], at[1] - scene.seat[1], at[2] - scene.seat[2]];
                    }
                    let flat = (at[0] * at[0] + at[2] * at[2]).sqrt();
                    // Ahead is the seat's -Z turned by its yaw; right is its +X.
                    let (sin, cos) = scene.yaw.sin_cos();
                    let (ahead, across) = (-at[0] * sin - at[2] * cos, at[0] * cos - at[2] * sin);
                    let (a, e, d) = (across.atan2(ahead).to_degrees(), at[1].atan2(flat).to_degrees(), (flat * flat + at[1] * at[1]).sqrt());
                    az = [az[0].min(a), az[1].max(a)];
                    el = [el[0].min(e), el[1].max(e)];
                    dist = [dist[0].min(d), dist[1].max(d)];
                }
                let textures: Vec<&str> = material.textures.iter().flatten().filter_map(|&t| model.textures.get(t as usize)).map(|t| t.name.as_str()).collect();
                println!(
                    "  shape {s:3} {:<22} {} {:?} right {:5.0}..{:<5.0} up {:4.0}..{:<4.0} dist {:8.0}..{:<8.0} tex {:?}",
                    material.name,
                    if material.translucent { "blend " } else { "opaque" },
                    shape.kind,
                    az[0], az[1], el[0], el[1], dist[0], dist[1],
                    textures
                );
            }
        }
    }

    /// The box a placed model fills in the room, at rest.
    fn bounds_in_room(scene: &Scene, piece: &Piece) -> ([f32; 3], [f32; 3]) {
        let model = &scene.loaded[piece.loaded].model;
        let draws = model.draw_matrix_values(&model.world_matrices(&model.rest_pose()));
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for shape in &model.shapes {
            let joint = shape.packets.first().and_then(|p| p.slots.first().copied().flatten()).and_then(|d| draws.get(d as usize).copied()).unwrap_or(math::IDENTITY);
            let to_room = math::mul(&piece.world, &joint);
            for corner in 0..8 {
                let at = math::transform(&to_room, [0, 1, 2].map(|k| shape.bounds[(corner >> k) & 1][k]));
                for k in 0..3 {
                    low[k] = low[k].min(at[k]);
                    high[k] = high[k].max(at[k]);
                }
            }
        }
        (low, high)
    }

    #[test]
    fn the_starships_seat_is_on_its_deck_with_its_crew_to_both_sides() {
        let Some(files) = game_files() else { return };
        let scene = read_scene(&files, VrTheme::Starship).unwrap();
        assert_eq!(scene.seat[1], SHIP_DECK + 160.0, "standing on the main deck");
        let vr = sb4_settings::VrSettings::default();
        let (half_wide, half_high) = ((vr.screen_width / 2.0).atan2(vr.screen_distance), (vr.screen_height() / 2.0).atan2(vr.screen_distance));
        let (sin, cos) = scene.yaw.sin_cos();
        let (mut left, mut right) = (0, 0);
        // Everything but the hull and its core, which the seat stands on.
        for piece in scene.pieces.iter().filter(|p| !p.sky && p.on.is_none()).skip(2) {
            let (low, high) = bounds_in_room(&scene, piece);
            let half = [0, 1, 2].map(|k| (high[k] - low[k]) / 2.0);
            let to = [0, 1, 2].map(|k| (low[k] + high[k]) / 2.0 - scene.seat[k]);
            // Two and a half metres clear of each thing's box.
            let clear = (0..3).map(|k| (to[k].abs() - half[k]).max(0.0).powi(2)).sum::<f32>().sqrt();
            assert!(clear >= 2.5 * scene.scale, "the seat is {:.1} m from something {to:?} off", clear / scene.scale);
            // What stands on the deck near enough to be company: Lubba, the helm, the board,
            // the Luma.
            let far = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
            if high[1] < SHIP_DECK || far > 12.0 * scene.scale {
                continue;
            }
            let (ahead, across) = (-to[0] * sin - to[2] * cos, to[0] * cos - to[2] * sin);
            let (az, el) = (across.atan2(ahead), to[1].atan2((ahead * ahead + across * across).sqrt()));
            assert!(az.abs() > half_wide || el.abs() > half_high, "something on deck is behind the screen ({:.0} degrees right)", az.to_degrees());
            if az.abs().to_degrees() <= 110.0 {
                if az < 0.0 { left += 1 } else { right += 1 }
            }
        }
        assert!(left >= 2 && right >= 1, "{left} to the left of the screen (Lubba, the helm) and {right} to the right (the Luma)");
    }

    #[test]
    fn every_seat_has_the_galaxies_round_the_screen_and_none_behind_it() {
        let Some(files) = game_files() else { return };
        // The screen as a new settings file has it, seen from the seat: half its width and
        // height as angles.
        let vr = sb4_settings::VrSettings::default();
        let (half_wide, half_high) = ((vr.screen_width / 2.0).atan2(vr.screen_distance), (vr.screen_height() / 2.0).atan2(vr.screen_distance));
        for theme in VrTheme::ALL.into_iter().filter(|t| t.world().is_some()) {
            let scene = read_scene(&files, theme).unwrap();
            let (sin, cos) = scene.yaw.sin_cos();
            let (mut left, mut right) = (0, 0);
            for piece in scene.pieces.iter().filter(|p| !p.sky && p.on.is_none()) {
                let (low, high) = bounds_in_room(&scene, piece);
                let half = [0, 1, 2].map(|k| (high[k] - low[k]) / 2.0);
                let to = [0, 1, 2].map(|k| (low[k] + high[k]) / 2.0 - scene.seat[k]);
                let far = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
                // Nothing within three metres of the seat, the routes below it included.
                let reach = (half[0] * half[0] + half[2] * half[2]).sqrt().max(half[1]);
                let inside = (0..3).all(|k| to[k].abs() < half[k] + 3.0 * scene.scale);
                assert!(!inside, "{}: the seat is in or against something {far:.0} units off", theme.label());
                // The routes and their points lie flat below; the galaxies and what stands on
                // the points do not.
                if half[1] < 200.0 || reach < 1_000.0 {
                    continue;
                }
                // Ahead is the seat's -Z turned by its yaw; right is its +X.
                let (ahead, across) = (-to[0] * sin - to[2] * cos, to[0] * cos - to[2] * sin);
                let (az, el) = (across.atan2(ahead), to[1].atan2((ahead * ahead + across * across).sqrt()));
                assert!(
                    az.abs() > half_wide || el.abs() > half_high,
                    "{}: a galaxy's middle is behind the screen ({:.0} degrees right, {:.0} up)",
                    theme.label(),
                    az.to_degrees(),
                    el.to_degrees()
                );
                // Counted: in easy view to a side, and at least eight degrees across.
                if az.abs().to_degrees() <= 110.0 && (reach / far).atan().to_degrees() >= 4.0 {
                    if az < 0.0 { left += 1 } else { right += 1 }
                }
            }
            // Some to both sides (the first world's seat has Starship Mario's marker alone to its
            // left, large).
            assert!(left >= 1 && right >= 1 && left + right >= 4, "{}: {left} galaxies in view to the left of the screen and {right} to the right", theme.label());
        }
    }

    /// Development aid: every theme's seat and where each thing in the room is (its middle
    /// and how far it reaches from it, in game units), one line each, for working out where
    /// the seat should be:
    /// `cargo test -p sb4-render lists_every_rooms_pieces -- --ignored --nocapture`
    #[test]
    #[ignore = "prints a listing"]
    fn lists_every_rooms_pieces() {
        let Some(files) = game_files() else { return };
        for theme in VrTheme::ALL {
            let scene = read_scene(&files, theme).unwrap();
            println!("ROOM {} seat {:?} yaw {} scale {}", theme.name(), scene.seat, scene.yaw, scene.scale);
            for piece in scene.pieces.iter().filter(|p| !p.sky && p.on.is_none()) {
                let (low, high) = bounds_in_room(&scene, piece);
                let middle = [0, 1, 2].map(|k| (low[k] + high[k]) / 2.0);
                let reach = (0..3).map(|k| (high[k] - low[k]) / 2.0).fold(0.0f32, f32::max);
                println!("PIECE {} {} {:.0} {:.0} {:.0} {:.0} {:.0} {:.0} {:.0}", theme.name(), piece.loaded, middle[0], middle[1], middle[2], reach, (high[0] - low[0]) / 2.0, (high[1] - low[1]) / 2.0, (high[2] - low[2]) / 2.0);
            }
        }
    }

    fn upload(width: u32, height: u32, levels: u32, rgba: Vec<u8>) -> sb4_gx::frame::TextureUpload {
        sb4_gx::frame::TextureUpload { id: 7, width, height, levels, painted_mips: Default::default(), rgba, hd: None, content: None }
    }

    #[test]
    fn a_rooms_picture_is_copied_out_unfiltered_and_not_black() {
        // The room's stream starts from zeroed registers: the picture sets the copy filter the
        // game's start-up would, or its copy to the display has no weight on any line.
        let eye = feed::Eye { view: math::IDENTITY, projection: feed::perspective(-0.5, 0.5, 0.5, -0.5, 1.0, 100.0), width: 640, height: 480 };
        let commands = Picture::begin(eye, LIGHT).finish();
        let mut stream = CommandStream::new();
        let (tx, frames) = channel();
        stream.set_sink(Box::new(move |frame| {
            let _ = tx.send(frame);
        }));
        stream.write(&commands.bytes, Mem::new(), &mut Vec::new());
        let frame = frames.try_recv().expect("a frame");
        let shown: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|c| match c {
                Command::Present { filter, gamma, .. } => Some((*filter, *gamma)),
                _ => None,
            })
            .collect();
        assert_eq!(shown.len(), 1, "one copy to the display");
        assert_eq!(shown[0].0.weights, [0, 64, 0], "all of each line's weight on the line itself");
        assert_eq!(shown[0].1, 1.0, "no gamma");
        assert_eq!(sb4_gx::frame::CopyFilter::from_registers(feed::COPY_FILTER_OFF[0], feed::COPY_FILTER_OFF[1], 0).weights, [0, 64, 0]);
    }

    #[test]
    fn small_levels_go_down_to_one_texel() {
        // 4x2: one opaque red texel, the rest see-through black. Cover-weighted, the red stays red.
        let mut texels = vec![0u8; 4 * 2 * 4];
        texels[..4].copy_from_slice(&[200, 0, 0, 255]);
        let mut up = upload(4, 2, 1, texels.clone());
        add_small_levels(&mut up);
        assert_eq!(up.levels, 3, "4x2, 2x1, 1x1");
        assert_eq!(up.rgba.len(), (8 + 2 + 1) * 4);
        assert_eq!(up.rgba[..32], texels[..], "the largest level is untouched");
        assert_eq!(up.rgba[32..40], [200, 0, 0, 64, 0, 0, 0, 0]);
        assert_eq!(up.rgba[40..44], [200, 0, 0, 32]);
        // An intensity texture (one value for colour and alpha): a plain mean, so it fades.
        let mut star = vec![0u8; 2 * 2 * 4];
        star[..4].fill(255);
        let mut up = upload(2, 2, 1, star);
        add_small_levels(&mut up);
        assert_eq!((up.levels, &up.rgba[16..]), (2, &[64u8, 64, 64, 64][..]));
        // Levels the texture has are kept; only the missing ones are added.
        let mut up = upload(4, 4, 2, [vec![10u8; 4 * 4 * 4], vec![90u8; 2 * 2 * 4]].concat());
        add_small_levels(&mut up);
        assert_eq!(up.levels, 3);
        assert_eq!(up.rgba[64..80], [90u8; 16]);
        assert_eq!(up.rgba[80..], [90u8; 4]);
        // One texel already, or bytes that do not match the size: left alone.
        let mut up = upload(1, 1, 1, vec![1, 2, 3, 4]);
        add_small_levels(&mut up);
        assert_eq!((up.levels, up.rgba.len()), (1, 4));
        let mut up = upload(4, 4, 1, vec![0; 12]);
        add_small_levels(&mut up);
        assert_eq!((up.levels, up.rgba.len()), (1, 12));
    }

    #[test]
    fn a_rooms_draws_blend_between_every_level_unless_point_sampled_or_painted() {
        use sb4_gx::frame::sampler;
        // Repeat and mirror, linear both ways, no mips, a bias, the game's one level.
        let word = 1 | 2 << 2 | 1 << 4 | 1 << 7 | 0x12 << 8;
        let all = small_levels_sampler(word);
        assert_eq!((sampler::wrap_s(all), sampler::wrap_t(all), sampler::mag_linear(all), sampler::min_linear(all)), (1, 2, true, true));
        assert_eq!((sampler::mip_mode(all), sampler::min_lod(all), sampler::max_lod(all)), (2, 0.0, 10.0));
        assert_eq!(sampler::lod_bias(all), sampler::lod_bias(word));
        // A texture the game stops at level 2 of, from level 1: the whole range now.
        let limited = word | 1 << 5 | 0x20 << 16 | 0x10 << 24;
        assert_eq!(small_levels_sampler(limited), all);
        // Point-sampled: as the game has it.
        let point = word & !(1 << 7);
        assert_eq!(small_levels_sampler(point), point);

        // In a frame: uploads get their levels and draws their sampler, but a texture with
        // painted levels keeps both, also in later frames, until it is let go.
        let mut painted = HashSet::new();
        let mut frame = Frame::default();
        let mut faded = upload(2, 2, 1, vec![9; 16]);
        faded.id = 8;
        faded.painted_mips.alpha = true;
        frame.uploads = vec![upload(2, 2, 1, vec![9; 16]), faded];
        with_small_levels(&mut frame, &mut painted);
        assert_eq!((frame.uploads[0].levels, frame.uploads[1].levels), (2, 1));
        assert!(painted.contains(&8) && !painted.contains(&7));
        let mut later = Frame::default();
        later.evictions = vec![8];
        with_small_levels(&mut later, &mut painted);
        assert!(painted.is_empty());
    }

    #[test]
    fn a_world_room_has_the_worlds_scenery_once_and_all_round() {
        let Some(files) = game_files() else { return };
        for world in 1..=7u8 {
            let mut reader = Reader { objects: files.join("ObjectData"), loaded: Vec::new(), keys: Vec::new() };
            let mut pieces = Vec::new();
            read_world(&mut reader, &mut pieces, world).unwrap();
            let name = |p: &Piece| reader.keys[p.loaded].split(' ').next().unwrap().to_string();
            // One piece of scenery, the one made to surround the viewer, and it follows the eye.
            let skies: Vec<String> = pieces.iter().filter(|p| p.sky).map(name).collect();
            assert_eq!(skies, [format!("WorldMap{world:02}Sky")], "world {world}");
            // The map screen's stage set is not drawn with it: everything would be there twice.
            for set in [format!("WorldMap{world:02}Model"), "VR_GrandGalaxy".to_string()] {
                assert!(pieces.iter().all(|p| name(p) != set), "world {world} draws {set} too");
            }
            // It goes all the way round: some shape reaches behind the seat on both sides.
            let model = &reader.loaded[pieces.iter().find(|p| p.sky).unwrap().loaded].model;
            let draws = model.draw_matrix_values(&model.world_matrices(&model.rest_pose()));
            let behind = |side: f32| {
                model.shapes.iter().any(|shape| {
                    let joint = shape.packets.first().and_then(|p| p.slots.first().copied().flatten()).and_then(|d| draws.get(d as usize).copied()).unwrap_or(math::IDENTITY);
                    (0..8).any(|corner| {
                        let at = math::transform(&joint, [0, 1, 2].map(|k| shape.bounds[(corner >> k) & 1][k]));
                        at[2] > 10_000.0 && at[0] * side > 10_000.0
                    })
                })
            };
            assert!(behind(1.0) && behind(-1.0), "world {world}'s scenery does not reach behind the seat");
        }
    }

    /// A theme's scene with its models at the addresses a room would give them.
    fn placed(files: &Path, theme: VrTheme) -> Placed {
        let scene = read_scene(files, theme).unwrap_or_else(|e| panic!("{}: {e}", theme.label()));
        let mut next = HALVES[0];
        let bases = scene
            .loaded
            .iter()
            .map(|loaded| {
                let base = next;
                next = (next + loaded.model.bytes.len() as u32).next_multiple_of(32);
                base
            })
            .collect();
        let normals = vec![None; scene.loaded.len()];
        Placed { scene, bases, normals }
    }

    /// The pieces of a world map, or of Starship Mario (world 0), as read from the game's files.
    fn pieces_of(files: &Path, world: u8) -> (Reader, Vec<Piece>) {
        let mut reader = Reader { objects: files.join("ObjectData"), loaded: Vec::new(), keys: Vec::new() };
        let mut pieces = Vec::new();
        match world {
            0 => read_ship(&mut reader, &mut pieces).unwrap(),
            _ => drop(read_world(&mut reader, &mut pieces, world).unwrap()),
        }
        (reader, pieces)
    }

    #[test]
    fn a_hungry_luma_holds_a_star_bit_on_each_stick() {
        let Some(files) = game_files() else { return };
        for world in 1..=7u8 {
            let (reader, pieces) = pieces_of(&files, world);
            let name = |p: &Piece| reader.keys[p.loaded].split(' ').next().unwrap().to_string();
            let lumas: Vec<usize> = (0..pieces.len()).filter(|&i| name(&pieces[i]) == "MiniTicoMaster").collect();
            assert!(!lumas.is_empty(), "world {world} has no hungry Luma");
            for &luma in &lumas {
                let model = &reader.loaded[pieces[luma].loaded].model;
                let bits: Vec<&Piece> = pieces.iter().filter(|p| p.on.is_some_and(|(carrier, _)| carrier == luma)).collect();
                // The game's star bit model, one on each of the joints the Luma has for them.
                let mut joints: Vec<&str> = bits.iter().map(|p| model.joints[p.on.unwrap().1 as usize].name.as_str()).collect();
                joints.sort();
                assert_eq!(joints, ["StarPieceL", "StarPieceR"], "world {world}");
                assert!(bits.iter().all(|p| name(p) == "StarPiece"));
                // Each in one of the star bit's own colours, held, and the two not alike.
                let colors: Vec<[u8; 4]> = bits
                    .iter()
                    .map(|p| {
                        let loaded = &reader.loaded[p.loaded];
                        let (anim, materials) = loaded.material_colors.as_ref().expect("StarPieceCC.bpk");
                        assert!(materials.iter().all(Option::is_some), "the colour's material is not the star bit's");
                        anim.at(f64::from(loaded.held.expect("a held colour"))).next().unwrap().1
                    })
                    .collect();
                assert_ne!(colors[0], colors[1]);
                assert!(colors.iter().all(|c| c[3] == 255 && c[..3].iter().any(|&v| v > 100)), "{colors:?}");
            }
        }
    }

    #[test]
    fn a_carried_piece_goes_where_its_joint_is_now() {
        let Some(files) = game_files() else { return };
        let placed = placed(&files, VrTheme::World2);
        let scene = &placed.scene;
        let (bit, (luma, joint)) = scene.pieces.iter().enumerate().find_map(|(i, p)| Some((i, p.on?))).expect("a star bit");
        let list = |frame: f64| {
            // The star bit's first matrix as the picture loads it: the last position matrix
            // written before its display list is called.
            let commands = picture(Some(&placed), &straight_ahead(), (1024, 1024), frame).bytes;
            let shape = placed.bases[scene.pieces[bit].loaded] + scene.loaded[scene.pieces[bit].loaded].model.shapes[0].packets[0].list.start as u32;
            let (mut at, mut matrix, mut found) = (0, [0f32; 12], None);
            while at < commands.len() {
                match commands[at] {
                    0x61 => at += 5,
                    0x08 => at += 6,
                    0x10 => {
                        let count = u16::from_be_bytes([commands[at + 1], commands[at + 2]]) as usize + 1;
                        if u16::from_be_bytes([commands[at + 3], commands[at + 4]]) == 0 && count == 12 {
                            for (k, v) in matrix.iter_mut().enumerate() {
                                *v = f32::from_be_bytes(commands[at + 5 + 4 * k..at + 9 + 4 * k].try_into().unwrap());
                            }
                        }
                        at += 5 + 4 * count;
                    }
                    0x40 => {
                        if u32::from_be_bytes(commands[at + 1..at + 5].try_into().unwrap()) & 0x7FFF_FFFF == shape {
                            found.get_or_insert(matrix);
                        }
                        at += 9;
                    }
                    other => panic!("unexpected command {other:#x}"),
                }
            }
            found.expect("the star bit is drawn")
        };
        // Where the Luma's joint is, by its animation, in the eye's space.
        let expected = |frame: f64| {
            let carrier = &scene.loaded[scene.pieces[luma].loaded];
            let joints = carrier.model.world_matrices(&pose_of(carrier, frame));
            let eye = math::inverse(&eye_in_room(scene, &straight_ahead(), None)).unwrap();
            math::mul(&eye, &math::mul(&scene.pieces[luma].world, &joints[joint as usize]))
        };
        for frame in [0.0, 20.0, 42.0] {
            let (got, want) = (list(frame), expected(frame));
            for (k, v) in want.iter().flatten().enumerate() {
                assert!((got[k] - v).abs() <= 1e-2 * v.abs().max(1.0), "frame {frame}, entry {k}: {} for {v}", got[k]);
            }
        }
        // And the Luma waves its sticks: the joint moves between those moments.
        assert!((0..12).any(|k| (list(0.0)[k] - list(42.0)[k]).abs() > 1.0));
    }

    #[test]
    fn the_dressing_rooms_looks_are_held_not_played() {
        let Some(files) = game_files() else { return };
        let (reader, pieces) = pieces_of(&files, 0);
        let room = pieces.iter().find(|p| reader.keys[p.loaded].starts_with("ChangeRoom ")).expect("the dressing room");
        let loaded = &reader.loaded[room.loaded];
        // Its colour animation is three looks a frame apart (stone, red, green), not motion.
        let (colors, _) = loaded.colors.as_ref().expect("ChangeRoom.brk");
        assert!(colors.duration <= 3.0);
        let look = |frame: f64| colors.at(frame).next().unwrap().2;
        assert_ne!(look(0.0), look(1.0));
        assert_ne!(look(1.0), look(2.0));
        // So the room shows the first, at every moment.
        assert_eq!(loaded.held, Some(0));
        let placed = placed(&files, VrTheme::Starship);
        let ring_writes = |frame: f64| {
            let commands = picture(Some(&placed), &straight_ahead(), (1024, 1024), frame).bytes;
            let [r, g, b, a] = look(0.0);
            // The first look's colour as the picture writes it to TEV register C0.
            let field = |v: i16| v as u32 & 0x7FF;
            let words = [0xE2u32 << 24 | field(r) | field(a) << 12, 0xE3 << 24 | field(b) | field(g) << 12];
            let wanted: Vec<u8> = words.iter().flat_map(|w| [&[0x61u8][..], &w.to_be_bytes()].concat()).collect();
            commands.windows(wanted.len()).filter(|w| *w == &wanted[..]).count()
        };
        assert!(ring_writes(0.0) > 0);
        assert_eq!(ring_writes(1.0), ring_writes(0.0));
        assert_eq!(ring_writes(2.0), ring_writes(0.0));
        assert_eq!(ring_writes(1234.5), ring_writes(0.0));
    }

    #[test]
    fn lubba_waits_with_his_mouth_shut_and_his_eyes_open() {
        let Some(files) = game_files() else { return };
        let (reader, pieces) = pieces_of(&files, 0);
        let lubba = &reader.loaded[pieces.iter().find(|p| reader.keys[p.loaded].starts_with("Meister ")).expect("Lubba").loaded];
        let model = &lubba.model;
        // The mouth's inside is hidden.
        let hidden: Vec<u16> = lubba.visibility.as_ref().expect("Close.bva").hidden(0.0).collect();
        let mouth = model.material("MeisterMouth_v").unwrap() as u16;
        assert!(model.draws.iter().filter(|d| d.1 == mouth).all(|d| hidden.contains(&d.0)));
        // The eye shows the open eye's texture, not the one its material names.
        let (pattern, materials) = lubba.patterns.as_ref().expect("Meister.btp");
        let eye = model.material("MeisterEye_v").unwrap();
        assert_eq!(materials, &[Some(eye as u16)]);
        let shown = pattern.at(0.0).next().unwrap();
        assert_eq!((shown.1, model.textures[shown.2 as usize].name.as_str()), (0, "MeisterEye.0"));
        let own = model.materials[eye].textures[0].expect("the eye's own texture");
        assert_ne!(own, shown.2);
        // A pattern changes which texels are read, not how: the two are of one kind and size.
        let kind = |t: u16| {
            let t = &model.textures[t as usize];
            (t.format, t.width, t.height, t.levels, t.wrap_s, t.wrap_t, t.palette.is_some())
        };
        assert_eq!(kind(own), kind(shown.2));
    }

    #[test]
    fn skinned_models_get_their_normals_posed_in_the_rooms_memory() {
        let Some(files) = game_files() else { return };
        let mut room = Room::new(files, VrTheme::Starship, None, None);
        let started = Instant::now();
        while room.placed.is_none() {
            assert!(started.elapsed().as_secs() < 30, "not read in time");
            room.take_loaded();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let placed = room.placed.as_ref().unwrap();
        let (l, lubba) = placed.scene.loaded.iter().enumerate().find(|(_, l)| l.model.material("MeisterBody_v").is_some()).expect("Lubba");
        let (at, users) = placed.normals[l].as_ref().expect("Lubba is skinned");
        // Models of one joint keep the file's normals.
        let ship = placed.scene.loaded.iter().position(|l| l.model.material("Lawn01_v").is_some()).unwrap();
        assert!(placed.normals[ship].is_none());
        // What is in memory after a frame is the model's own posing of that moment.
        let frame_no = 30.0;
        pose_normals(placed, &Posed::of(placed, frame_no), room.mem);
        let draws = lubba.model.draw_matrix_values(&lubba.model.world_matrices(&pose_of(lubba, frame_no)));
        let posed = lubba.model.posed_normals(users, &draws).unwrap();
        assert!(posed.len() >= users.len() * 3);
        assert!((0..posed.len() as u32).all(|k| room.mem.r8(at + k) == posed[k as usize]));
        // It differs from the file's: Lubba's joints are turned.
        let array = lubba.model.arrays[1].unwrap();
        assert_ne!(&lubba.model.bytes[array.offset..array.offset + posed.len()], &posed[..]);
        // And his draws read it there.
        let commands = picture(Some(placed), &straight_ahead(), (1024, 1024), frame_no).bytes;
        let wanted = [&[0x08u8, 0xA1][..], &at.to_be_bytes()].concat();
        assert!(commands.windows(wanted.len()).any(|w| w == &wanted[..]));
    }

    /// The eye at the seat, turned `yaw` degrees to the left and looking `pitch` degrees up.
    fn looking(yaw: f32, pitch: f32) -> sb4_xr::View {
        let (sy, cy) = (yaw.to_radians() / 2.0).sin_cos();
        let (sp, cp) = (pitch.to_radians() / 2.0).sin_cos();
        sb4_xr::View { pose: sb4_xr::Posef { orientation: sb4_xr::Quaternionf { x: cy * sp, y: cp * sy, z: -sy * sp, w: cy * cp }, ..sb4_xr::Posef::IDENTITY }, ..straight_ahead() }
    }

    /// The shapes a picture's commands draw, in order, as (model, shape): the display lists
    /// called that are a shape's.
    fn shapes_drawn(placed: &Placed, commands: &[u8]) -> Vec<(usize, u16)> {
        let mut lists = HashMap::new();
        for (l, loaded) in placed.scene.loaded.iter().enumerate() {
            for (s, shape) in loaded.model.shapes.iter().enumerate() {
                for packet in &shape.packets {
                    lists.insert(placed.bases[l] + packet.list.start as u32, (l, s as u16));
                }
            }
        }
        let (mut at, mut out) = (0, Vec::new());
        while at < commands.len() {
            match commands[at] {
                0x61 => at += 5,
                0x08 => at += 6,
                0x10 => at += 5 + 4 * (u16::from_be_bytes([commands[at + 1], commands[at + 2]]) as usize + 1),
                0x40 => {
                    let address = u32::from_be_bytes(commands[at + 1..at + 5].try_into().unwrap()) & 0x7FFF_FFFF;
                    // A shape of several packets counts once.
                    if let Some(&shape) = lists.get(&address).filter(|shape| out.last() != Some(*shape)) {
                        out.push(shape);
                    }
                    at += 9;
                }
                other => panic!("unexpected command {other:#x} at {at}"),
            }
        }
        out
    }

    #[test]
    fn see_through_layers_are_drawn_model_by_model_in_material_order_from_every_side() {
        let Some(files) = game_files() else { return };
        for theme in VrTheme::ALL {
            let placed = placed(&files, theme);
            let scene = &placed.scene;
            let material_of = |l: usize, s: u16| scene.loaded[l].model.draws.iter().find(|d| d.0 == s).map(|d| d.1).unwrap();
            let translucent = |l: usize, s: u16| scene.loaded[l].model.materials[material_of(l, s) as usize].translucent;
            // Each model's see-through shapes as the game draws them: in material order.
            let layers: Vec<Vec<u16>> = scene
                .loaded
                .iter()
                .map(|loaded| {
                    let hidden: Vec<u16> = loaded.visibility.as_ref().map(|v| v.hidden(0.0).collect()).unwrap_or_default();
                    let mut draws: Vec<(u16, u16)> = loaded.model.draws.iter().copied().filter(|(s, m)| loaded.model.materials[*m as usize].translucent && !hidden.contains(s)).collect();
                    draws.sort_by_key(|d| d.1);
                    draws.into_iter().map(|d| d.0).collect()
                })
                .collect();
            let sky = scene.pieces.iter().find(|p| p.sky).unwrap().loaded;
            for pitch in [-40.0, 0.0, 40.0] {
                for yaw in (0..360).step_by(20) {
                    let at = format!("{} turned {yaw}, looking {pitch} up", theme.label());
                    let drawn = shapes_drawn(&placed, &picture(Some(&placed), &looking(yaw as f32, pitch), (1024, 1024), 0.0).bytes);
                    // The sky first and whole, its layers after its dome.
                    let after_sky = drawn.iter().position(|d| d.0 != sky).unwrap();
                    assert!(drawn[after_sky..].iter().all(|d| d.0 != sky), "{at}: the sky is drawn in two parts");
                    let sky_layers: Vec<u16> = drawn[..after_sky].iter().filter(|d| translucent(d.0, d.1)).map(|d| d.1).collect();
                    assert_eq!(sky_layers, layers[sky], "{at}: the sky's layers");
                    // Every other model's layers together and in its own order, once per place.
                    let rest: Vec<(usize, u16)> = drawn[after_sky..].iter().copied().filter(|d| translucent(d.0, d.1)).collect();
                    let mut k = 0;
                    while k < rest.len() {
                        let l = rest[k].0;
                        let own: Vec<u16> = rest[k..].iter().take(layers[l].len()).take_while(|d| d.0 == l).map(|d| d.1).collect();
                        assert_eq!(own, layers[l], "{at}: the layers of model {l} ({})", scene.loaded[l].model.materials[0].name);
                        assert!(!own.is_empty(), "{at}: model {l} draws a layer it should hide");
                        k += own.len();
                    }
                }
            }
        }
    }

    #[test]
    fn star_gates_are_shown_opened_which_is_not_at_all() {
        let Some(files) = game_files() else { return };
        // The game's own opening ends with nothing left of the gate: every shape shrunk to a
        // thousandth of its size, the game's way of putting a model away.
        let mut reader = Reader { objects: files.join("ObjectData"), loaded: Vec::new(), keys: Vec::new() };
        let gate = reader.load_with("MiniStarCheckPoint", Anims { joints: Some("Open"), ..Anims::DEFAULT }).unwrap();
        let (model, open) = (&reader.loaded[gate].model, reader.loaded[gate].joints.as_ref().expect("Open.bck"));
        assert_eq!(open.looping, sb4_j3d::anim::Loop::Once);
        let size = |frame: f64| {
            let draws = model.draw_matrix_values(&model.world_matrices(&open.pose(model, frame)));
            model
                .shapes
                .iter()
                .map(|shape| {
                    let m = shape.packets[0].slots[0].map_or(math::IDENTITY, |d| draws[d as usize]);
                    (0..3).map(|j| (m[0][j].powi(2) + m[1][j].powi(2) + m[2][j].powi(2)).sqrt()).fold(0.0, f32::max)
                })
                .fold(0.0, f32::max)
        };
        assert!(size(0.0) > 0.5, "the gate starts at {} of its size", size(0.0));
        assert!(size(open.duration as f64) < 0.01, "the opened gate is still {} of its size", size(open.duration as f64));
        // So a room places none, on any map.
        for world in 1..=7u8 {
            let mut reader = Reader { objects: files.join("ObjectData"), loaded: Vec::new(), keys: Vec::new() };
            let mut pieces = Vec::new();
            read_world(&mut reader, &mut pieces, world).unwrap();
            assert!(reader.keys.iter().all(|k| !k.starts_with("MiniStarCheckPoint ")), "world {world} shows a closed star gate");
        }
    }

    #[test]
    fn flicking_through_the_themes_reads_one_at_a_time_and_ends_on_the_last() {
        let Some(files) = game_files() else { return };
        let mut room = Room::new(files, VrTheme::World1, None, None);
        let mut reads = 1;
        for theme in [VrTheme::World2, VrTheme::World3, VrTheme::Starship, VrTheme::World5] {
            room.set_theme(theme);
            // Still reading the first: nothing new is started.
            assert_eq!(room.loading.as_ref().map(|(t, _)| *t), Some(VrTheme::World1));
        }
        let started = Instant::now();
        let mut last = Some(VrTheme::World1);
        while room.placed.as_ref().is_none_or(|p| p.scene.theme != VrTheme::World5) {
            assert!(started.elapsed().as_secs() < 60, "not read in time");
            room.take_loaded();
            let now = room.loading.as_ref().map(|(t, _)| *t);
            if now.is_some() && now != last {
                reads += 1;
            }
            last = now;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // The first, then straight to the last one wanted.
        assert_eq!(reads, 2);
        assert!(room.loading.is_none());
    }

    #[test]
    fn the_world_maps_routes_point_from_one_point_to_the_next() {
        let Some(files) = game_files() else { return };
        let mut reader = Reader { objects: files.join("ObjectData"), loaded: Vec::new(), keys: Vec::new() };
        let mut pieces = Vec::new();
        read_world(&mut reader, &mut pieces, 1).unwrap();
        let map = reader.archive("WorldMap01").unwrap();
        let points = map_points(&map);
        let lines: Vec<&Piece> = pieces.iter().filter(|p| reader.keys[p.loaded].starts_with("MiniRouteLine ")).collect();
        assert!(!lines.is_empty());
        for line in &lines {
            // The strip's far end lands on a point.
            let end = math::transform(&line.world, [ROUTE_LINE_LENGTH, 0.0, 0.0]);
            let near = points.values().any(|p| (p.at[0] - end[0]).abs() < 1.0 && (p.at[2] - end[2]).abs() < 1.0);
            assert!(near, "a route ends at {end:?}, on no point");
        }
        // Every route shows its open look, not its closed one.
        let line = &reader.loaded[lines[0].loaded];
        let hidden: Vec<u16> = line.visibility.as_ref().expect("Open.bva").hidden(0.0).collect();
        let closed = line.model.material("CloseMat_v").unwrap() as u16;
        assert!(line.model.draws.iter().filter(|(_, m)| *m == closed).all(|(s, _)| hidden.contains(s)));
    }
}
