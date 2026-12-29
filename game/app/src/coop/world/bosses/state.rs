//! What a boss is in the game's memory, as the table describes it: the objects that hold its nerves and its parts, its counters, and the
//! sensors a hit comes through.

use sb4_runtime::Mem;

use super::super::actor::{self, DEAD, HIT_SENSORS, NO_DRAW, SPINE};
use super::table::{Config, Field, Path};
use crate::coop::puppet::{is_ram, read_string};

/// A state object (a nerve executor) keeps its spine at this offset; an actor keeps it at [`SPINE`].
const STATE_SPINE: u32 = 0x04;
/// A state object that was made to run once keeps this byte clear while it runs.
const STATE_ENDED: u32 = 0x08;
/// A sensor keeper: the number of sensors, and the list of the entries `{name, hash, sensor}`.
const KEEPER_COUNT: u32 = 0;
const KEEPER_LIST: u32 = 8;
const KEEPER_SIZE: u32 = 12;
const ENTRY_SENSOR: u32 = 8;
const ENTRY_SIZE: u32 = 12;
const MOST_SENSORS: u32 = 64;
const MOST_SENSOR_NAME: u32 = 31;
/// The running state's index in a boss that keeps its states as actors, and how many there are.
const MOST_ACTIVE: u32 = 32;
/// The most parts that are told by their dead flags.
pub const MOST_PARTS: usize = 32;

/// The object a path leads to from `boss`: each offset is read as a pointer in turn. 0 where it is not there.
pub fn object(mem: Mem, boss: u32, path: &[u32]) -> u32 {
    let mut at = boss;
    for &offset in path {
        let next = at.wrapping_add(offset);
        if at == 0 || !is_ram(next, 4) {
            return 0;
        }
        at = mem.r32(next);
    }
    at
}

/// A group of actors (`LiveActorGroup`) keeps their number and the list of them here.
const GROUP_COUNT: u32 = 0x18;
const GROUP_ACTORS: u32 = 0x1C;
const MOST_GROUP: u32 = 64;

/// The actors a group holds.
pub fn group(mem: Mem, group: u32) -> Vec<u32> {
    listed(mem, group + GROUP_ACTORS, group + GROUP_COUNT)
}

/// The actors of a list, from where the game keeps the list and their number.
pub fn listed(mem: Mem, list_at: u32, count_at: u32) -> Vec<u32> {
    if !is_ram(list_at, 4) || !is_ram(count_at, 4) {
        return Vec::new();
    }
    let (list, count) = (mem.r32(list_at), mem.r32(count_at).min(MOST_GROUP));
    if is_ram(list, count * 4) { (0..count).map(|i| mem.r32(list + i * 4)).collect() } else { Vec::new() }
}

/// What a boss throws and calls up, in the same order in every player's game.
pub fn minions(mem: Mem, boss: u32, config: &Config) -> Vec<u32> {
    let grouped = config.groups.iter().flat_map(|path| group(mem, object(mem, boss, path)));
    let thrown = config.thrown.iter().flat_map(|array| {
        let first = object(mem, boss, &array.first);
        (0..if first == 0 { 0 } else { array.count }).map(move |i| first + i * array.size)
    });
    let listed = config.lists.iter().flat_map(|list| {
        let holder = object(mem, boss, &list.holder);
        if holder == 0 { Vec::new() } else { listed(mem, holder + list.actors, holder + list.count) }
    });
    grouped.chain(listed).chain(thrown).collect()
}

/// The address of a field of a boss, or 0 where it is not there.
pub fn field(mem: Mem, boss: u32, f: &Field) -> u32 {
    let at = object(mem, boss, &f.via);
    let to = at.wrapping_add(f.offset);
    if at != 0 && is_ram(to, f.bytes) { to } else { 0 }
}

/// A number of one, two or four bytes, as signed.
pub fn read_number(mem: Mem, at: u32, bytes: u32) -> i32 {
    match bytes {
        1 => i32::from(mem.r8(at) as i8),
        2 => i32::from(mem.r16(at) as i16),
        _ => mem.r32(at) as i32,
    }
}

pub fn write_number(mem: Mem, at: u32, bytes: u32, value: i32) {
    match bytes {
        1 => mem.w8(at, value as u8),
        2 => mem.w16(at, value as u16),
        _ => mem.w32(at, value as u32),
    }
}

/// How many spines a boss has: its own, its states' and its sub-actors'.
pub fn spine_count(config: &Config) -> usize {
    1 + config.states.len() + config.actors.len()
}

/// Whether spine `i` is a state object's (it sits at a different offset than an actor's).
pub fn is_state(config: &Config, i: usize) -> bool {
    i > 0 && i <= config.states.len()
}

/// The object that holds spine `i`: the boss, a state, a sub-actor. 0 if it is not there now.
pub fn spine_object(mem: Mem, boss: u32, config: &Config, i: usize) -> u32 {
    let path = match i {
        0 => return boss,
        i if is_state(config, i) => &config.states[i - 1],
        i => match config.actors.get(i - 1 - config.states.len()) {
            Some(path) => path,
            None => return 0,
        },
    };
    object(mem, boss, path)
}

