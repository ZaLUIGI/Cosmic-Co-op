//! Green and Power Stars that are kept without ending the stage, and the chime that leads to the Green Stars still to find.

use sb4_code::at;
use std::collections::BTreeMap;
use std::sync::Mutex;

use sb4_runtime::Cpu;

unsafe extern "Rust" {
    safe fn orig_fn_802df5c0(c: &mut Cpu);
    safe fn orig_fn_802dffe0(c: &mut Cpu);
    safe fn orig_fn_803b7470(c: &mut Cpu);
    safe fn orig_fn_803c1be0(c: &mut Cpu);
    safe fn orig_fn_803bb060(c: &mut Cpu);
    safe fn orig_fn_8005a480(c: &mut Cpu);
    /// `MR::getCurrentStageName()`.
    safe fn fn_80056550(c: &mut Cpu);
    /// `GameDataFunction::hasPowerStar(stage, id)`.
    safe fn fn_804d2590(c: &mut Cpu);
    /// `GameDataFunction::setPowerStar(stage, id)`.
    safe fn fn_804d2520(c: &mut Cpu);
    /// `LiveActor::setNerve(actor, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
    /// `LiveActor::isNerve(actor, nerve)`.
    safe fn fn_80237990(c: &mut Cpu);
    /// `MR::getPlayerLife()`.
    safe fn fn_8004fe10(c: &mut Cpu);
    /// `MR::startActionSound(actor, name, -1, -1, -1)`.
    safe fn fn_80008390(c: &mut Cpu);
    /// `LiveActor::kill(actor)`.
    safe fn fn_80237500(c: &mut Cpu);
    /// `MR::isGrandStarInCurrentStage(id)`.
    safe fn fn_80024b20(c: &mut Cpu);
    /// `GameSequenceFunction::startGameDataSaveSequence(withoutQuestion, 0, 0)`.
    safe fn fn_804d5da0(c: &mut Cpu);
    /// `MR::startSystemSE(name, -1, -1)`.
    safe fn fn_8005ae40(c: &mut Cpu);
    /// `MR::setPlayerPosAndWait(position, true)`.
    safe fn fn_8004fbf0(c: &mut Cpu);
    /// `MarioActor::updateGravityVec(actor, true, true)`.
    safe fn fn_803b9b60(c: &mut Cpu);
}

/// The message a touched star sends itself to start the star-get demo.
const MSG_AUTO_RUSH_BEGIN: u32 = 0x93;

/// Where a `PowerStar` keeps its Green Star flag and its id, and where a `LiveActor` keeps its dead flag and its place.
const STAR_IS_GREEN: u32 = 0x135;
const STAR_ID: u32 = 0x90;
const ACTOR_DEAD: u32 = 0x70;
const ACTOR_POSITION: u32 = 0x14;

/// The nerve a star waits in until it is touched.
const NERVE_STAR_WAIT: u32 = at(0x807d_40f4);
/// Mario's waiting nerve, and the first and last of his game-over nerves.
const NERVE_MARIO_WAIT: u32 = at(0x807d_4e34);
const NERVE_GAME_OVER: std::ops::RangeInclusive<u32> = at(0x807d_4e38)..=at(0x807d_4e54);

/// The star's own "SyStarGet" sound name, and the first four letters it must have.
const SOUND_STAR_GET: u32 = at(0x806a_84f0);
const SOUND_STAR_GET_START: u32 = 0x5379_5374;

/// The tally's star chime, and the first four letters it must have.
const SOUND_CHIME: u32 = at(0x806f_7a3c);
const SOUND_CHIME_START: u32 = 0x5345_5f53;
/// The chime is heard this close to a star, every `CHIME_NEAR` frames at the star up to `CHIME_FAR` at the edge.
const RADAR_RANGE: f32 = 3500.0;
const CHIME_NEAR: u64 = 8;
const CHIME_FAR: u64 = 90;

/// Frames a fall after a kept star is undone for.
const GUARD_FRAMES: u32 = 360;

