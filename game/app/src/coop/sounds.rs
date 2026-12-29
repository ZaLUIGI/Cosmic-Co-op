//! The other players' sound effects. Every sound started where Mario's or his Yoshi's sound object is
//! goes out with his pose, whoever starts it (his own code, or an animation's steps and jumps, which
//! go to the mixer directly), and is started again on his puppet, so it is heard from there.

use sb4_code::at;
use std::sync::Mutex;

use sb4_coop::{Sound, SoundKind};
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Character;

use super::puppet::{call, is_ram, ram_word};
use crate::voices::{self, Speaker};

unsafe extern "Rust" {
    /// `AudSoundObject::startSound(this, id)` and `startLevelSound(this, id)`.
    safe fn orig_fn_8007ce10(c: &mut Cpu);
    safe fn orig_fn_8007cf50(c: &mut Cpu);
    /// `JAISoundStarter::startLevelSound(this, id, handle, position)`.
    safe fn orig_fn_80596d90(c: &mut Cpu);
    /// `JAISeMgr::startSound(this, id, handle, position)`.
    safe fn orig_fn_80594bd0(c: &mut Cpu);
    /// `LiveActor::initSound(this, count, name, position, offset)`.
    safe fn fn_80237e70(c: &mut Cpu);
    /// `MR::startSound(actor, id, a, b)` and `MR::startLevelSound(actor, id, a, b, c)`.
    safe fn fn_8005b460(c: &mut Cpu);
    safe fn fn_8005b570(c: &mut Cpu);
    /// `JAUSoundTable::getTypeID(this, id)`.
    safe fn fn_8059c3e0(c: &mut Cpu);
    /// `JAISound::stop(this, fade)`.
    safe fn fn_80596610(c: &mut Cpu);
}

/// `LiveActor`: its effects and its sounds (`ActorSoundHolder`: the sound object, then the checker
/// for the sounds its animation plays).
const ACTOR_EFFECTS: u32 = 0x68;
const ACTOR_SOUNDS: u32 = 0x6C;
const HOLDER_ANIMATION: u32 = 0x04;
/// The name Mario's sound object is made with ("Mario"), and how many sounds it plays at once.
const MARIO_SOUND_NAME: u32 = at(0x806C_5298);
const SOUNDS_AT_ONCE: u32 = 16;
/// The game's `JAUSoundTable`, and what it answers for a sound it does not have.
const SOUND_TABLE: u32 = at(0x807D_0E30);
const NO_SUCH_SOUND: u32 = 0xFF;
/// An argument left at the sound's own setting.
const UNSET: u32 = u32::MAX;

/// A puppet's guest memory here: the point its sounds come from, an offset of zero, and the ids
/// of the sounds being started (passed by address).
const BLOCK_POSITION: u32 = 0x00;
const BLOCK_OFFSET: u32 = 0x0C;
const BLOCK_IDS: u32 = 0x18;
const ID_SLOTS: u32 = 16;
pub const BLOCK_SIZE: u32 = BLOCK_IDS + 4 * ID_SLOTS;

/// Most sounds sent in one state.
const MAX_SENT: usize = 24;
/// A state can get lost and a slow line gets only some of them, so a started sound goes out in this many.
const REPEATS: u32 = 12;
/// Frames a held sound goes on without news from its player.
const HELD_FRAMES: u32 = 12;
/// A started sound still playing after this long may be a loop: the others are told it goes on.
const LONG_SOUND: u32 = 30;
/// A puppet's started sound is stopped when it is at least this old and its player has not said
/// for a while that it goes on.
const STOP_AGE: u32 = 80;
const STOP_SILENCE: u32 = 20;
const STOP_FADE: u32 = 6;

/// A started sound that its handle still holds.
struct Playing {
    handle: u32,
    sound: u32,
    id: u32,
    started: u32,
    /// For a puppet's: when its player last said it goes on.
    heard: u32,
}

impl Playing {
    fn goes_on(&self, mem: Mem) -> bool {
        is_ram(self.handle, 4) && mem.r32(self.handle) == self.sound
    }
}

/// This player's sounds.
struct Own {
    /// Mario, once he has moved in this stage.
    mario: u32,
    /// Sound object calls under way, and whether each is Mario's or his Yoshi's.
    calls: Vec<bool>,
    /// Where his sounds are started, learnt as his sound object starts them.
    positions: Vec<u32>,
    /// `startLevelSound` calls under way: the start inside one is not a sound of its own.
    holding: u32,
    /// Sounds started, by the tick they go out with, and the ones held this frame.
    started: Vec<(Option<u32>, u32)>,
    held: Vec<u32>,
    playing: Vec<Playing>,
    tick: u32,
}

static OWN: Mutex<Own> = Mutex::new(Own {
    mario: 0,
    calls: Vec::new(),
    positions: Vec::new(),
    holding: 0,
    started: Vec::new(),
    held: Vec::new(),
    playing: Vec::new(),
    tick: 0,
});

