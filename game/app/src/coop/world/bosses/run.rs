//! What the bosses do each frame. The leader tells the nerves and the parts of each boss when they change and its place twenty times a
//! second. The others' bosses take the leader's nerves, put its parts down or up, and are shown where the leader's is, a little behind;
//! the scenes a boss plays are each player's own.

use sb4_runtime::{Cpu, Mem};

use super::super::actor::{self, MODEL_BASE_MATRIX, POSITION, VT_APPEAR, VT_KILL};
use super::super::events::{BOSS_AWAITED, BOSS_DEAD, BOSS_HIDDEN, MOST_MOVE_WORDS, WorldEvent};
use super::aim::{self, Aim, Mate};
use super::state;
use super::table::Config;
use super::{Boss, Bosses, HIT_ACTORS, MOVE_EVERY, OBJECTS, Past, SPINES, Told, hits, scenes};
use crate::coop::puppet::{call, is_ram, model_of};
use crate::{talk, warp};

unsafe extern "Rust" {
    /// `MR::isActionEnd(actor)` and `LiveActor::calcAnim(this)`.
    safe fn orig_fn_80008cd0(c: &mut Cpu);
    safe fn orig_fn_80237730(c: &mut Cpu);
    /// `MR::invalidateClipping(actor)`, `MR::showModel(actor)` and `MR::hideModel(actor)`.
    safe fn fn_80031a10(c: &mut Cpu);
    safe fn fn_800342c0(c: &mut Cpu);
    safe fn fn_80034350(c: &mut Cpu);
    /// `NerveExecutor::setNerve(this, nerve)` and `LiveActor::setNerve(this, nerve)`.
    safe fn fn_804c4cc0(c: &mut Cpu);
    safe fn fn_80237980(c: &mut Cpu);
    /// `fn_80107020(group)`: brings back the first dead actor of a group of Digga-Leg's.
    safe fn orig_fn_80107020(c: &mut Cpu);
    /// `MogucchiHill::exeMove(this)`: lays the next piece of the trail of earth once who digs it is far enough from the last.
    safe fn orig_fn_801d0830(c: &mut Cpu);
    /// `DinoPackunStateFire::requestFire(this)` and `requestCool(this)`.
    safe fn orig_fn_800b46f0(c: &mut Cpu);
    safe fn orig_fn_800b47c0(c: &mut Cpu);
}

/// A boss shown eases this far towards where the leader's is each frame, and carries on at the leader's speed for at most this many
/// frames since its last move; further than `JUMP` away it is put there at once.
const EASE: f32 = 0.35;
const MOST_AHEAD: u64 = 9;
const JUMP: f32 = 3000.0;
/// A scene whose animation did not move for this many frames counts as ended: the game's own code then ends the scene and its camera.
const STALLED_FRAMES: u64 = 720;
/// A hit decided a moment ago on a nerve the boss left since is applied for this many frames after it left.
pub(super) const LATE_FRAMES: u64 = 30;
/// A boss held back by a nerve it left by itself: for at most this many frames, or as long as the leader's scene goes on.
const LEFT_FRAMES: u64 = 120;
/// The frames after one of its scenes in which a boss's own code may still run as in one.
const AFTER_SCENE: u8 = 2;
/// The model manager has the animation player, and that has the frame controllers (0x18 apiece) and which one plays.
const MANAGER_ANIMATION: u32 = 0x18;
const ANIMATION_CONTROLLERS: u32 = 0x24;
const ANIMATION_PLAYING: u32 = 0x54;
const CONTROLLER_SIZE: u32 = 0x18;
const CONTROLLER_FRAME: u32 = 0x10;
/// The rotation of an actor, after its position.
const ROTATION: u32 = 0x20;
/// Who digs a trail of earth, in the trail.
const HILL_DIGGER: u32 = 0x90;
/// A base matrix (three rows of four), and where it holds its place: the last of each row.
const MATRIX_SIZE: u32 = 48;
const MATRIX_PLACE: [u32; 3] = [0xC, 0x1C, 0x2C];

/// What one frame is, for the bosses.
pub(super) struct Frame {
    pub mem: Mem,
    pub me: u8,
    /// Who leads.
    pub lead: Option<u8>,
    pub now: u64,
    pub mario: u32,
    pub mates: Vec<Mate>,
}

