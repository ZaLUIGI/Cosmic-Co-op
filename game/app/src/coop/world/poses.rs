//! Moving enemies and the shots of launchers. Each is run by one player's game, the nearest to it that has it in view (the driver),
//! which tells where it is about twenty times a second; the other players' games show it there, a little behind, between two of those
//! poses, and take its nerve from the driver's.

use sb4_code::at;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::actor::{self, MATRIX_SIZE, MODEL_BASE_MATRIX, MODEL_MANAGER, SPINE, SPINE_NERVE, VELOCITY};
use super::events::{MOST_POSES, Pose, WorldEvent};
use super::placed::{Kind, Placed, Tracked};
use super::rotation::{self, Quaternion};
use super::super::{MOST_PLAYERS, active};
use super::{applying, bosses, deaths, lead, mandibug, send_fast, while_applying, with};
use crate::coop::puppet::{call, is_ram, model_of};
use crate::warp;

unsafe extern "Rust" {
    /// `ModelManager::calcAnim`, `Spine::setNerve`, `LiveActor::receiveMessage`, `HomingKiller::receiveOtherMsg`,
    /// `LiveActor::makeActorAppeared` and `KameckBeam::requestShootToPlayerCenter`.
    safe fn orig_fn_8023b5c0(c: &mut Cpu);
    safe fn orig_fn_80243230(c: &mut Cpu);
    safe fn orig_fn_80237830(c: &mut Cpu);
    safe fn orig_fn_80195e30(c: &mut Cpu);
    safe fn orig_fn_80237430(c: &mut Cpu);
    safe fn orig_fn_801a7270(c: &mut Cpu);
    /// `fn_80211660(spiny)`: counts down what a Spiny of King Lakitu's has left to live, and kills it at the end.
    safe fn orig_fn_80211660(c: &mut Cpu);
    /// `LiveActor::setNerve(this, nerve)`, `MR::hideModel(actor)` and `MR::showModel(actor)`.
    safe fn fn_80237980(c: &mut Cpu);
    safe fn fn_80034350(c: &mut Cpu);
    safe fn fn_800342c0(c: &mut Cpu);
    /// `MR::isCurrentRushRockMario()`: this player rolls as a rock.
    safe fn fn_800511a0(c: &mut Cpu);
}

/// No player drives it.
pub const NO_DRIVER: u8 = u8::MAX;
/// How long a driver's word holds, in frames, and a Yoshi's, who holds a Bullet Bill in his mouth.
const DRIVER_FRAMES: u64 = 120;
const YOSHI_FRAMES: u64 = 240;
/// How many poses of one driver are kept, and how far behind the newest one an enemy or a shot is shown, in frames.
const MOST_KEPT: usize = 12;
const BEHIND_ENEMY: f64 = 7.0;
const BEHIND_SHOT: f64 = 5.0;
/// The frames between two poses sent of an enemy and of a shot, and the most between two of one that stands still.
const EVERY_ENEMY: u64 = 3;
const EVERY_SHOT: u64 = 2;
const STILL_FRAMES: u64 = 60;
/// A pose is worth telling when it moved this far (squared) or turned this much (the likeness of the two turns).
const MOVED_SQUARED: f32 = 4.0;
const TURNED: f32 = 0.99985;
/// The frames a hit of this player's own game keeps its decision about an enemy, and a Yoshi's.
const HOLD_HIT: u64 = 90;
const HOLD_YOSHI: u64 = 240;
/// How far a boss's leader says it is from what the boss threw: a player who hit it says less than nothing, one less with each hit, and
/// has it until the next one.
const LEADERS_DISTANCE: f32 = 1.0;
/// Thwomps rise and fall whoever is near. Handed over in mid move they would start it anew, so everyone is as far from them and the
/// driver stays.
const MINDS_NO_ONE: [&str; 2] = ["Dossun", "DossunBig"];
const SAME_DISTANCE: f32 = 1.0;
/// A followed thing moves slower than this (squared) only when it stands.
const STANDS_SQUARED: f32 = 1.0;
/// A sensor's actor.
const SENSOR_ACTOR: u32 = 0x24;
/// The frames a followed enemy's own nerve changes are held back after it was last shown.
const SHOWN_FOR: u64 = 2;

/// A Bullet Bill's nerves: chasing, and in a Yoshi's tongue, his mouth, and flying out of it.
const KILLER_CHASE_START: u32 = at(0x807D_2634);
const KILLER_CHASE: u32 = at(0x807D_2638);
const KILLER_TONGUE: u32 = at(0x807D_2648);
const KILLER_EATEN: u32 = at(0x807D_264C);
const KILLER_SPAT: u32 = at(0x807D_2650);
/// The nerves of a crab, a Koopa and a Spiny that a Yoshi has swallowed. The last two may be spat out again.
const CRAB_EATEN: u32 = at(0x807D_2894);
const KOOPA_EATEN: u32 = at(0x807D_2CDC);
const SPINY_EATEN: u32 = at(0x807D_33B8);
/// Those of a Spiny caught by a Yoshi's tongue, pulled in by it and flying out of his mouth, and of one in flight from a Lakitu.
const SPINY_CAUGHT: u32 = at(0x807D_33B0);
const SPINY_PULLED: u32 = at(0x807D_33B4);
const SPINY_SPAT: u32 = at(0x807D_33BC);
const SPINY_THROWN: u32 = at(0x807D_3364);
/// A Spiny's second model, the ball it is in while thrown, licked up and spat out.
const SPINY_BALL: u32 = 0x90;
/// The frames a Spiny of King Lakitu's has left to live, and how many his throw gives it.
const SPINY_LIFE: u32 = 0xBC;
const SPINY_LIFETIME: u32 = 0x294;
/// The spiky pins, up only while a player rolls at them as a rock, and their nerves on the way down and once under the floor.
const PIN: &str = "Togepin";
const PIN_HIDES: u32 = at(0x807D_4608);
const PIN_HIDDEN: u32 = at(0x807D_460C);
/// Those of a snowman (`SnowMound`) while it melts away and once it is gone.
const SNOW_HIDES: u32 = at(0x807D_43F0);
const SNOW_HIDDEN: u32 = at(0x807D_43F4);
/// A spin is near: a Boo with a bomb is caught by it.
const SPIN_NEAR: u32 = 0x3C;
/// Yoshi's messages to an enemy, from the tongue's start to the end of the meal.
const YOSHI_MESSAGES: std::ops::RangeInclusive<u32> = 0xF8..=0xFC;