impl Own {
    /// Whether a sound started at this position is Mario's.
    fn is_his(&mut self, position: u32) -> bool {
        if position == 0 || self.mario == 0 {
            return false;
        }
        if self.calls.last() == Some(&true) && !self.positions.contains(&position) {
            self.positions.push(position);
        }
        self.positions.contains(&position)
    }
}

/// Starts listening to this Mario.
pub fn listen(mario: u32) {
    OWN.lock().unwrap().mario = mario;
}

pub fn forget() {
    let mut own = OWN.lock().unwrap();
    own.mario = 0;
    own.positions.clear();
    own.started.clear();
    own.held.clear();
    own.playing.clear();
    SPEAKERS.lock().unwrap().clear();
}

/// The sounds to send with this tick's state.
pub fn outgoing(mem: Mem, tick: u32) -> Vec<Sound> {
    let mut own = OWN.lock().unwrap();
    own.tick = tick;
    for (at, _) in &mut own.started {
        at.get_or_insert(tick);
    }
    own.started.retain(|(at, _)| at.is_some_and(|at| tick.wrapping_sub(at) < REPEATS));
    own.playing.retain(|p| p.goes_on(mem));
    let started = own.started.iter().map(|&(at, id)| {
        let age = at.map_or(0, |at| tick.wrapping_sub(at)) as u8;
        Sound { id, kind: SoundKind::Started { age } }
    });
    let held = own.held.iter().map(|&id| Sound { id, kind: SoundKind::Held });
    let long = own.playing.iter().filter(|p| tick.wrapping_sub(p.started) >= LONG_SOUND);
    let going = long.map(|p| Sound { id: p.id, kind: SoundKind::GoesOn });
    let sounds = started.chain(held).chain(going).take(MAX_SENT).collect();
    own.held.clear();
    sounds
}

#[unsafe(no_mangle)]
pub fn hle_coop_object_sound(c: &mut Cpu) {
    object_call(c, orig_fn_8007ce10);
}

#[unsafe(no_mangle)]
pub fn hle_coop_object_level_sound(c: &mut Cpu) {
    object_call(c, orig_fn_8007cf50);
}

fn object_call(c: &mut Cpu, start: fn(&mut Cpu)) {
    let sounds = c.r[3];
    if crate::yoshi::is_silent(c, sounds) {
        c.r[3] = 0;
        return;
    }
    if !super::active() {
        return start(c);
    }
    {
        let mut own = OWN.lock().unwrap();
        let is_of = |actor: u32| sound_object(c.mem, actor) == Some(c.r[3]);
        let his = own.mario != 0 && (is_of(own.mario) || crate::yoshi::yoshi_of(c.mem, own.mario).is_some_and(is_of));
        own.calls.push(his);
    }
    start(c);
    OWN.lock().unwrap().calls.pop();
}

#[unsafe(no_mangle)]
pub fn hle_coop_level_sound(c: &mut Cpu) {
    if !super::active() {
        return orig_fn_80596d90(c);
    }
    {
        let mut own = OWN.lock().unwrap();
        if own.is_his(c.r[6]) && is_ram(c.r[4], 4) {
            let id = c.mem.r32(c.r[4]);
            if !own.held.contains(&id) {
                own.held.push(id);
            }
        }
        own.holding += 1;
    }
    orig_fn_80596d90(c);
    OWN.lock().unwrap().holding -= 1;
}

#[unsafe(no_mangle)]
pub fn hle_coop_effect_start(c: &mut Cpu) {
    let (id_at, handle, position) = (c.r[4], c.r[5], c.r[6]);
    if !is_ram(id_at, 4) {
        return orig_fn_80594bd0(c);
    }
    let id = c.mem.r32(id_at);
    let his = super::active() && {
        let mut own = OWN.lock().unwrap();
        own.is_his(position) && own.holding == 0
    };
    orig_fn_80594bd0(c);
    let sound = ram_word(c.mem, handle);
    if let Some(sound) = sound {
        let speaker = SPEAKERS.lock().unwrap().iter().find(|speaker| speaker.place == position).copied();
        voices::started(sound, id, speaker);
        if speaker.is_none() {
            crate::yoshi::voice::mario_says(id);
        }
    }
    if his {
        let mut own = OWN.lock().unwrap();
        own.started.push((None, id));
        if let Some(sound) = sound {
            let now = own.tick;
            own.playing.push(Playing { handle, sound, id, started: now, heard: now });
        }
    } else if let Some(sound) = sound {
        note_started(position, handle, sound, id);
    }
}

/// Who the puppets are.
static SPEAKERS: Mutex<Vec<Speaker>> = Mutex::new(Vec::new());
/// The sounds it started, caught as they start.
static STARTED: Mutex<Vec<Playing>> = Mutex::new(Vec::new());
/// The position of the puppet a sound is being started on (0: none).
static STARTING: Mutex<u32> = Mutex::new(0);

fn note_started(position: u32, handle: u32, sound: u32, id: u32) {
    if position != 0 && *STARTING.lock().unwrap() == position {
        STARTED.lock().unwrap().push(Playing { handle, sound, id, started: 0, heard: 0 });
    }
}