/// A call the game is asked to make, with nothing locked.
pub(super) enum Call {
    Unclip(u32),
    SetNerve {
        holder: u32,
        nerve: u32,
        state: bool,
    },
    /// The function that goes into a state's nerve.
    Start {
        state: u32,
        function: u32,
    },
    /// Draws the marks of the hits a boss has taken.
    Wounds {
        boss: u32,
        function: u32,
    },
    Show(u32),
    Hide(u32),
    /// The actor's own `kill` or `appear`, by its slot in the table of virtual functions.
    Virtual {
        actor: u32,
        slot: u32,
    },
}

/// What the bosses ask for in one frame.
#[derive(Default)]
pub(super) struct Plan {
    /// To tell everyone: reliably, and the moves that the next ones replace.
    pub tell: Vec<WorldEvent>,
    pub moves: Vec<WorldEvent>,
    pub calls: Vec<Call>,
    pub replays: Vec<hits::Replay>,
    pub reactions: Vec<hits::Reaction>,
}

pub(super) fn perform(c: &mut Cpu, queued: Call) {
    match queued {
        Call::Unclip(actor) => call(c, fn_80031a10, &[actor]),
        Call::SetNerve { holder, nerve, state: true } => call(c, fn_804c4cc0, &[holder, nerve]),
        Call::SetNerve { holder, nerve, state: false } => call(c, fn_80237980, &[holder, nerve]),
        Call::Start { state, function } => super::super::call_at(c, function, &[state]),
        Call::Wounds { boss, function } => super::super::call_at(c, function, &[boss]),
        Call::Show(actor) => call(c, fn_800342c0, &[actor]),
        Call::Hide(actor) => call(c, fn_80034350, &[actor]),
        Call::Virtual { actor, slot } => call_virtual(c, actor, slot),
    };
}

/// Calls the function of an actor's class at this slot of its table of virtual functions.
fn call_virtual(c: &mut Cpu, actor: u32, slot: u32) -> u32 {
    let table = c.mem.r32(actor);
    if !is_ram(table + slot, 4) {
        return 0;
    }
    let function = c.mem.r32(table + slot);
    super::super::call_at(c, function, &[actor])
}

impl Bosses {
    pub(super) fn plan(&mut self, f: &Frame) -> Plan {
        let mut plan = Plan::default();
        self.tick = self.tick.wrapping_add(1);
        self.mates = f.mates.clone();
        self.mario = (f.mario != 0 && is_ram(f.mario + POSITION, 12)).then(|| actor::position(f.mem, f.mario));
        let scene_ran = talk::scene_ran();
        let leading = f.lead == Some(f.me);
        let following = f.lead.is_some() && !leading;
        self.index_followed(f.mem, following);
        let tick = self.tick;
        for (&obj, boss) in self.list.iter_mut() {
            boss.near = self.mario.is_none_or(|mario| actor::distance(actor::position(f.mem, obj), mario) < scenes::ARENA);
            boss.look_at_aim(f, obj, tick);
            boss.remember_first_nerves(f.mem, obj);
            boss.show_wounds(f.mem, obj, &mut plan);
            if leading {
                boss.tell(f, obj, tick, &mut plan);
            } else if following {
                boss.follow(f, obj, scene_ran, &mut plan);
            }
        }
        if leading {
            self.apply_local_hits(f, &mut plan);
            self.take_replayed_hits(f, &mut plan);
        }
        self.reactions(f, &mut plan);
        aim::note_aims(self.list.values().map(|boss| boss.aim));
        plan
    }

    /// The bosses decide for themselves again.
    pub(super) fn follow_nobody(&mut self) {
        self.hits.spines.clear();
        self.hits.actors.clear();
        SPINES.clear();
        HIT_ACTORS.clear();
    }

    /// Which spines change nerve only as the leader's boss does, and which actors a hit on a boss reaches first. A boss in a scene is
    /// left to its own game.
    fn index_followed(&mut self, mem: Mem, following: bool) {
        self.follow_nobody();
        if !following {
            return;
        }
        for (&obj, boss) in &self.list {
            let config = boss.config;
            if boss.in_scene(mem, obj) {
                continue;
            }
            for i in 0..state::spine_count(config) {
                let spine = state::spine(mem, obj, config, i);
                if spine != 0 && is_ram(spine, 12) {
                    self.hits.spines.insert(spine, (obj, i));
                    SPINES.add(spine);
                }
            }
            if !config.local {
                continue;
            }
            let struck = config.hit_parts.iter().chain(&config.actors).map(|path| state::object(mem, obj, path));
            for actor in std::iter::once(obj).chain(struck).filter(|&actor| actor != 0) {
                self.hits.actors.insert(actor, obj);
                HIT_ACTORS.add(actor);
            }
        }
    }
}