/// Whether a message is a hit of this player's own: a spin, a stomp, a ground pound, a thrown shell, what a Yoshi spits, fire, ice,
/// the Rainbow Star, a Star Bit, the drill, a rolling rock or snowball, the Co-Star Luma, or a dashing Yoshi.
fn is_own_hit(message: u32) -> bool {
    matches!(message, 1..=8 | 0xB | 0xD..=0x13 | 0xF7)
}

fn killer_chasing(nerve: u32) -> bool {
    nerve == KILLER_CHASE_START || nerve == KILLER_CHASE
}

fn killer_in_yoshi(nerve: u32) -> bool {
    matches!(nerve, KILLER_TONGUE | KILLER_EATEN | KILLER_SPAT)
}

fn enemy_eaten(nerve: u32) -> bool {
    matches!(nerve, CRAB_EATEN | KOOPA_EATEN | SPINY_EATEN)
}

/// Whether a driver's Yoshi has this enemy: whoever is nearer, it stays his until it is out and done.
fn in_yoshi(nerve: u32) -> bool {
    enemy_eaten(nerve) || matches!(nerve, SPINY_CAUGHT | SPINY_PULLED | SPINY_SPAT)
}

/// The nerve to put a followed enemy in for its driver's: one put in its hidden nerve without going there would still stand there.
fn nerve_to_show(told: u32, current: u32) -> u32 {
    match told {
        PIN_HIDDEN if current != told => PIN_HIDES,
        SNOW_HIDDEN if current != told => SNOW_HIDES,
        _ => told,
    }
}

/// Whether the model goes or comes back between two nerves of a driver's enemy: the message that hides it reaches only his game.
fn hides(from: u32, to: u32) -> Option<bool> {
    if enemy_eaten(to) {
        Some(true)
    } else {
        matches!(from, KOOPA_EATEN | SPINY_EATEN).then_some(false)
    }
}

/// This player's id, for the hooks that run hundreds of times a frame.
static LOCAL: AtomicU8 = AtomicU8::new(NO_DRIVER);

pub(super) fn local_player() -> u8 {
    LOCAL.load(Ordering::Acquire)
}

/// A set of addresses the hooks ask about before they lock anything: some may be a false yes, none is a false no.
pub(super) struct Filter([AtomicU64; 64]);

impl Filter {
    pub(super) const fn new() -> Filter {
        Filter([const { AtomicU64::new(0) }; 64])
    }

    fn place(addr: u32) -> (usize, u64) {
        let bit = (addr >> 3) as usize % (64 * 64);
        (bit / 64, 1 << (bit % 64))
    }

    pub(super) fn add(&self, addr: u32) {
        let (word, mask) = Filter::place(addr);
        self.0[word].fetch_or(mask, Ordering::Relaxed);
    }

    pub(super) fn may_hold(&self, addr: u32) -> bool {
        let (word, mask) = Filter::place(addr);
        self.0[word].load(Ordering::Relaxed) & mask != 0
    }

    pub(super) fn clear(&self) {
        self.0.iter().for_each(|word| word.store(0, Ordering::Relaxed));
    }
}

/// The spines and model managers of the enemies that are followed.
static SPINES: Filter = Filter::new();
static MODELS: Filter = Filter::new();

/// A pose as it is shown: when (on this player's clock), where, turned how, and in which nerve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Followed {
    pub at: f64,
    pub position: [f32; 3],
    pub rotation: Quaternion,
    pub nerve: u32,
}

impl Default for Followed {
    fn default() -> Self {
        Followed { at: 0.0, position: [0.0; 3], rotation: rotation::NONE, nerve: 0 }
    }
}

/// What a moving enemy or shot has of the players who drive it: who, the poses to show, and what this player last told of it.
pub struct Drive {
    pub driver: u8,
    /// The driver's distance to it as it last said, and the frame until which its word holds.
    pub distance: f32,
    pub until: u64,
    /// Until which frame a hit of this player's game decides it on its own.
    pub hold_until: u64,
    /// Until which frame this player's game runs an enemy he hit, whoever is nearer: the others see it go too.
    pub struck_until: u64,
    pub poses: VecDeque<Followed>,
    pub nerve_in: u32,
    /// A Bullet Bill that this player's Yoshi has: only this game runs it.
    pub yoshi_own: bool,
    pub driver_nerve: u32,
    /// The nerve its own game last wanted while it followed, or 0: many ask for it in one exact frame only, so it is gone to
    /// when this player's game runs it again.
    pub held_back: u32,
    /// The pose put on it in this frame, and the last frame one was.
    pub shown: Option<Followed>,
    pub shown_at: u64,
    /// How fast it last moved as it was shown, in units a frame.
    pub speed: [f32; 3],
    pub sent: Sent,
}

/// What this player last told of an enemy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sent {
    pub position: [f32; 3],
    pub rotation: Quaternion,
    pub nerve: u32,
    pub at: u64,
}

impl Default for Drive {
    fn default() -> Self {
        Drive {
            driver: NO_DRIVER,
            distance: 0.0,
            until: 0,
            hold_until: 0,
            struck_until: 0,
            poses: VecDeque::new(),
            nerve_in: 0,
            yoshi_own: false,
            driver_nerve: 0,
            held_back: 0,
            shown: None,
            shown_at: 0,
            speed: [0.0; 3],
            sent: Sent { position: [0.0; 3], rotation: rotation::NONE, nerve: 0, at: 0 },
        }
    }
}

/// Whether a pose from `from`, `distance` away from the enemy, takes it over from its driver: a nearer one does below 0.8 of the
/// driver's distance, or at about the same distance with a lower id.
fn leads(valid: bool, driver: u8, driver_distance: f32, from: u8, distance: f32) -> bool {
    !valid || from == driver || distance < driver_distance * 0.8 || (distance < driver_distance * 1.25 && from < driver)
}

/// Whether a word on what a boss threw counts: the player who hit it last has it, the lower id of two who did at once.
fn minion_leads(valid: bool, driver: u8, driver_distance: f32, from: u8, distance: f32) -> bool {
    !valid || from == driver || distance < driver_distance || (distance == driver_distance && from < driver)
}