pub fn spine(mem: Mem, boss: u32, config: &Config, i: usize) -> u32 {
    let holder = spine_object(mem, boss, config, i);
    let at = holder.wrapping_add(if is_state(config, i) { STATE_SPINE } else { SPINE });
    if holder != 0 && is_ram(at, 4) { mem.r32(at) } else { 0 }
}

/// Every spine's nerve, in the order they are told.
pub fn nerves(mem: Mem, boss: u32, config: &Config) -> Vec<u32> {
    (0..spine_count(config)).map(|i| actor::spine_nerve(mem, spine(mem, boss, config, i))).collect()
}

/// The nerve of a boss that tells where it is in its fight: its own, or, for a boss with none (its logic is all in a sequencer), its
/// first state's, or, for one whose states are actors, the running one's.
pub fn top_nerve(mem: Mem, boss: u32, config: &Config) -> u32 {
    if let Some((index, array)) = config.active {
        if !is_ram(boss + index, 4) {
            return 0;
        }
        let i = mem.r32(boss + index);
        let running = if i < MOST_ACTIVE && is_ram(boss + array + i * 4, 4) { mem.r32(boss + array + i * 4) } else { 0 };
        return if running != 0 && is_ram(running + SPINE, 4) { actor::spine_nerve(mem, mem.r32(running + SPINE)) } else { 0 };
    }
    let own = actor::spine_nerve(mem, spine(mem, boss, config, 0));
    if own != 0 || config.states.is_empty() { own } else { actor::spine_nerve(mem, spine(mem, boss, config, 1)) }
}

/// The nerve a state object goes to next, else runs.
fn state_nerve(mem: Mem, state: u32) -> u32 {
    actor::spine_nerve(mem, state_spine(mem, state))
}

pub fn state_spine(mem: Mem, state: u32) -> u32 {
    mem.r32(state + STATE_SPINE)
}

/// The nerve of the scene the boss plays: its top nerve, or that of a state of `scenes`, when it is one of the nerves of the table that
/// play one. A state that does not run keeps its last nerve, so those of `live_scenes` count only while they run.
pub fn scene_nerve(mem: Mem, boss: u32, config: &Config) -> Option<u32> {
    let there = |path: &Path| Some(object(mem, boss, path)).filter(|&state| state != 0 && is_ram(state, STATE_ENDED + 1));
    let kept = config.scenes.iter().filter_map(there);
    let live = config.live_scenes.iter().filter_map(there).filter(|&state| mem.r8(state + STATE_ENDED) == 0);
    std::iter::once(top_nerve(mem, boss, config))
        .chain(kept.chain(live).map(|state| state_nerve(mem, state)))
        .find(|nerve| config.demos.contains(nerve))
}

/// Which of its parts are down (their dead flags are up), a bit each.
pub fn parts_down(mem: Mem, boss: u32, config: &Config) -> u32 {
    let mut bits = 0;
    for (i, path) in config.parts.iter().enumerate().take(MOST_PARTS) {
        let part = object(mem, boss, path);
        if part != 0 && is_ram(part + DEAD, 1) && mem.r8(part + DEAD) != 0 {
            bits |= 1 << i;
        }
    }
    bits
}

/// Whether the actor's model is hidden (`MR::hideModel`).
pub fn is_hidden(mem: Mem, actor: u32) -> bool {
    mem.r8(actor + NO_DRAW) != 0
}

/// The name of an actor's sensor.
pub fn sensor_name(mem: Mem, actor: u32, sensor: u32) -> String {
    sensors(mem, actor).find(|&(_, at)| at == sensor).map(|(name, _)| name).unwrap_or_default()
}

/// The sensor of an actor with this name, or its first with none given. 0 where there is none.
pub fn sensor_named(mem: Mem, actor: u32, name: &str) -> u32 {
    sensors(mem, actor).find(|(found, _)| name.is_empty() || found == name).map_or(0, |(_, at)| at)
}

/// An actor's sensors, each as its name and address.
fn sensors(mem: Mem, actor: u32) -> impl Iterator<Item = (String, u32)> {
    let keeper = if is_ram(actor + HIT_SENSORS, 4) { mem.r32(actor + HIT_SENSORS) } else { 0 };
    let (count, list) = if is_ram(keeper, KEEPER_SIZE) { (mem.r32(keeper + KEEPER_COUNT), mem.r32(keeper + KEEPER_LIST)) } else { (0, 0) };
    (0..count.min(MOST_SENSORS))
        .map(move |i| list.wrapping_add(i * 4))
        .take_while(|&at| is_ram(at, 4))
        .map(move |at| mem.r32(at))
        .filter(|&entry| is_ram(entry, ENTRY_SIZE))
        .map(move |entry| (read_string(mem, mem.r32(entry), MOST_SENSOR_NAME), mem.r32(entry + ENTRY_SENSOR)))
}