impl Boss {
    fn look_at_aim(&mut self, f: &Frame, obj: u32, tick: u32) {
        let mem = f.mem;
        let here = f.mario != 0 && is_ram(f.mario + POSITION, 12) && !aim::in_bubble();
        let me = here.then(|| actor::position(mem, f.mario));
        if let Some(next) = aim::choose(self.aim, self.aim_since, tick, actor::position(mem, obj), me, &f.mates) {
            (self.aim, self.aim_since) = (next, tick);
        }
    }

    /// Another player's hit marks it here too.
    fn show_wounds(&mut self, mem: Mem, obj: u32, plan: &mut Plan) {
        let (Some(function), Some(counter)) = (self.config.wounds, self.config.hp.first()) else { return };
        let at = state::field(mem, obj, counter);
        let hits = if at == 0 { 0 } else { state::read_number(mem, at, counter.bytes) };
        if hits != self.wounds_shown {
            self.wounds_shown = hits;
            plan.calls.push(Call::Wounds { boss: obj, function });
        }
    }

    fn remember_first_nerves(&mut self, mem: Mem, obj: u32) {
        if self.first_nerves.is_empty() {
            self.first_nerves = state::nerves(mem, obj, self.config);
            self.appears = actor::is_dead(mem, obj);
        }
    }

    /// The leader's boss: its nerves and parts when they change, where it is every few frames.
    fn tell(&mut self, f: &Frame, obj: u32, tick: u32, plan: &mut Plan) {
        let (mem, config) = (f.mem, self.config);
        (self.want, self.target) = (None, None);
        // A teammate nearer to it than this player: this game clips it, out of this player's view, and the others follow this game's
        // boss. It runs for them, whether or not this player is near.
        if !self.unclipped && matches!(self.aim, Aim::Player(_)) {
            plan.calls.push(Call::Unclip(obj));
            self.unclipped = true;
        }
        self.note_nerves(mem, obj, f.now);
        let dead = actor::is_dead(mem, obj);
        let nerves = state::nerves(mem, obj, config);
        // One that waits to appear is dead to the game too.
        let defeated = dead && (self.beaten || nerves != self.first_nerves);
        let awaited = dead && !defeated;
        let flags = u8::from(defeated) * BOSS_DEAD | u8::from(awaited) * BOSS_AWAITED | u8::from(state::is_hidden(mem, obj)) * BOSS_HIDDEN;
        let told = Told { nerves, parts: state::parts_down(mem, obj, config), flags };
        if self.told.as_ref() != Some(&told) && !self.enters_phase(f.now) {
            plan.tell.push(WorldEvent::BossState { boss: self.id, nerves: told.nerves.clone(), parts: told.parts, flags });
            self.told = Some(told);
        }
        // Once more after it died: its counters then.
        if (!dead || !self.moved_dead) && tick % MOVE_EVERY == 0 {
            self.moved_dead = dead;
            plan.moves.push(WorldEvent::BossMove { boss: self.id, words: move_words(mem, obj, config) });
        }
    }

    /// A sequencer's next battle has its own first nerve only a frame later. Told without it, the battle would look over to a follower's
    /// game, which would go on to the phase after it.
    fn enters_phase(&self, now: u64) -> bool {
        matches!(self.past[..], [own, sequencer, ..] if own.now == 0 && sequencer.since == now)
    }

    /// Each spine's nerve and the ones it left, for the hits of the others that were decided a moment ago.
    fn note_nerves(&mut self, mem: Mem, obj: u32, now: u64) {
        let config = self.config;
        self.past.resize(state::spine_count(config), Past::default());
        for (i, past) in self.past.iter_mut().enumerate() {
            let nerve = actor::spine_nerve(mem, state::spine(mem, obj, config, i));
            if nerve == past.now {
                continue;
            }
            past.left.rotate_right(1);
            past.left[0] = (past.now, now);
            (past.before, past.now, past.since) = (past.now, nerve, now);
        }
    }