/// A shot whose driver makes it chase or takes it in a Yoshi's mouth is not taken over by a nearer player, its aim would snap: only
/// another one doing the same with a lower id does, and one doing it takes it from one that does not.
fn shot_leads(own: u32, incoming: u32, from: u8, driver: u8, nearer: bool) -> bool {
    if killer_in_yoshi(own) {
        killer_in_yoshi(incoming) && from < driver
    } else if killer_in_yoshi(incoming) {
        true
    } else if killer_chasing(own) {
        killer_chasing(incoming) && from < driver
    } else if killer_chasing(incoming) {
        true
    } else {
        nearer
    }
}

impl Drive {
    /// Takes in a pose from `from`, who says it is `distance` from the enemy. `own_nerve` is the nerve of the driver's enemy as known here.
    fn hear(&mut self, kind: Kind, now: u64, from: u8, distance: f32, pose: Followed, own_nerve: u32) {
        let valid = self.driver != NO_DRIVER && now <= self.until;
        let mut take = leads(valid, self.driver, self.distance, from, distance);
        if kind == Kind::Shot && valid && from != self.driver {
            take = shot_leads(own_nerve, pose.nerve, from, self.driver, take);
        }
        if matches!(kind, Kind::Enemy | Kind::Thrown) && valid && from != self.driver {
            take = !in_yoshi(own_nerve) && (take || in_yoshi(pose.nerve));
        }
        if kind == Kind::Minion {
            take = minion_leads(valid, self.driver, self.distance, from, distance);
        }
        if take {
            if self.driver != from {
                self.poses.clear();
            }
            (self.driver, self.distance, self.until) = (from, distance, now + DRIVER_FRAMES);
        }
        if from == self.driver {
            self.driver_nerve = pose.nerve;
        }
        if from != self.driver || self.poses.back().is_some_and(|last| pose.at <= last.at) {
            return;
        }
        self.poses.push_back(pose);
        if self.poses.len() > MOST_KEPT {
            self.poses.pop_front();
        }
    }

    /// This player's own game runs it from now on, with nothing of the others' to follow.
    fn take_over(&mut self, distance: f32, now: u64) {
        let me = LOCAL.load(Ordering::Acquire);
        if self.driver != me {
            self.poses.clear();
            self.sent.at = 0;
            // Whom the last driver swallowed is hidden here until his nerve changes.
            if !enemy_eaten(self.nerve_in) {
                self.nerve_in = 0;
            }
        }
        (self.driver, self.distance, self.until) = (me, distance, now + DRIVER_FRAMES);
    }
}

/// Where the sender's frames and this player's differ, kept by the smallest the difference has been: a late pose only moves it a
/// little, an early one sets it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    offset: f64,
    set: bool,
}

const CLOCK_CREEP: f64 = 0.02;
const CLOCK_RESET: f64 = 600.0;

impl Clock {
    /// A pose sent at frame `tick` arrived at frame `now`: the sender's frames on this player's clock add the result.
    pub fn update(&mut self, now: u64, tick: u32) -> f64 {
        let seen = now as f64 - f64::from(tick);
        if !self.set || seen < self.offset || seen > self.offset + CLOCK_RESET {
            (self.offset, self.set) = (seen, true);
        } else {
            self.offset += CLOCK_CREEP;
        }
        self.offset
    }
}

/// What the followed enemies need besides what each carries: the players' clocks, and which enemy a model or a spine belongs to.
#[derive(Default)]
pub struct Follow {
    clocks: [Clock; MOST_PLAYERS],
    by_model: HashMap<u32, u32>,
    driven: HashMap<u32, u32>,
}

impl Follow {
    /// A new scene: its enemies are other actors. The clocks stay, they are about the players.
    pub fn new_scene(&mut self) {
        self.by_model.clear();
        self.driven.clear();
        MODELS.clear();
        SPINES.clear();
    }
}

/// Takes in the poses another player sent of the enemies of this stage.
pub fn receive(placed: &mut Placed, follow: &mut Follow, mem: Mem, from: u8, tick: u32, poses: &[Pose]) {
    let Some(clock) = follow.clocks.get_mut(usize::from(from)) else { return };
    let now = warp::frame();
    let offset = clock.update(now, tick);
    let me = LOCAL.load(Ordering::Acquire);
    for pose in poses {
        if !actor::is_nerve(mem, pose.nerve) || pose.position().iter().any(|v| !v.is_finite()) {
            continue;
        }
        let Some(addr) = placed.actor(pose.id) else { continue };
        let Some(t) = placed.actors.get_mut(&addr) else { continue };
        let followed = Followed {
            at: f64::from(tick) + offset,
            position: pose.position(),
            rotation: rotation::unpack(pose.rotation),
            nerve: pose.nerve,
        };
        let own_nerve = if t.drive.driver == me { actor::spine_nerve(mem, mem.r32(addr + SPINE)) } else { t.drive.driver_nerve };
        t.drive.hear(t.kind, now, from, f32::from_bits(pose.distance), followed, own_nerve);
    }
}

/// Where an actor's model is placed, when it has one.
fn base_matrix(mem: Mem, actor: u32) -> Option<u32> {
    let matrix = model_of(mem, actor)? + MODEL_BASE_MATRIX;
    is_ram(matrix, MATRIX_SIZE).then_some(matrix)
}

fn read_turn(mem: Mem, matrix: u32) -> Quaternion {
    let m = std::array::from_fn(|i| std::array::from_fn(|j| mem.rf32(matrix + (i as u32 * 4 + j as u32) * 4)));
    rotation::from_matrix(m)
}

/// Whether what is told of an enemy again is worth sending: it moved or turned, changed nerve, or has not been told for a second.
fn worth_sending(moved_squared: f32, likeness: f32, same_nerve: bool, since: u64) -> bool {
    moved_squared >= MOVED_SQUARED || likeness <= TURNED || !same_nerve || since >= STILL_FRAMES
}

/// The pose to show at `at`: between the two poses it lies between, the older ones dropped.
fn pose_at(poses: &mut VecDeque<Followed>, at: f64) -> Followed {
    while poses.len() > 2 && poses[1].at <= at {
        poses.pop_front();
    }
    let mut pose = poses[0];
    if let Some(&next) = poses.get(1).filter(|_| at > pose.at) {
        let f = ((at - pose.at) / (next.at - pose.at).max(1e-3)).min(1.0) as f32;
        pose.rotation = rotation::blend(pose.rotation, next.rotation, f);
        for i in 0..3 {
            pose.position[i] += (next.position[i] - pose.position[i]) * f;
        }
        if f >= 1.0 {
            pose.nerve = next.nerve;
        }
    }
    pose
}