/// Where Mario's actor keeps his life, his death count, the nerve a death waits to start, its step count, the part that moves him and his gravity.
const MARIO_LIFE: u32 = 0x6b0;
const MARIO_DEATH_COUNT: u32 = 0x6b4;
const MARIO_LATER_NERVE: u32 = 0x54c;
const MARIO_LATER_STEPS: u32 = 0x550;
const MARIO_MOVER: u32 = 0x584;
const MARIO_GRAVITY: u32 = 0x44;
/// In the mover's state word: Mario stands on the ground.
const MOVER_STATE: u32 = 0x0c;
const MOVER_ON_GROUND: u32 = 0x4000_0000;
/// How far above the feet the kept ground position lies.
const GROUND_LIFT: f32 = 30.0;

#[derive(Default)]
struct Scene {
    /// Every star built in this scene.
    stars: Vec<u32>,
    /// Which of them the save has: asked once per star and scene.
    owned: BTreeMap<u32, bool>,
    last_chime: u64,
    mario: u32,
    /// Frames left in which a fall death is undone.
    guard: u32,
    /// Mario's last ground, when he has stood on one in this scene.
    ground: Option<[f32; 3]>,
    /// A death was undone and Mario is to be put back on the ground at his next control.
    put_back: bool,
}

static SCENE: Mutex<Scene> =
    Mutex::new(Scene { stars: Vec::new(), owned: BTreeMap::new(), last_chime: 0, mario: 0, guard: 0, ground: None, put_back: false });

/// A new scene is built: no stars or Mario of the last one are left.
pub fn scene_made() {
    let mut scene = SCENE.lock().unwrap();
    scene.stars.clear();
    scene.owned.clear();
    scene.mario = 0;
    scene.guard = 0;
    scene.ground = None;
    scene.put_back = false;
}

fn call(c: &mut Cpu, f: fn(&mut Cpu), args: &[u32]) -> u32 {
    for (i, arg) in args.iter().enumerate() {
        c.r[3 + i] = *arg;
    }
    f(c);
    c.r[3]
}

fn read_f32(c: &Cpu, addr: u32) -> f32 {
    f32::from_bits(c.mem.r32(addr))
}

fn star_alive(c: &Cpu, star: u32) -> bool {
    c.mem.r8(star + ACTOR_DEAD) == 0 && c.mem.r32(star + STAR_ID) as i32 > 0
}

fn green_alive(c: &Cpu, star: u32) -> bool {
    c.mem.r8(star + STAR_IS_GREEN) != 0 && star_alive(c, star)
}

fn star_id(c: &Cpu, star: u32) -> u32 {
    c.mem.r32(star + STAR_ID)
}

fn placed_stars() -> Vec<u32> {
    SCENE.lock().unwrap().stars.clone()
}

#[unsafe(no_mangle)]
pub fn hle_star_placed(c: &mut Cpu) {
    {
        let mut scene = SCENE.lock().unwrap();
        if !scene.stars.contains(&c.r[3]) {
            scene.stars.push(c.r[3]);
        }
    }
    orig_fn_802df5c0(c);
}

#[unsafe(no_mangle)]
pub fn hle_mario_made(c: &mut Cpu) {
    {
        let mut scene = SCENE.lock().unwrap();
        scene.mario = c.r[3];
        scene.guard = 0;
        scene.ground = None;
        scene.put_back = false;
    }
    orig_fn_803b7470(c);
}

/// A star is touched: when it is kept, nothing more happens and play goes on.
#[unsafe(no_mangle)]
pub fn hle_star_message(c: &mut Cpu) {
    if c.r[4] != MSG_AUTO_RUSH_BEGIN {
        return orig_fn_802dffe0(c);
    }
    if crate::coop::bubble::refuses_star(c) {
        c.r[3] = 0;
        return;
    }
    let (args, link) = ([c.r[3], c.r[4], c.r[5], c.r[6]], c.lr);
    if keeps_star(c, args[0]) {
        c.r[3] = 0;
        c.lr = link;
        return;
    }
    c.r[3..7].copy_from_slice(&args);
    c.lr = link;
    orig_fn_802dffe0(c);
}