/// A puppet's voice: its sound object, and what it plays.
pub struct Voice {
    actor: u32,
    block: u32,
    /// The newest state heard, and frames since it came.
    tick: Option<u32>,
    quiet: u32,
    /// Its frames.
    now: u32,
    playing: Vec<Playing>,
}

impl Voice {
    /// Gives a puppet's body a sound object like Mario's, in place of an NPC's own, which follows
    /// animations a puppet never plays.
    pub fn new(c: &mut Cpu, actor: u32, block: u32) -> Option<Voice> {
        let mem = c.mem;
        (0..BLOCK_SIZE / 4).for_each(|i| mem.w32(block + 4 * i, 0));
        call(c, fn_80237e70, &[actor, SOUNDS_AT_ONCE, MARIO_SOUND_NAME, block + BLOCK_POSITION, block + BLOCK_OFFSET]);
        sound_object(mem, actor)?;
        mem.w32(mem.r32(actor + ACTOR_SOUNDS) + HOLDER_ANIMATION, 0);
        mem.w32(actor + ACTOR_EFFECTS, 0);
        Some(Voice { actor, block, tick: None, quiet: 0, now: 0, playing: Vec::new() })
    }

    /// Plays what its player's newest state (`tick`) says, from `at`, as `character`.
    pub fn play(&mut self, c: &mut Cpu, character: Character, tick: u32, at: [f32; 3], sounds: &[Sound]) {
        let mem = c.mem;
        self.now = self.now.wrapping_add(1);
        for (i, v) in at.iter().enumerate() {
            mem.wf32(self.block + BLOCK_POSITION + 4 * i as u32, *v);
        }
        self.speak_as(character);
        let last = self.tick.replace(tick);
        self.quiet = if last == Some(tick) { self.quiet + 1 } else { 0 };
        let ids = self.block + BLOCK_IDS;
        let mut slots = (0..ID_SLOTS).map(|i| ids + 4 * i);
        for sound in sounds {
            let starts = match sound.kind {
                SoundKind::Started { age } => last.is_none_or(|last| is_after(tick.wrapping_sub(u32::from(age)), last)),
                SoundKind::Held => self.quiet < HELD_FRAMES,
                SoundKind::GoesOn => {
                    self.playing.iter_mut().filter(|p| p.id == sound.id).for_each(|p| p.heard = self.now);
                    false
                }
            };
            if !starts {
                continue;
            }
            let Some(id) = slots.next() else { break };
            mem.w32(id, sound.id);
            if !is_effect(c, id) {
                continue;
            }
            match sound.kind {
                SoundKind::Held => call(c, fn_8005b570, &[self.actor, id, UNSET, UNSET, UNSET]),
                _ => self.start(c, id),
            };
        }
        self.stop_ended(c, false);
    }

    fn speak_as(&self, character: Character) {
        let place = self.block + BLOCK_POSITION;
        let mut speakers = SPEAKERS.lock().unwrap();
        speakers.retain(|speaker| speaker.place != place);
        speakers.push(Speaker { character, place });
    }

    /// Its player is gone: what it plays stops.
    pub fn silence(&mut self, c: &mut Cpu) {
        self.tick = None;
        self.stop_ended(c, true);
    }

    fn start(&mut self, c: &mut Cpu, id: u32) -> u32 {
        *STARTING.lock().unwrap() = self.block + BLOCK_POSITION;
        let out = call(c, fn_8005b460, &[self.actor, id, UNSET, UNSET]);
        *STARTING.lock().unwrap() = 0;
        let now = self.now;
        let mut caught = STARTED.lock().unwrap();
        self.playing.extend(caught.drain(..).map(|p| Playing { started: now, heard: now, ..p }));
        out
    }

    /// Stops the started sounds that ended where they came from: a loop otherwise never does.
    fn stop_ended(&mut self, c: &mut Cpu, all: bool) {
        let (mem, now) = (c.mem, self.now);
        self.playing.retain(|p| {
            if !p.goes_on(mem) {
                return false;
            }
            let ended = now.wrapping_sub(p.started) >= STOP_AGE && now.wrapping_sub(p.heard) >= STOP_SILENCE;
            if ended || all {
                call(c, fn_80596610, &[p.sound, STOP_FADE]);
                return false;
            }
            true
        });
    }
}

/// Whether the id at `id` is a sound effect of this game, and no music.
fn is_effect(c: &mut Cpu, id: u32) -> bool {
    let table = ram_word(c.mem, SOUND_TABLE);
    c.mem.r8(id) == 0 && table.is_some_and(|table| call(c, fn_8059c3e0, &[table, id]) & 0xFF != NO_SUCH_SOUND)
}

/// A puppet's other parts make no sounds or effects.
pub fn mute(mem: Mem, actor: u32) {
    mem.w32(actor + ACTOR_EFFECTS, 0);
    mem.w32(actor + ACTOR_SOUNDS, 0);
}

pub fn sound_object(mem: Mem, actor: u32) -> Option<u32> {
    ram_word(mem, ram_word(mem, actor + ACTOR_SOUNDS)?)
}

fn is_after(tick: u32, last: u32) -> bool {
    tick.wrapping_sub(last).cast_signed() > 0
}