/// Whether an actor of this kind is run by one player's game and shown where it is in the others'.
fn is_moving(kind: Kind) -> bool {
    matches!(kind, Kind::Enemy | Kind::Shot | Kind::Thrown | Kind::Minion)
}

/// What a frame asks of the game after the enemies were looked at, done with nothing locked.
enum Call {
    SetNerve { actor: u32, nerve: u32 },
    HideModel { actor: u32 },
    ShowModel { actor: u32 },
    Kill { actor: u32 },
}

struct Step {
    mem: Mem,
    me: u8,
    now: u64,
    mario: [f32; 3],
    rolls: bool,
    sends: Vec<Pose>,
    calls: Vec<Call>,
}

/// Once a frame: who leads the stage, then each enemy and shot, told if this player's game runs it and shown as the driver's if not.
pub(super) fn frame(c: &mut Cpu, stage: u32, mario: u32) {
    let Some((me, others)) = lead::presences(stage) else { return };
    LOCAL.store(me, Ordering::Release);
    let mem = c.mem;
    let now = warp::frame();
    let rolls = stage != 0 && call(c, fn_800511a0, &[]) & 0xFF != 0;
    let mut step = Step { mem, me, now, mario: actor::position(mem, mario), rolls, sends: Vec::new(), calls: Vec::new() };
    with(|w| {
        w.lead.update(me, stage != 0, now > w.stage_since + lead::SETTLE_FRAMES, &others);
        if stage == 0 {
            return;
        }
        for (&obj, t) in w.placed.actors.iter_mut() {
            step.look(&mut w.follow, obj, t);
        }
    });
    for batch in step.sends.chunks(MOST_POSES) {
        send_fast(WorldEvent::Poses { tick: now as u32, poses: batch.to_vec() });
    }
    while_applying(|| {
        for queued in step.calls {
            match queued {
                Call::SetNerve { actor, nerve } => {
                    call(c, fn_80237980, &[actor, nerve]);
                }
                Call::HideModel { actor } => {
                    call(c, fn_80034350, &[actor]);
                }
                Call::ShowModel { actor } => {
                    call(c, fn_800342c0, &[actor]);
                }
                Call::Kill { actor } => deaths::kill(c, actor),
            }
        }
    });
}

impl Step {
    fn look(&mut self, follow: &mut Follow, obj: u32, t: &mut Tracked) {
        let mem = self.mem;
        t.drive.shown = None;
        if !is_moving(t.kind) || !actor::has_nerve(mem, obj) {
            return;
        }
        if actor::is_dead(mem, obj) {
            if t.kind == Kind::Minion {
                t.drive = Drive::default();
            }
            return;
        }
        if t.kind == Kind::Minion {
            self.look_at_minion(follow, obj, t);
            return;
        }
        if mandibug::is_in_scene(mem, obj) {
            t.drive = Drive { hold_until: self.now + SHOWN_FOR + 1, ..Drive::default() };
            return;
        }
        let spine = mem.r32(obj + SPINE);
        let clipped = actor::is_clipped(mem, obj);
        // The nearest player with it in view drives it, so it reacts to whoever is next to it.
        let minds_no_one = MINDS_NO_ONE.contains(&t.name.as_str());
        let distance = if minds_no_one {
            SAME_DISTANCE
        } else if (self.rolls && t.name == PIN) || self.now < t.drive.struck_until {
            0.0
        } else {
            actor::distance(actor::position(mem, obj), self.mario)
        };
        let (now, me) = (self.now, self.me);
        let d = &mut t.drive;
        if d.driver == me && clipped && now >= d.struck_until {
            d.driver = NO_DRIVER;
        }
        if d.yoshi_own && !killer_in_yoshi(mem.r32(spine + SPINE_NERVE)) {
            d.yoshi_own = false;
        }
        if d.yoshi_own {
            d.take_over(0.0, now);
        }
        let valid = d.driver != NO_DRIVER && now <= d.until;
        let chased = t.kind == Kind::Shot && valid && d.driver != me && (killer_chasing(d.driver_nerve) || killer_in_yoshi(d.driver_nerve));
        let eaten = t.kind != Kind::Shot && valid && in_yoshi(d.driver_nerve);
        if !clipped && (!valid || d.driver == me || (!chased && !eaten && distance < d.distance * 0.8)) {
            if d.driver_nerve == SPINY_THROWN {
                self.give_speed_back(obj, d);
            }
            d.take_over(distance, now);
        }
        if d.driver == me {
            let nerve = std::mem::take(&mut d.held_back);
            if nerve != 0 && !clipped {
                self.calls.push(Call::SetNerve { actor: obj, nerve });
            }
            self.tell(obj, spine, t, distance);
        } else if valid {
            self.show(follow, obj, spine, t);
        }
    }

    /// What a boss threw or called up stays with the leader's game, near or far, until a player hits it: his game knows where it goes.
    fn look_at_minion(&mut self, follow: &mut Follow, obj: u32, t: &mut Tracked) {
        let (now, me) = (self.now, self.me);
        let d = &mut t.drive;
        let valid = d.driver != NO_DRIVER && now <= d.until;
        if valid && d.driver == me && d.distance < 0.0 {
            d.take_over(d.distance, now);
        } else if !lead::is_elsewhere() && (!valid || d.driver == me) {
            self.give_speed_back(obj, d);
            d.take_over(LEADERS_DISTANCE, now);
        }
        let distance = d.distance;
        let spine = self.mem.r32(obj + SPINE);
        if d.driver == me {
            self.tell(obj, spine, t, distance);
        } else if valid {
            self.show(follow, obj, spine, t);
        }
    }

    /// The speed of one that was followed until now is gone here, and what is in flight never gets another.
    fn give_speed_back(&self, obj: u32, d: &Drive) {
        if d.driver != self.me && d.driver != NO_DRIVER {
            for i in 0..3u32 {
                self.mem.wf32(obj + VELOCITY + i * 4, d.speed[i as usize]);
            }
        }
    }