/// Keeps the touched star if the options and the stage allow it. False leaves the star to the game.
fn keeps_star(c: &mut Cpu, star: u32) -> bool {
    let (nonstop, odyssey) = {
        let choices = crate::conveniences::choices();
        (choices.nonstop_green, choices.odyssey)
    };
    let odyssey = odyssey && star_alive(c, star);
    let mut others = Vec::new();
    if !odyssey {
        if !nonstop || !green_alive(c, star) {
            return false;
        }
        others = placed_stars().into_iter().filter(|&other| other != star && green_alive(c, other)).collect();
        if others.is_empty() {
            return false;
        }
    }
    let id = star_id(c, star);
    let waiting = call(c, fn_80237990, &[star, NERVE_STAR_WAIT]) & 0xff != 0;
    let alive = call(c, fn_8004fe10, &[]) as i32 > 0;
    let stage = call(c, fn_80056550, &[]);
    if !waiting || !alive || stage == 0 || (odyssey && call(c, fn_80024b20, &[id]) & 0xff != 0) {
        return false;
    }
    let had = call(c, fn_804d2590, &[stage, id]) & 0xff != 0;
    let another_new = others.iter().any(|&other| call(c, fn_804d2590, &[stage, star_id(c, other)]) & 0xff == 0);
    if !odyssey && !another_new {
        return false;
    }
    if !had {
        call(c, fn_804d2520, &[stage, id]);
        crate::coop::world::star_kept(id);
    }
    if c.mem.r32(SOUND_STAR_GET) == SOUND_STAR_GET_START {
        call(c, fn_80008390, &[star, SOUND_STAR_GET, !0, !0, !0]);
    }
    call(c, fn_80237500, &[star]);
    if odyssey && !had {
        call(c, fn_804d5da0, &[1, 0, 0]);
    }
    let mut scene = SCENE.lock().unwrap();
    if scene.ground.is_some() {
        scene.guard = GUARD_FRAMES;
    }
    scene.owned.clear();
    true
}

#[unsafe(no_mangle)]
pub fn hle_mario_control(c: &mut Cpu) {
    let (mario, link) = (c.r[3], c.lr);
    let (nonstop, odyssey, radar) = {
        let choices = crate::conveniences::choices();
        (choices.nonstop_green, choices.odyssey, choices.green_radar)
    };
    if nonstop || odyssey {
        watch_fall(c, mario);
    }
    if radar {
        sound_radar(c, mario);
    }
    crate::power_ups::control(c, mario);
    crate::yoshi::control(c, mario);
    crate::character_moves::float(c.mem, mario);
    c.r[3] = mario;
    c.lr = link;
    orig_fn_803c1be0(c);
}

/// Keeps Mario's last ground, and while the guard is on, undoes a game over.
fn watch_fall(c: &mut Cpu, mario: u32) {
    let mut put_back = {
        let mut scene = SCENE.lock().unwrap();
        if mario == 0 || mario != scene.mario {
            return;
        }
        if scene.guard == 0 {
            drop(scene);
            keep_ground(c, mario);
            return;
        }
        scene.guard -= 1;
        scene.put_back
    };
    if !put_back && NERVE_GAME_OVER.step_by(4).any(|nerve| call(c, fn_80237990, &[mario, nerve]) & 0xff != 0) {
        undo_death(c, mario);
        call(c, fn_80237980, &[mario, NERVE_MARIO_WAIT]);
        put_back = true;
    }
    if put_back {
        put_mario_back(c, mario);
    }
}

fn keep_ground(c: &Cpu, mario: u32) {
    let mover = c.mem.r32(mario + MARIO_MOVER);
    if c.mem.r32(mover + MOVER_STATE) & MOVER_ON_GROUND == 0 {
        return;
    }
    let mut ground = [0.0; 3];
    for (i, axis) in ground.iter_mut().enumerate() {
        let at = 4 * i as u32;
        *axis = read_f32(c, mario + ACTOR_POSITION + at) - GROUND_LIFT * read_f32(c, mario + MARIO_GRAVITY + at);
    }
    SCENE.lock().unwrap().ground = Some(ground);
}

