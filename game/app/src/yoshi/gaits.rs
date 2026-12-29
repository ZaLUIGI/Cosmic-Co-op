//! How Yoshi stands, walks and runs in each form. The game mixes these from one group of animations by how fast he goes;
//! in a form the group has ours.

use std::sync::Mutex;

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::motions::{GROUP_ANIMATION, GROUP_MIXES, PLAYER, PLAYER_GROUP, group_of, load_file};
use super::{NORMAL, RIDING, is_ram, mode, powers, ram_word, suit};

/// The group's name, and what it mixes: a slow walk, a walk, a run and standing.
const GAITS: u32 = at(0x806D_D5D4);
const MIXES: u32 = 4;
const STANDS: usize = 3;
/// `XanimePlayer`: how much of each it plays, and its core; in that, what each track plays, and how far all are, up to 1.
const PLAYER_WEIGHTS: u32 = 0x10;
const PLAYER_CORE: u32 = 0x6C;
const CORE_TRACKS: u32 = 0x18;
const CORE_PLACE: u32 = 0x24;
const TRACK_SIZE: u32 = 0x10;
/// In every so many rounds of standing he does something.
const ROUNDS: u32 = 3;

/// One form's: standing calmly and doing something, walking and running.
struct Gait {
    form: u16,
    files: [&'static [u8]; 4],
}

macro_rules! gaits {
    ($($form:expr, $name:literal;)*) => {
        [$(Gait { form: $form, files: [
            include_bytes!(concat!("motions/", $name, "_stand_a.bck")),
            include_bytes!(concat!("motions/", $name, "_stand_b.bck")),
            include_bytes!(concat!("motions/", $name, "_walk.bck")),
            include_bytes!(concat!("motions/", $name, "_run.bck")),
        ] }),*]
    };
}

/// Carrying a Spin Drill, which is no player mode.
const DRILL: u16 = u16::MAX;

static OURS: [Gait; 8] = gaits![
    DRILL, "drill";
    powers::STAR, "star";
    powers::FIRE, "fire";
    powers::CLOUD, "cloud";
    suit::ICE, "ice";
    suit::BEE, "bee";
    suit::FLYING, "fly";
    suit::ROCK, "rock";
];

#[derive(Default)]
struct Loaded {
    /// By form, as the game has loaded them for this scene.
    ours: Vec<[u32; 4]>,
    /// The game's own, which the group had.
    his: Option<[u32; MIXES as usize]>,
    round: u32,
    place: f32,
}

static LOADED: Mutex<Loaded> = Mutex::new(Loaded { ours: Vec::new(), his: None, round: 0, place: 0.0 });

/// Once in each scene, whose memory they are in.
pub fn load(c: &mut Cpu) {
    let ours = OURS.iter().map(|gait| gait.files.map(|file| load_file(c, file))).collect();
    *LOADED.lock().unwrap() = Loaded { ours, ..Loaded::default() };
}

fn form(mem: Mem, actor: u32) -> u16 {
    match mode(mem, actor) {
        _ if super::holds_drill() => DRILL,
        RIDING => powers::form(mem, actor).unwrap_or(NORMAL),
        suit => suit,
    }
}

/// Each frame: the group and, while it plays, its tracks have the ones of his form.
pub fn control(c: &mut Cpu, actor: u32, yoshi: u32) {
    let mem = c.mem;
    let Some(player) = ram_word(mem, yoshi + PLAYER) else { return };
    let Some(group) = group_of(c, player, GAITS).filter(|&group| u32::from(mem.r8(group + GROUP_MIXES)) == MIXES) else { return };
    let mut loaded = LOADED.lock().unwrap();
    let his = *loaded.his.get_or_insert_with(|| [0, 1, 2, 3].map(|i| mem.r32(group + GROUP_ANIMATION + 4 * i)));
    let tracks = ram_word(mem, player + PLAYER_CORE).filter(|_| mem.r32(player + PLAYER_GROUP) == group);
    loaded.count_rounds(mem, player, tracks);
    let form = form(mem, actor);
    let ours = OURS.iter().position(|gait| gait.form == form).and_then(|i| loaded.ours.get(i)).filter(|ours| ours.iter().all(|&file| is_ram(file, 8)));
    let stands = usize::from(loaded.round % ROUNDS == ROUNDS - 1);
    let wanted = ours.map_or(his, |&[calm, busy, walk, run]| [walk, walk, run, [calm, busy][stands]]);
    let tracks = tracks.and_then(|core| ram_word(mem, core + CORE_TRACKS));
    for (i, animation) in (0..).zip(wanted) {
        mem.w32(group + GROUP_ANIMATION + 4 * i, animation);
        // On a slope the game has a leaning pose in a track, which stays.
        if let Some(track) = tracks.map(|tracks| tracks + TRACK_SIZE * i).filter(|&track| loaded.is_gait(mem.r32(track))) {
            mem.w32(track, animation);
        }
    }
}

/// Before he is drawn: with a drill in his hands he can not lean as the game has him do on a slope.
pub fn keep_hold(c: &mut Cpu, yoshi: u32) {
    let mem = c.mem;
    if !super::holds_drill() {
        return;
    }
    let Some(player) = ram_word(mem, yoshi + PLAYER) else { return };
    let Some(group) = group_of(c, player, GAITS).filter(|&group| mem.r32(player + PLAYER_GROUP) == group) else { return };
    let Some(tracks) = ram_word(mem, player + PLAYER_CORE).and_then(|core| ram_word(mem, core + CORE_TRACKS)) else { return };
    for i in 0..MIXES {
        mem.w32(tracks + TRACK_SIZE * i, mem.r32(group + GROUP_ANIMATION + 4 * i));
    }
}

impl Loaded {
    fn is_gait(&self, animation: u32) -> bool {
        self.ours.iter().flatten().chain(self.his.iter().flatten()).any(|&gait| gait == animation)
    }

    /// The two ways to stand begin and end alike, so one may follow the other only there.
    fn count_rounds(&mut self, mem: Mem, player: u32, core: Option<u32>) {
        let Some(core) = core.filter(|_| mem.rf32(player + PLAYER_WEIGHTS + 4 * STANDS as u32) > 0.5) else {
            (self.round, self.place) = (0, 0.0);
            return;
        };
        let place = mem.rf32(core + CORE_PLACE);
        if place < self.place {
            self.round += 1;
        }
        self.place = place;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_ways_to_stand_take_as_long() {
        let head = |file: &[u8]| [0x2A, 0x2C].map(|at| u16::from_be_bytes([file[at], file[at + 1]]));
        for gait in &OURS {
            let [calm, busy, walk, run] = gait.files.map(head);
            assert_eq!(calm, busy);
            assert!([calm, walk, run].iter().all(|&[frames, joints]| frames > 0 && joints == 29));
        }
    }
}