    /// This player's game runs it: its pose is told if it moved.
    fn tell(&mut self, obj: u32, spine: u32, t: &mut Tracked, distance: f32) {
        let mem = self.mem;
        let every = if t.kind == Kind::Enemy { EVERY_ENEMY } else { EVERY_SHOT };
        let sent = &mut t.drive.sent;
        if self.now.saturating_sub(sent.at) < every {
            return;
        }
        let position = actor::position(mem, obj);
        let rotation = base_matrix(mem, obj).map_or(rotation::NONE, |matrix| read_turn(mem, matrix));
        let nerve = mem.r32(spine + SPINE_NERVE);
        let moved: f32 = position.iter().zip(sent.position).map(|(a, b)| (a - b) * (a - b)).sum();
        if !worth_sending(moved, rotation::likeness(rotation, sent.rotation), nerve == sent.nerve, self.now.saturating_sub(sent.at)) {
            return;
        }
        *sent = Sent { position, rotation, nerve, at: self.now };
        let id = t.id;
        self.sends.push(Pose { id, pos: position.map(f32::to_bits), rotation: rotation::pack(rotation), nerve, distance: distance.to_bits() });
    }

    /// The driver's game runs it: it is shown where it was a little while ago, and put in the driver's nerve.
    fn show(&mut self, follow: &mut Follow, obj: u32, spine: u32, t: &mut Tracked) {
        let mem = self.mem;
        let d = &mut t.drive;
        if d.poses.is_empty() || self.now < d.hold_until {
            return;
        }
        let behind = if t.kind == Kind::Enemy { BEHIND_ENEMY } else { BEHIND_SHOT };
        let pose = pose_at(&mut d.poses, self.now as f64 - behind);
        // Left to its own game for a while, it may have gone on from the nerve it was last put in.
        if t.kind != Kind::Shot && self.now > d.shown_at + SHOWN_FOR && !enemy_eaten(d.nerve_in) {
            d.nerve_in = 0;
        }
        (d.shown, d.shown_at) = (Some(pose), self.now);
        let was = actor::position(mem, obj);
        let speed: [f32; 3] = std::array::from_fn(|i| pose.position[i] - was[i]);
        if speed.iter().map(|v| v * v).sum::<f32>() > STANDS_SQUARED {
            d.speed = speed;
        }
        for i in 0..3u32 {
            mem.wf32(obj + actor::POSITION + i * 4, pose.position[i as usize]);
            mem.w32(obj + VELOCITY + i * 4, 0);
        }
        let manager = mem.r32(obj + MODEL_MANAGER);
        follow.by_model.insert(manager, obj);
        MODELS.add(manager);
        let current = mem.r32(spine + SPINE_NERVE);
        if t.kind != Kind::Shot {
            follow.driven.insert(spine, obj);
            SPINES.add(spine);
            if pose.nerve != d.nerve_in {
                let before = std::mem::replace(&mut d.nerve_in, pose.nerve);
                d.held_back = 0;
                let nerve = nerve_to_show(pose.nerve, current);
                if nerve != current && is_ram(nerve, 4) {
                    self.calls.push(Call::SetNerve { actor: obj, nerve });
                }
                match hides(before, pose.nerve) {
                    Some(true) => self.calls.push(Call::HideModel { actor: obj }),
                    Some(false) => self.calls.push(Call::ShowModel { actor: obj }),
                    None => {}
                }
                if pose.nerve == SPINY_EATEN {
                    self.calls.push(Call::Kill { actor: mem.r32(obj + SPINY_BALL) });
                }
            }
            return;
        }
        // A Bullet Bill in its driver's Yoshi is in the same nerve here, hidden in his mouth, whatever its own game did.
        let in_yoshi = if killer_in_yoshi(pose.nerve) { pose.nerve } else { 0 };
        if in_yoshi != d.nerve_in {
            d.nerve_in = in_yoshi;
            if in_yoshi != 0 && in_yoshi != current {
                self.calls.push(Call::SetNerve { actor: obj, nerve: in_yoshi });
            }
            if in_yoshi == KILLER_EATEN {
                self.calls.push(Call::HideModel { actor: obj });
            }
        }
    }
}

/// The pose put on an enemy's model each time the game works out its animation: its turn and its place, made over the matrix the
/// game just made from its own.
#[unsafe(no_mangle)]
pub fn hle_world_model_calc_anim(c: &mut Cpu) {
    if MODELS.may_hold(c.r[3]) {
        put_pose_on_model(c.mem, c.r[3]);
    }
    orig_fn_8023b5c0(c);
}

fn put_pose_on_model(mem: Mem, manager: u32) {
    with(|w| {
        let followed = w.follow.by_model.get(&manager).and_then(|&obj| w.placed.actors.get(&obj).map(|t| (obj, t)));
        let Some((obj, pose, kind)) = followed.and_then(|(obj, t)| Some((obj, t.drive.shown?, t.kind))) else { return };
        let Some(matrix) = base_matrix(mem, obj) else { return };
        let turn = rotation::to_matrix(pose.rotation);
        for i in 0..3u32 {
            for j in 0..3u32 {
                mem.wf32(matrix + (i * 4 + j) * 4, turn[i as usize][j as usize]);
            }
            let (have, put) = (mem.rf32(obj + actor::POSITION + i * 4), matrix + (i * 4 + 3) * 4);
            // A coconut's own game moves its model only while it has a speed, and a followed one has none.
            let from = if kind == Kind::Minion { 0.0 } else { mem.rf32(put) - have };
            mem.wf32(put, pose.position[i as usize] + from);
            mem.wf32(obj + actor::POSITION + i * 4, pose.position[i as usize]);
        }
    });
}

/// A followed enemy's nerve is its driver's: what its own game would change meanwhile waits, except for a while after a hit of
/// this player's on it.
#[unsafe(no_mangle)]
pub fn hle_world_spine_set_nerve(c: &mut Cpu) {
    if SPINES.may_hold(c.r[3]) && !applying() && c.r[3] != STRUCK.load(Ordering::Acquire) && holds_back(c.r[3], c.r[4]) {
        return;
    }
    if bosses::SPINES.may_hold(c.r[3]) && !applying() && bosses::refuses_nerve(c.mem, c.r[3], c.r[4]) {
        return;
    }
    orig_fn_80243230(c);
}

fn holds_back(spine: u32, nerve: u32) -> bool {
    let now = warp::frame();
    with(|w| {
        let Some(t) = w.follow.driven.get(&spine).and_then(|obj| w.placed.actors.get_mut(obj)) else { return false };
        let follows = now <= t.drive.shown_at + SHOWN_FOR && now >= t.drive.hold_until;
        t.drive.held_back = if follows { nerve } else { 0 };
        follows
    })
}