    /// A boss of the leader's, followed here.
    fn follow(&mut self, f: &Frame, obj: u32, scene_ran: bool, plan: &mut Plan) {
        let mem = f.mem;
        // Told anew should this player lead again.
        self.told = None;
        let in_scene = self.in_scene(mem, obj);
        // Its own code runs on for a frame after a scene, where what comes next starts.
        self.after_scene = if in_scene { AFTER_SCENE } else { self.after_scene.saturating_sub(1) };
        self.watch_departures(mem, obj, f.now, scene_ran);
        if (!in_scene || self.is_idle(mem, obj)) && self.missed_its_end(mem, obj) {
            self.beaten = true;
            if !actor::is_dead(mem, obj) {
                plan.calls.push(Call::Virtual { actor: obj, slot: VT_KILL });
            }
            return;
        }
        self.note_hidden(state::is_hidden(mem, obj), in_scene);
        let stays_hidden = self.hid_itself || self.is_in_own_scene(&state::nerves(mem, obj, self.config));
        if let Some(hidden) = self.want.as_ref().map(|w| w.hidden).filter(|&hidden| if hidden { !in_scene } else { !stays_hidden }) {
            let with_it = self.config.shown.iter().map(|path| state::object(mem, obj, path)).filter(|&actor| actor != 0);
            for actor in std::iter::once(obj).chain(with_it).filter(|&actor| state::is_hidden(mem, actor) != hidden) {
                plan.calls.push(if hidden { Call::Hide(actor) } else { Call::Show(actor) });
            }
        }
        if !in_scene {
            self.take_nerves(mem, obj, f.now, plan);
            self.take_parts(mem, obj, plan);
        }
        if in_scene {
            self.shown = None;
        } else {
            self.ease_towards_target(mem, obj, f.now);
        }
    }

    /// The leader's boss is dead and this player had no part in it, elsewhere or new in the stage: it is gone, without its defeat.
    fn missed_its_end(&self, mem: Mem, obj: u32) -> bool {
        let dead = self.want.as_ref().is_some_and(|want| want.dead);
        dead && (!self.near || actor::is_dead(mem, obj) || state::nerves(mem, obj, self.config) == self.first_nerves)
    }

    /// A state that moved on by itself (a battle over here, the next begun, as the leader's will once it takes the hit): the leader's
    /// nerve it left, still on its way, would pull it back and then forward again, and run both battles' starts twice. That nerve waits
    /// for the leader's next, at most two seconds; a scene played out waits for the leader's to end. Nothing here runs during a scene
    /// that stops the game, so the nerve last seen may be the one before it.
    fn watch_departures(&mut self, mem: Mem, obj: u32, now: u64, scene_ran: bool) {
        let config = self.config;
        let current = state::nerves(mem, obj, config);
        let count = current.len();
        self.seen.resize(count, 0);
        self.left.resize(count, 0);
        self.left_until.resize(count, 0);
        for (i, &nerve) in current.iter().enumerate() {
            let leaders = self.want.as_ref().and_then(|w| w.nerves.get(i)).copied().unwrap_or(0);
            if self.left[i] != 0 && leaders != self.left[i] {
                self.left[i] = still_behind(config, self.left_until[i], leaders);
            }
            let was = self.seen[i];
            // A boss may wait for its fight in the nerve its entrance goes on with: leaving that one ends no scene.
            let scene = scene_ran || config.demos.contains(&was) && self.first_nerves.get(i) != Some(&was);
            if (state::is_state(config, i) || scene) && was != 0 && nerve != was && nerve != leaders && was == leaders {
                self.left[i] = was;
                self.left_until[i] = if scene { u64::MAX } else { now + LEFT_FRAMES };
            }
            self.seen[i] = nerve;
        }
    }