/// Gives Mario his health back and cancels the death that was about to start.
fn undo_death(c: &Cpu, mario: u32) {
    if (c.mem.r32(mario + MARIO_LIFE) as i32) < 1 {
        c.mem.w32(mario + MARIO_LIFE, 1);
    }
    c.mem.w32(mario + MARIO_DEATH_COUNT, 0);
    c.mem.w32(mario + MARIO_LATER_NERVE, 0);
    c.mem.w16(mario + MARIO_LATER_STEPS, 0);
}

fn put_mario_back(c: &mut Cpu, mario: u32) {
    let ground = {
        let mut scene = SCENE.lock().unwrap();
        scene.put_back = false;
        scene.ground
    };
    let Some(ground) = ground else { return };
    c.r[1] -= 32;
    // The called function keeps its return address in the first words.
    let at = c.r[1] + 8;
    for (i, axis) in ground.iter().enumerate() {
        c.mem.w32(at + 4 * i as u32, axis.to_bits());
    }
    call(c, fn_8004fbf0, &[at, 1]);
    c.r[1] += 32;
    call(c, fn_803b9b60, &[mario, 1, 1]);
}

/// Whether a death now is to be undone; if so Mario is health again and goes back to the ground at his next control.
fn guard_undoes_death(c: &Cpu) -> bool {
    let mut scene = SCENE.lock().unwrap();
    if scene.guard == 0 || scene.mario == 0 {
        return false;
    }
    scene.put_back = true;
    undo_death(c, scene.mario);
    true
}

#[unsafe(no_mangle)]
pub fn hle_mario_killed(c: &mut Cpu) {
    if crate::coop::bubble::catches_kill(c) {
        return;
    }
    let own = c.r[3] == SCENE.lock().unwrap().mario;
    if !(own && guard_undoes_death(c)) {
        orig_fn_803bb060(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_game_over_asked(c: &mut Cpu) {
    if crate::coop::bubble::catches_game_over(c) {
        return;
    }
    if !guard_undoes_death(c) {
        orig_fn_8005a480(c);
    }
}

/// A chime that is faster the nearer Mario is to a Green Star the save does not have yet.
fn sound_radar(c: &mut Cpu, mario: u32) {
    let stars: Vec<u32> = placed_stars().into_iter().filter(|&star| green_alive(c, star)).collect();
    if stars.is_empty() {
        return;
    }
    ask_which_are_owned(c, &stars);
    let mut nearest = RADAR_RANGE;
    {
        let scene = SCENE.lock().unwrap();
        for star in stars.iter().filter(|star| scene.owned.get(star) == Some(&false)) {
            nearest = nearest.min(distance(c, mario, *star));
        }
    }
    if nearest >= RADAR_RANGE {
        return;
    }
    let now = crate::warp::frame();
    let every = CHIME_NEAR + ((CHIME_FAR - CHIME_NEAR) as f32 * nearest / RADAR_RANGE) as u64;
    {
        let mut scene = SCENE.lock().unwrap();
        if now >= scene.last_chime && now < scene.last_chime + every {
            return;
        }
        scene.last_chime = now;
    }
    if c.mem.r32(SOUND_CHIME) == SOUND_CHIME_START {
        call(c, fn_8005ae40, &[SOUND_CHIME, !0, !0]);
    }
}

fn ask_which_are_owned(c: &mut Cpu, stars: &[u32]) {
    let unknown: Vec<u32> = {
        let scene = SCENE.lock().unwrap();
        stars.iter().copied().filter(|star| !scene.owned.contains_key(star)).collect()
    };
    if unknown.is_empty() {
        return;
    }
    let stage = call(c, fn_80056550, &[]);
    if stage == 0 {
        return;
    }
    for star in unknown {
        let owned = call(c, fn_804d2590, &[stage, star_id(c, star)]) & 0xff != 0;
        SCENE.lock().unwrap().owned.insert(star, owned);
    }
}

fn distance(c: &Cpu, mario: u32, star: u32) -> f32 {
    let mut squares = 0.0;
    for axis in 0..3 {
        let at = ACTOR_POSITION + 4 * axis;
        let d = read_f32(c, star + at) - read_f32(c, mario + at);
        squares += d * d;
    }
    f32::sqrt(squares)
}