/// The spine of what a boss threw while a hit of this player's reaches it, else 0: only its own answer says whether the hit counts.
static STRUCK: AtomicU32 = AtomicU32::new(0);

/// A hit of this player's on an enemy is decided by this player's game for a while, without the driver's poses.
#[unsafe(no_mangle)]
pub fn hle_world_receive_message(c: &mut Cpu) {
    let message = c.r[4];
    let yoshi = YOSHI_MESSAGES.contains(&message);
    let mut own_hit = None;
    if (yoshi || message == SPIN_NEAR || is_own_hit(message)) && active() && !applying() {
        if is_minion(c.r[3]) {
            strike_minion(c);
            return;
        }
        if message != SPIN_NEAR {
            own_hit = note_hit(c.mem, c.r[3], yoshi);
        }
    }
    if active() && !applying() && is_followed_minion(c.mem, c.r[5]) && bosses::is_boss(c.r[3]) {
        c.r[3] = 0;
        return;
    }
    let hit = if active() { bosses::begin_message(c) } else { bosses::Begin::Pass };
    if hit == bosses::Begin::Refused {
        return;
    }
    orig_fn_80237830(c);
    if let Some(hit) = own_hit {
        settle_hit(c.mem, hit, c.r[3] & 0xFF != 0);
    }
    if hit == bosses::Begin::Began {
        bosses::end_message(c.mem);
    }
}

/// Whether the sensor is of something a boss threw that another player's game runs: what it does to the boss is decided there.
fn is_followed_minion(mem: Mem, sensor: u32) -> bool {
    if !is_ram(sensor + SENSOR_ACTOR, 4) {
        return false;
    }
    let (sender, now, me) = (mem.r32(sensor + SENSOR_ACTOR), warp::frame(), LOCAL.load(Ordering::Acquire));
    let followed = |t: &Tracked| t.kind == Kind::Minion && t.drive.driver != NO_DRIVER && t.drive.driver != me && now <= t.drive.until;
    bosses::has_minions() && with(|w| w.placed.actors.get(&sender).is_some_and(followed))
}

fn is_minion(actor: u32) -> bool {
    bosses::has_minions() && with(|w| w.placed.actors.get(&actor).is_some_and(|t| t.kind == Kind::Minion))
}

/// A player's hit on what a boss threw: this player's game runs it from now on, if the hit did something to it.
fn strike_minion(c: &mut Cpu) {
    let (mem, minion) = (c.mem, c.r[3]);
    let spine = mem.r32(minion + SPINE);
    let before = (actor::spine_nerve(mem, spine), actor::is_dead(mem, minion));
    let outer = STRUCK.swap(spine, Ordering::AcqRel);
    orig_fn_80237830(c);
    STRUCK.store(outer, Ordering::Release);
    let (now, me) = (warp::frame(), LOCAL.load(Ordering::Acquire));
    if me == NO_DRIVER || (actor::spine_nerve(mem, spine), actor::is_dead(mem, minion)) == before {
        return;
    }
    with(|w| {
        if let Some(t) = w.placed.actors.get_mut(&minion) {
            t.drive.take_over(t.drive.distance.min(0.0) - 1.0, now);
            t.drive.shown_at = 0;
        }
    });
}

/// A hit of this player's on an enemy, while the enemy answers it: until when an earlier one held, and the nerve it found.
struct OwnHit {
    actor: u32,
    held_until: u64,
    nerve: u32,
}

/// A hit the enemy takes makes it this player's for a while; one that does nothing to it, as each frame's of a player who stands on
/// it, leaves it where it was.
fn settle_hit(mem: Mem, hit: OwnHit, taken: bool) {
    let now = warp::frame();
    let changed = actor::spine_nerve(mem, mem.r32(hit.actor + SPINE)) != hit.nerve || actor::is_dead(mem, hit.actor);
    with(|w| {
        let Some(t) = w.placed.actors.get_mut(&hit.actor) else { return };
        if !taken && !changed {
            t.drive.hold_until = hit.held_until;
        } else if t.kind != Kind::Shot {
            t.drive.struck_until = now + HOLD_HIT;
        }
    });
}

/// Lets this player's game decide a hit; a Yoshi's needs no settling.
fn note_hit(mem: Mem, actor: u32, yoshi: bool) -> Option<OwnHit> {
    let (now, me) = (warp::frame(), LOCAL.load(Ordering::Acquire));
    with(|w| {
        let t = w.placed.actors.get_mut(&actor).filter(|t| is_moving(t.kind))?;
        let held_until = std::mem::replace(&mut t.drive.hold_until, now + if yoshi { HOLD_YOSHI } else { HOLD_HIT });
        if yoshi && me != NO_DRIVER {
            t.drive.poses.clear();
            (t.drive.driver, t.drive.distance, t.drive.until) = (me, 0.0, now + YOSHI_FRAMES);
        }
        (!yoshi).then(|| OwnHit { actor, held_until, nerve: actor::spine_nerve(mem, mem.r32(actor + SPINE)) })
    })
}

/// Only the game that runs a Spiny of King Lakitu's counts its life: the others' were not thrown there and have none left.
#[unsafe(no_mangle)]
pub fn hle_world_spiny_ages(c: &mut Cpu) {
    let (spiny, me) = (c.r[3], LOCAL.load(Ordering::Acquire));
    if active() && with(|w| w.placed.actors.get(&spiny).is_some_and(|t| t.kind == Kind::Minion && t.drive.driver != me)) {
        c.mem.w32(spiny + SPINY_LIFE, SPINY_LIFETIME);
        return;
    }
    orig_fn_80211660(c);
}

/// A Bullet Bill that a Yoshi's tongue takes is this game's to run.
#[unsafe(no_mangle)]
pub fn hle_world_killer_message(c: &mut Cpu) {
    if YOSHI_MESSAGES.contains(&c.r[4]) && active() && !applying() {
        with(|w| {
            if let Some(t) = w.placed.actors.get_mut(&c.r[3]).filter(|t| t.kind == Kind::Shot) {
                t.drive.yoshi_own = true;
            }
        });
    }
    orig_fn_80195e30(c);
}

/// A launcher's shot fires, here, only as the stage lead's does: its own launcher's firing stops short of making it appear.
#[unsafe(no_mangle)]
pub fn hle_world_actor_appears(c: &mut Cpu) {
    if active() && lead::is_elsewhere() && !applying() && is_shot(c.mem, c.r[3]) {
        return;
    }
    orig_fn_80237430(c);
}