    /// The leader's nerves, its own first and then its states', put on this one's.
    fn take_nerves(&self, mem: Mem, obj: u32, now: u64, plan: &mut Plan) {
        let (config, Some(want)) = (self.config, &self.want) else { return };
        let current = state::nerves(mem, obj, config);
        for (i, (&to, &have)) in want.nerves.iter().zip(&current).enumerate() {
            let holder = state::spine_object(mem, obj, config, i);
            if to == 0 || to == have || !is_ram(to, 4) || holder == 0 || !is_ram(state::spine(mem, obj, config, i), 12) {
                continue;
            }
            if self.left.get(i) == Some(&to) && now < self.left_until[i] {
                continue;
            }
            // Scenes are each player's own (a leader whose boss started over would pull this one back into its intro), but for those it is
            // taken into: the leader's power-ups and defeat, what a hit of this player asked for, and an entrance that is only an
            // animation, for a boss that has not begun its fight here.
            let entering = self.first_nerves.get(i) == Some(&have) || config.demos.contains(&have);
            let to = missed_entrance(config, have, self.first_nerves.get(i) == Some(&have), to);
            let entrance = entering && scenes::is_quiet(config, to, self.near);
            if config.demos.contains(&to) && !config.follow.contains(&to) && !self.learned.contains(&to) && !entrance {
                continue;
            }
            let start = config.starts.iter().find(|&&(nerve, _)| nerve == to);
            plan.calls.push(match start {
                Some(&(_, function)) => Call::Start { state: holder, function },
                None => Call::SetNerve { holder, nerve: to, state: state::is_state(config, i) },
            });
        }
    }

    /// Its parts down or up as the leader's are: this boss skipped its intro, which puts parts on and takes others away.
    fn take_parts(&self, mem: Mem, obj: u32, plan: &mut Plan) {
        let (config, Some(want)) = (self.config, &self.want) else { return };
        let have = state::parts_down(mem, obj, config);
        for (i, path) in config.parts.iter().enumerate().take(state::MOST_PARTS) {
            let part = state::object(mem, obj, path);
            let down = want.parts >> i & 1 != 0;
            if down != (have >> i & 1 != 0) && is_ram(part, 4) {
                plan.calls.push(Call::Virtual { actor: part, slot: if down { VT_KILL } else { VT_APPEAR } });
            }
        }
    }

    /// Its place eased towards the leader's, carried on at the leader's speed since, and the rest as the leader has it.
    fn ease_towards_target(&mut self, mem: Mem, obj: u32, now: u64) {
        let Some(target) = self.target.as_ref().filter(|t| t.words.len() >= 2 * 3) else { return };
        if actor::is_dead(mem, obj) {
            return;
        }
        let ahead = now.saturating_sub(target.at).min(MOST_AHEAD) as f32;
        let shown = self.shown.get_or_insert_with(|| actor::position(mem, obj));
        for i in 0..3 {
            let want = f32::from_bits(target.words[i]) + target.velocity[i] * ahead;
            shown[i] = if (want - shown[i]).abs() > JUMP { want } else { shown[i] + (want - shown[i]) * EASE };
        }
        let shown = *shown;
        put_words(mem, obj, self.config, &target.words);
        put_place(mem, obj, self.config, shown);
    }
}

/// The nerve a boss takes from the leader's: its entrance first, if it still waits (`waiting`) and the leader's fight has begun.
fn missed_entrance(config: &Config, have: u32, waiting: bool, to: u32) -> u32 {
    match config.entrance {
        Some(entrance) if waiting && config.demos.contains(&have) && !config.follow.contains(&to) && config.over != Some(to) => entrance,
        _ => to,
    }
}

/// The leader's new nerve, when it is the next step of a scene this player's boss played out already, else none.
fn still_behind(config: &Config, left_until: u64, leaders: u32) -> u32 {
    if left_until == u64::MAX && config.demos.contains(&leaders) { leaders } else { 0 }
}

/// Where a boss is and how it is turned, then its listed fields: what the leader tells of its move.
fn move_words(mem: Mem, obj: u32, config: &Config) -> Vec<u32> {
    let mut words: Vec<u32> = (0..6).map(|i| mem.r32(obj + POSITION + i * 4)).collect();
    for f in config.sync.iter().chain(&config.hp) {
        let at = state::field(mem, obj, f);
        if f.bytes < 4 {
            words.push(if at != 0 { state::read_number(mem, at, f.bytes) as u32 } else { 0 });
        } else {
            words.extend((0..f.bytes / 4).map(|i| if at != 0 { mem.r32(at + i * 4) } else { 0 }));
        }
    }
    words.truncate(MOST_MOVE_WORDS);
    words
}

/// Puts what the leader told of the boss's turn and its fields on this one.
fn put_words(mem: Mem, obj: u32, config: &Config, words: &[u32]) {
    let mut next = 3;
    let mut take = |count: usize| {
        let part = words.get(next..(next + count).min(words.len())).unwrap_or(&[]);
        next += count;
        part
    };
    for (i, &word) in take(3).iter().enumerate() {
        mem.w32(obj + ROTATION + i as u32 * 4, word);
    }
    for f in config.sync.iter().chain(&config.hp) {
        let at = state::field(mem, obj, f);
        if f.bytes >= 4 {
            for (i, &word) in take(f.bytes as usize / 4).iter().enumerate() {
                if at != 0 {
                    mem.w32(at + i as u32 * 4, word);
                }
            }
        } else if let Some(&word) = take(1).first().filter(|_| at != 0) {
            state::write_number(mem, at, f.bytes, word as i32);
        }
    }
}

/// Puts a boss there, and its own base matrix if it has one: Major Burrows is drawn by it.
fn put_place(mem: Mem, obj: u32, config: &Config, place: [f32; 3]) {
    place.iter().enumerate().for_each(|(i, &v)| mem.wf32(obj + POSITION + i as u32 * 4, v));
    for f in config.sync.iter().filter(|f| f.bytes == MATRIX_SIZE) {
        let matrix = state::field(mem, obj, f);
        if matrix != 0 {
            MATRIX_PLACE.iter().zip(place).for_each(|(&at, v)| mem.wf32(matrix + at, v));
        }
    }
}

/// A followed boss is drawn where it is shown, whatever its own code did with it this frame.
#[unsafe(no_mangle)]
pub fn hle_world_boss_calc_anim(c: &mut Cpu) {
    if super::super::lead::is_elsewhere() && OBJECTS.may_hold(c.r[3]) {
        put_shown(c.mem, c.r[3]);
    }
    orig_fn_80237730(c);
}

fn put_shown(mem: Mem, obj: u32) {
    super::super::with(|w| {
        let Some(boss) = w.bosses.list.get_mut(&obj) else { return };
        let Some(shown) = boss.shown.filter(|_| boss.target.as_ref().is_some_and(|t| t.words.len() >= 2 * 3)) else { return };
        if actor::is_dead(mem, obj) {
            return;
        }
        // In one of its scenes it stays where the scene put it, which sets its camera: it is eased again from there.
        if boss.in_scene(mem, obj) {
            boss.shown = None;
            return;
        }
        put_place(mem, obj, boss.config, shown);
    });
}

/// The trail is measured to where the boss is but laid where his model is, which stays behind while he is out of this player's view:
/// every frame would lay a piece on that same spot.
#[unsafe(no_mangle)]
pub fn hle_world_hill_move(c: &mut Cpu) {
    let digger = c.mem.r32(c.r[3] + HILL_DIGGER);
    if super::super::lead::is_elsewhere() && OBJECTS.may_hold(digger) {
        bring_model(c.mem, digger);
    }
    orig_fn_801d0830(c);
}

/// Puts a boss's model where its own base matrix is.
fn bring_model(mem: Mem, obj: u32) {
    let Some(model) = model_of(mem, obj) else { return };
    super::super::with(|w| {
        let Some(boss) = w.bosses.list.get(&obj) else { return };
        for f in boss.config.sync.iter().filter(|f| f.bytes == MATRIX_SIZE) {
            let matrix = state::field(mem, obj, f);
            if matrix != 0 {
                (0..MATRIX_SIZE).step_by(4).for_each(|at| mem.w32(model + MODEL_BASE_MATRIX + at, mem.r32(matrix + at)));
            }
        }
    });
}

/// Fiery Dino Piranha's tail catches fire and goes out as the leader's does. Her own fight here asks for it every frame until its nerve
/// has changed, each time with its sound.
#[unsafe(no_mangle)]
pub fn hle_world_dino_fire(c: &mut Cpu) {
    if !is_followed_state(c.mem, c.r[3]) {
        orig_fn_800b46f0(c);
    }
}

#[unsafe(no_mangle)]
pub fn hle_world_dino_cool(c: &mut Cpu) {
    if !is_followed_state(c.mem, c.r[3]) {
        orig_fn_800b47c0(c);
    }
}

/// Whether a state changes nerve only as the leader's does.
fn is_followed_state(mem: Mem, holder: u32) -> bool {
    !super::super::applying() && SPINES.may_hold(state::state_spine(mem, holder))
}