/// A shot is one with a nerve of its own: a launcher's model parts made in its init appear with it. What a boss throws runs no nerve
/// until it is first thrown.
fn is_shot(mem: Mem, actor: u32) -> bool {
    match with(|w| w.placed.actors.get(&actor).map(|t| t.kind)) {
        Some(Kind::Minion) => true,
        Some(Kind::Shot | Kind::Thrown) => actor::has_nerve(mem, actor),
        _ => false,
    }
}

/// A Kamek put in his attack by the driver's never made a beam of his own, and firing no beam at all is what is left to do.
#[unsafe(no_mangle)]
pub fn hle_world_kamek_beam(c: &mut Cpu) {
    if c.r[3] == 0 && active() {
        return;
    }
    orig_fn_801a7270(c);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(at: f64, x: f32, nerve: u32) -> Followed {
        Followed { at, position: [x, 0.0, 0.0], rotation: rotation::NONE, nerve }
    }

    #[test]
    fn at_the_same_distance_the_driver_stays_and_of_two_the_lower_id_is_it() {
        assert!(!leads(true, 1, SAME_DISTANCE, 2, SAME_DISTANCE));
        assert!(leads(true, 2, SAME_DISTANCE, 1, SAME_DISTANCE));
        assert!(leads(false, 1, SAME_DISTANCE, 2, SAME_DISTANCE));
    }

    #[test]
    fn the_nerve_followed_is_forgotten_when_this_player_takes_over_but_for_a_swallowed_one() {
        LOCAL.store(0, Ordering::Release);
        let mut drive = Drive { nerve_in: 7, ..Drive::default() };
        drive.take_over(1.0, 10);
        assert_eq!(drive.nerve_in, 0);
        let mut swallowed = Drive { nerve_in: KOOPA_EATEN, ..Drive::default() };
        swallowed.take_over(1.0, 10);
        assert_eq!(swallowed.nerve_in, KOOPA_EATEN);
    }

    #[test]
    fn a_pin_and_a_snowman_go_by_their_own_hiding_unless_they_are_gone() {
        assert_eq!(nerve_to_show(SNOW_HIDDEN, 1), SNOW_HIDES);
        assert_eq!(nerve_to_show(SNOW_HIDDEN, SNOW_HIDDEN), SNOW_HIDDEN);
        assert_eq!(nerve_to_show(PIN_HIDDEN, 1), PIN_HIDES);
        assert_eq!(nerve_to_show(PIN_HIDDEN, PIN_HIDES), PIN_HIDES);
        assert_eq!(nerve_to_show(PIN_HIDDEN, PIN_HIDDEN), PIN_HIDDEN);
        assert_eq!(nerve_to_show(7, PIN_HIDDEN), 7);
    }

    #[test]
    fn fire_a_drill_and_a_shell_are_this_players_hits_and_yoshis_tongue_or_a_light_is_not() {
        assert!([1, 2, 7, 8, 0xB, 0xE, 0x10, 0x11, 0x12, 0x13, 0xF7].into_iter().all(is_own_hit));
        assert!(![0, 9, 0xC, 0x14, 0x61, 0xF8].into_iter().any(is_own_hit));
    }

    #[test]
    fn a_nearer_player_takes_an_enemy_over_a_slightly_nearer_one_only_with_a_lower_id() {
        assert!(leads(false, 1, 100.0, 5, 500.0), "no driver");
        assert!(leads(true, 1, 100.0, 1, 500.0), "the driver itself");
        assert!(leads(true, 3, 100.0, 4, 79.0), "well below 0.8 of the distance");
        assert!(!leads(true, 3, 100.0, 4, 90.0), "nearer but not enough");
        assert!(leads(true, 3, 100.0, 2, 110.0), "about the same, a lower id");
        assert!(!leads(true, 3, 100.0, 4, 110.0), "about the same, a higher id");
        assert!(!leads(true, 3, 100.0, 2, 130.0), "farther");
    }

    #[test]
    fn a_bullet_bill_in_a_yoshis_mouth_or_chasing_is_not_taken_by_a_nearer_player() {
        assert!(!shot_leads(KILLER_CHASE, 0, 1, 3, true), "chasing: a nearer player does not take it");
        assert!(shot_leads(KILLER_CHASE, KILLER_CHASE, 1, 3, false), "another chasing with a lower id does");
        assert!(!shot_leads(KILLER_CHASE, KILLER_CHASE, 5, 3, true), "with a higher id it does not");
        assert!(shot_leads(0, KILLER_CHASE_START, 5, 3, false), "one that chases takes it from one that does not");
        assert!(!shot_leads(KILLER_EATEN, KILLER_CHASE, 1, 3, true), "a Yoshi's holds against a chase");
        assert!(shot_leads(KILLER_CHASE, KILLER_TONGUE, 5, 3, false), "a Yoshi's takes it from a chase");
        assert!(shot_leads(0, 0, 5, 3, true) && !shot_leads(0, 0, 5, 3, false), "otherwise the nearer decides");
    }

    #[test]
    fn a_thrown_coconut_goes_from_the_leader_to_the_player_who_hits_it() {
        let mut drive = Drive::default();
        drive.hear(Kind::Minion, 10, 1, LEADERS_DISTANCE, pose(1.0, 0.0, 7), 0);
        assert_eq!(drive.driver, 1);
        drive.hear(Kind::Minion, 11, 2, -1.0, pose(1.0, 0.0, 8), 0);
        assert_eq!(drive.driver, 2, "hit back");
        drive.hear(Kind::Minion, 12, 1, LEADERS_DISTANCE, pose(3.0, 0.0, 7), 0);
        assert_eq!(drive.driver, 2, "the leader's word comes late");
        drive.hear(Kind::Minion, 13, 3, -2.0, pose(2.0, 0.0, 8), 0);
        assert_eq!(drive.driver, 3, "the next player to hit it");
        drive.hear(Kind::Minion, 14, 2, -1.0, pose(3.0, 0.0, 8), 0);
        assert_eq!(drive.driver, 3, "the one before has it no more");
    }

    #[test]
    fn of_two_who_hit_a_coconut_at_once_both_games_choose_the_same() {
        assert!(minion_leads(true, 3, -2.0, 1, -2.0));
        assert!(!minion_leads(true, 1, -2.0, 3, -2.0));
        assert!(minion_leads(false, 1, -2.0, 3, LEADERS_DISTANCE), "nobody has it any more");
    }

    #[test]
    fn a_swallowed_enemy_is_hidden_until_it_is_spat_out() {
        assert_eq!(hides(7, SPINY_EATEN), Some(true));
        assert_eq!(hides(SPINY_EATEN, 7), Some(false));
        assert_eq!(hides(CRAB_EATEN, 7), None, "a crab is not spat out");
        assert_eq!(hides(7, 8), None);
    }

    #[test]
    fn a_swallowed_enemy_stays_with_the_yoshi_that_has_it() {
        let mut drive = Drive::default();
        drive.hear(Kind::Enemy, 10, 2, 50.0, pose(1.0, 0.0, 7), 0);
        drive.hear(Kind::Enemy, 11, 3, 400.0, pose(1.0, 0.0, KOOPA_EATEN), 0);
        assert_eq!(drive.driver, 3, "a farther player's Yoshi swallowed it");
        drive.hear(Kind::Enemy, 12, 2, 5.0, pose(2.0, 0.0, 7), KOOPA_EATEN);
        assert_eq!(drive.driver, 3, "a nearer player does not take it out of his mouth");
        drive.hear(Kind::Enemy, 12 + DRIVER_FRAMES, 2, 5.0, pose(3.0, 0.0, 7), 0);
        assert_eq!(drive.driver, 2, "the Yoshi's player said nothing for a while");
    }

    #[test]
    fn a_spiny_stays_with_a_yoshi_from_the_tongue_to_the_end_of_its_flight() {
        for held in [SPINY_CAUGHT, SPINY_PULLED, SPINY_EATEN, SPINY_SPAT] {
            let mut drive = Drive::default();
            drive.hear(Kind::Thrown, 10, 3, 400.0, pose(1.0, 0.0, held), 0);
            drive.hear(Kind::Thrown, 11, 2, 5.0, pose(1.0, 0.0, 7), held);
            assert_eq!(drive.driver, 3, "{held:#x}");
            drive.hear(Kind::Thrown, 12, 3, 400.0, pose(2.0, 0.0, 7), held);
            drive.hear(Kind::Thrown, 13, 2, 5.0, pose(2.0, 0.0, 7), 7);
            assert_eq!(drive.driver, 2, "out of the mouth and walking");
        }
    }

    #[test]
    fn poses_are_followed_from_the_driver_in_their_order() {
        let mut drive = Drive::default();
        drive.hear(Kind::Enemy, 10, 2, 50.0, pose(1.0, 0.0, 7), 0);
        drive.hear(Kind::Enemy, 11, 2, 50.0, pose(2.0, 1.0, 7), 0);
        drive.hear(Kind::Enemy, 12, 2, 50.0, pose(1.5, 9.0, 7), 0);
        assert_eq!(drive.driver, 2);
        assert_eq!(drive.poses.len(), 2, "one older than the newest is not kept");
        drive.hear(Kind::Enemy, 13, 4, 400.0, pose(3.0, 5.0, 8), 0);
        assert_eq!((drive.driver, drive.poses.len()), (2, 2), "a farther player's pose is not followed");
        assert_eq!(drive.driver_nerve, 7);
    }

    #[test]
    fn a_new_driver_starts_the_poses_again_and_a_stale_one_is_replaced() {
        let mut drive = Drive::default();
        drive.hear(Kind::Enemy, 10, 2, 50.0, pose(1.0, 0.0, 7), 0);
        drive.hear(Kind::Enemy, 11, 3, 10.0, pose(2.0, 1.0, 7), 0);
        assert_eq!((drive.driver, drive.poses.len()), (3, 1));
        drive.hear(Kind::Enemy, 11 + DRIVER_FRAMES + 1, 5, 900.0, pose(3.0, 2.0, 7), 0);
        assert_eq!(drive.driver, 5, "the driver said nothing for a while");
    }

    #[test]
    fn no_more_poses_than_the_most_are_kept() {
        let mut drive = Drive::default();
        for i in 0..40 {
            drive.hear(Kind::Enemy, i, 1, 10.0, pose(i as f64, 0.0, 7), 0);
        }
        assert_eq!(drive.poses.len(), MOST_KEPT);
    }

    #[test]
    fn the_clock_follows_the_earliest_difference() {
        let mut clock = Clock::default();
        assert_eq!(clock.update(1000, 400), 600.0);
        assert!((clock.update(1010, 400) - 600.02).abs() < 1e-9, "a late one only creeps");
        assert_eq!(clock.update(1010, 420), 590.0, "an early one sets it");
        assert_eq!(clock.update(5000, 420), 4580.0, "after a long silence it is set again");
    }

    #[test]
    fn an_enemy_is_shown_between_the_two_poses_it_lies_between() {
        let mut poses: VecDeque<_> = [pose(0.0, 0.0, 1), pose(10.0, 10.0, 2), pose(20.0, 20.0, 3)].into();
        let shown = pose_at(&mut poses, 5.0);
        assert_eq!((shown.position[0], shown.nerve), (5.0, 1));
        let shown = pose_at(&mut poses, 10.0);
        assert_eq!((shown.position[0], shown.nerve, poses.len()), (10.0, 2, 2), "the older pose is dropped once passed");
        let shown = pose_at(&mut poses, 99.0);
        assert_eq!((shown.position[0], shown.nerve), (20.0, 3));
        let mut one: VecDeque<_> = [pose(0.0, 3.0, 1)].into();
        assert_eq!(pose_at(&mut one, 50.0).position[0], 3.0);
    }

    #[test]
    fn a_pose_is_told_when_it_moved_turned_changed_nerve_or_was_quiet_for_a_second() {
        assert!(!worth_sending(1.0, 1.0, true, 5));
        assert!(worth_sending(4.0, 1.0, true, 5));
        assert!(worth_sending(0.0, 0.9, true, 5));
        assert!(worth_sending(0.0, 1.0, false, 5));
        assert!(worth_sending(0.0, 1.0, true, STILL_FRAMES));
    }

    #[test]
    fn a_filter_never_forgets_an_address_it_was_given() {
        let filter = Filter::new();
        let addresses: Vec<u32> = (0..500).map(|i| 0x8100_0000 + i * 0x230).collect();
        addresses.iter().for_each(|&a| filter.add(a));
        assert!(addresses.iter().all(|&a| filter.may_hold(a)));
        filter.clear();
        assert!(addresses.iter().all(|&a| !filter.may_hold(a)));
    }
}