/// A scene's wait for its boss's action to end never ended for a guest whose boss's animation stood still (a hidden model's does): the
/// guest stayed on the scene's camera. A boss in a scene whose animation did not move for twelve seconds counts its action as ended.
#[unsafe(no_mangle)]
pub fn hle_world_boss_action_end(c: &mut Cpu) {
    if super::super::lead::is_elsewhere() && OBJECTS.may_hold(c.r[3]) && stalled(c.mem, c.r[3]) {
        c.r[3] = 1;
        return;
    }
    if let Some(ended) = crate::yoshi::motions::has_ended(c.mem, c.r[3]) {
        c.r[3] = ended.into();
        return;
    }
    orig_fn_80008cd0(c);
}

fn stalled(mem: Mem, obj: u32) -> bool {
    let now = warp::frame();
    super::super::with(|w| {
        let Some(boss) = w.bosses.list.get_mut(&obj) else { return false };
        if !boss.in_scene(mem, obj) {
            boss.scene_since = 0;
            return false;
        }
        if boss.scene_since == 0 {
            boss.scene_since = now;
        }
        if let Some(frame) = animation_frame(mem, obj).filter(|&frame| frame != boss.scene_frame) {
            (boss.scene_frame, boss.scene_since) = (frame, now);
        }
        now - boss.scene_since >= STALLED_FRAMES
    })
}

/// The frame the actor's animation is at, when it has one.
fn animation_frame(mem: Mem, obj: u32) -> Option<u32> {
    let manager = mem.r32(obj + actor::MODEL_MANAGER);
    let player = if manager != 0 && is_ram(manager + MANAGER_ANIMATION, 4) { mem.r32(manager + MANAGER_ANIMATION) } else { 0 };
    if player == 0 || !is_ram(player + ANIMATION_PLAYING, 1) {
        return None;
    }
    let frame = player + ANIMATION_CONTROLLERS + u32::from(mem.r8(player + ANIMATION_PLAYING)) * CONTROLLER_SIZE + CONTROLLER_FRAME;
    is_ram(frame, 4).then(|| mem.r32(frame))
}

/// Digga-Leg's group of actors brings back the first dead one of them, and sets his fight off as the last live one goes. With none
/// dead it reads the rail of an actor that is not there. His own game never asks so, but on a guest the nerve that does is the leader's,
/// and the guest's group is not the leader's: with none dead, nothing is done.
#[unsafe(no_mangle)]
pub fn hle_world_two_legs_group(c: &mut Cpu) {
    if crate::coop::active() && is_group_alive(c.mem, c.r[3]) {
        return;
    }
    orig_fn_80107020(c);
}

/// Where that group, one of Digga-Leg's own making, keeps the list of its actors and their number.
const LEGS_ACTORS: u32 = 0x10;
const LEGS_COUNT: u32 = 0x14;

fn is_group_alive(mem: Mem, group: u32) -> bool {
    is_ram(group + LEGS_COUNT, 4)
        && state::listed(mem, group + LEGS_ACTORS, group + LEGS_COUNT).into_iter().all(|one| one != 0 && is_ram(one + actor::DEAD, 1) && !actor::is_dead(mem, one))
}

#[cfg(test)]
mod tests {
    use super::super::table::named;
    use super::*;
    use sb4_code::at;

    #[test]
    fn a_scene_played_out_does_not_start_over_while_the_leader_is_in_it() {
        let burrows = named("Dodoryu").unwrap();
        let (step, fight) = (at(0x807D_1418), at(0x807D_1420));
        assert_eq!(still_behind(burrows, u64::MAX, step), step, "the leader's next step");
        assert_eq!(still_behind(burrows, u64::MAX, fight), 0, "the leader is out of it");
        assert_eq!(still_behind(burrows, 100, step), 0, "a scene of its own to be taken into");
    }

    #[test]
    fn a_boss_met_mid_fight_plays_its_entrance_first() {
        let kaliente = named("OtaKing").unwrap();
        let (waits, appears, throws, falls) = (at(0x807D_19A8), at(0x807D_19AC), at(0x807D_19B8), at(0x807D_19D0));
        assert_eq!(missed_entrance(kaliente, waits, true, throws), appears);
        assert_eq!(missed_entrance(kaliente, appears, false, throws), throws, "it has played");
        assert_eq!(missed_entrance(kaliente, waits, true, falls), falls, "falls as this player arrives");
        assert_eq!(missed_entrance(kaliente, waits, true, at(0x807D_19D4)), at(0x807D_19D4), "beaten already");
        let burrows = named("Dodoryu").unwrap();
        assert_eq!(missed_entrance(burrows, waits, true, throws), throws, "ready without it");
    }
}
