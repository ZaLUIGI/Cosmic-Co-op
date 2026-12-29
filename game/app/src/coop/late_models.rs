//! Models made once a stage is under way, for a player who shows what no puppet has (a suit, a
//! ride, a Boo). The game sizes its lists of actors and draws as the stage loads, so a session's
//! stages load with room for a few more models; they are made from the stage's own heaps, which
//! only grow until the stage ends, so they are made only when there is memory to spare; and they
//! are connected to the game's lists a frame after, at the point where the game connects what it
//! places.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sb4_runtime::{Cpu, Mem};

use super::figure_make::{self, MOST_MODELS};
use super::puppet::{Puppet, call, is_ram, read_string};
use super::water_bubble;

unsafe extern "Rust" {
    /// `NameObjCategoryList::allocateBuffer(this)`.
    safe fn orig_fn_80339e00(c: &mut Cpu);
    /// `DrawBufferGroup::init(this, executers)`.
    safe fn orig_fn_804afee0(c: &mut Cpu);
    /// Calls `DrawBufferHolder::registerDrawBuffer(holder, actor, type)` with the holder of its object.
    safe fn orig_fn_80343a50(c: &mut Cpu);
    /// `NameObjExecuteHolder::registerActor(this, obj, ...)`.
    safe fn orig_fn_8033a820(c: &mut Cpu);
    /// `FunctionAsyncExecutor::waitForEnd(this, name)`.
    safe fn orig_fn_804b2b30(c: &mut Cpu);
    /// `FileLoader::requestMountArchive(this, ...)` and `requestLoadToMainRAM(this, ...)`.
    safe fn orig_fn_804b1870(c: &mut Cpu);
    safe fn orig_fn_804b17a0(c: &mut Cpu);
    /// `MR::getSceneHeapGDDR3()` and `MR::getFileCacheHeap()`.
    safe fn fn_80040db0(c: &mut Cpu);
    safe fn fn_80040dd0(c: &mut Cpu);
    /// `JKRHeap::becomeCurrentHeap(this)`: gives back the one that was.
    safe fn fn_805012e0(c: &mut Cpu);
    /// `DrawBufferExecuter::allocateActorListBuffer(this)`.
    safe fn fn_804afc20(c: &mut Cpu);
    /// `MR::connectToSceneTemporarily(obj)` and `MR::connectToDrawTemporarily(obj)`.
    safe fn fn_8033ae40(c: &mut Cpu);
    safe fn fn_8033aec0(c: &mut Cpu);
}

/// What a session's stages load with in addition: actors of each category, draw lists, and the actors one list of a parts model's draws holds.
const EXTRA_ACTORS: u32 = 8;
const EXTRA_DRAW_LISTS: u32 = 16;
const EXTRA_DRAWERS: u32 = 3;
/// The draw groups of an NPC's parts, solid and see-through, whose lists get room.
const PARTS_DRAW_GROUPS: [u32; 2] = [17, 28];
/// `NameObjCategoryList`: the array of per-category counts, their number and whether it is sized by what is counted.
const CATEGORY_COUNTS: u32 = 0x00;
const CATEGORY_NUMBER: u32 = 0x04;
const CATEGORY_BY_COUNT: u32 = 0x0D;
const CATEGORY_SIZE: u32 = 0x14;
const CATEGORY_ACTORS: u32 = 0x10;
const MOST_CATEGORIES: u32 = 256;
/// `DrawBufferHolder`'s groups, 0x24 bytes each: the executers and how many there are. `DrawBufferExecuter`: its actors and how many it will hold.
const GROUP_SIZE: u32 = 0x24;
const GROUP_EXECUTERS: u32 = 0x00;
const GROUP_COUNT: u32 = 0x08;
const EXECUTER_SIZE: u32 = 0x1C;
const EXECUTER_ACTORS: u32 = 0x00;
const EXECUTER_HOLDS: u32 = 0x18;
/// Where the object that registers draws keeps the `DrawBufferHolder`.
const ITS_DRAW_HOLDER: u32 = 0x04;
/// `NameObjExecuteHolder`: its table of infos, 0xC each, and how many; in each, whether it moves and draws (2 made, 1 waiting, 5 not connected, 4 connected), its draw group and its place in it.
const HOLDER_INFOS: u32 = 0x14;
const HOLDER_COUNT: u32 = 0x1C;
const INFO_SIZE: u32 = 0xC;
const INFO_OBJECT: u32 = 0x00;
const INFO_MOVES: u32 = 0x04;
const INFO_DRAWS: u32 = 0x05;
const INFO_GROUP: u32 = 0x09;
const INFO_DRAW_INDEX: u32 = 0x0A;
const MADE: u8 = 2;
const WAITING: u8 = 1;
const NOT_CONNECTED: u8 = 5;
/// `NameObj`: where the actor is in the execute holder's table (s16).
const OBJECT_EXECUTE_INDEX: u32 = 0x0A;
/// `JKRSolidHeap`: how much is left.
const HEAP_FREE: u32 = 0x6C;
/// `FunctionAsyncExecutor`: how many jobs it has, and the list; in each, its name.
const EXECUTOR_COUNT: u32 = 0x40C;
const EXECUTOR_JOBS: u32 = 0x0C;
const JOB_NAME: u32 = 0x08;
const MOST_JOBS: u32 = 256;
/// `FileLoader`: the requests, 0x90 bytes each with the file's name at 8, and how many.
const LOADER_REQUESTS: u32 = 0x1C;
const LOADER_COUNT: u32 = 0x20;
const REQUEST_SIZE: u32 = 0x90;
const REQUEST_NAME: u32 = 0x08;
const MOST_REQUESTS: u32 = 0x140;

/// Memory a model made mid-stage needs: what the stage's heap must have left, and, besides the margin, what each archive takes in the file cache
/// once unpacked (a guess that is more than the game's models need).
const HEAP_NEEDED: u32 = 1 << 20;
const CACHE_MARGIN: u32 = 1 << 20;
const ARCHIVE_ROOM: u32 = 2 << 20;
/// Most models made mid-stage in a stage: the room its lists have.
const MOST_MADE: usize = 16;
/// Frames a spare stays hidden while the player's own model is made.
const HOLD_FRAMES: u64 = 300;

/// This stage was loaded with room for models made later.
static ROOM_MADE: AtomicBool = AtomicBool::new(false);
/// A model is being made now.
static BUILDING: AtomicBool = AtomicBool::new(false);
static SCENE_HEAP: AtomicU32 = AtomicU32::new(0);
static FILE_CACHE: AtomicU32 = AtomicU32::new(0);
static DRAW_HOLDER: AtomicU32 = AtomicU32::new(0);
static EXECUTE_HOLDER: AtomicU32 = AtomicU32::new(0);

/// A puppet to make for a player: the archives of what they show.
struct Wanted {
    player: u8,
    archives: Vec<String>,
}

#[derive(Default)]
struct Late {
    wanted: Vec<Wanted>,
    /// Each reason a model was made for a player or refused, which is acted on once.
    tried: Vec<(u8, String)>,
    /// The models made so far in the stage.
    made: usize,
    /// The actors made, to be connected next frame.
    unconnected: Vec<u32>,
    /// The frame until which a spare shows a player no longer.
    holds: Vec<(u8, u64)>,
    /// The file requests the game had, and the loader that holds them, when the first of a build was made.
    requests: Option<(u32, u32)>,
}

static LATE: Mutex<Late> =
    Mutex::new(Late { wanted: Vec::new(), tried: Vec::new(), made: 0, unconnected: Vec::new(), holds: Vec::new(), requests: None });

/// Everything of a stage goes with it.
pub fn forget() {
    for flag in [&ROOM_MADE, &BUILDING] {
        flag.store(false, Ordering::Release);
    }
    for word in [&SCENE_HEAP, &FILE_CACHE, &DRAW_HOLDER, &EXECUTE_HOLDER] {
        word.store(0, Ordering::Release);
    }
    *LATE.lock().unwrap() = Late::default();
}

/// A stage is made: the heaps its models come from.
pub fn stage_loaded(c: &mut Cpu) {
    SCENE_HEAP.store(call(c, fn_80040db0, &[]), Ordering::Release);
    FILE_CACHE.store(call(c, fn_80040dd0, &[]), Ordering::Release);
}

/// An actor was just made: when it is made mid-stage it is to be connected.
pub fn note_made(actor: u32) {
    if BUILDING.load(Ordering::Acquire) {
        LATE.lock().unwrap().unconnected.push(actor);
    }
}

/// Whether a player's own model is being made, so that the spare showing them waits.
pub fn waiting(player: u8, frame: u64) -> bool {
    LATE.lock().unwrap().holds.iter().any(|&(id, until)| id == player && frame < until)
}

/// A spare showing this player is hidden for a while, as their own model is being made.
pub fn hold(player: u8, frame: u64) {
    let mut late = LATE.lock().unwrap();
    late.holds.retain(|&(id, _)| id != player);
    late.holds.push((player, frame + HOLD_FRAMES));
}

/// Makes models for a player who shows what no puppet has, when this stage has room and memory for them. Gives whether it will.
pub fn admit(mem: Mem, player: u8, reason: &str, archives: Vec<String>) -> bool {
    let (heap, cache) = (SCENE_HEAP.load(Ordering::Acquire), FILE_CACHE.load(Ordering::Acquire));
    if !ROOM_MADE.load(Ordering::Acquire) || heap == 0 || cache == 0 {
        return false;
    }
    let mut late = LATE.lock().unwrap();
    if late.tried.iter().any(|(id, why)| *id == player && why == reason) {
        return false;
    }
    late.tried.push((player, reason.to_string()));
    let count = archives.len().min(MOST_MODELS);
    let free = |heap: u32| if is_ram(heap + HEAP_FREE, 4) { mem.r32(heap + HEAP_FREE) } else { 0 };
    let (cache_wanted, cache_free, heap_free) = (CACHE_MARGIN + ARCHIVE_ROOM * count as u32, free(cache), free(heap));
    let what = format!("player {player}'s {}", archives.first().map_or(reason, String::as_str));
    if late.made + count > MOST_MADE {
        eprintln!("[coop] {what} can't be made mid-stage: this stage's room for new models is taken");
    } else if cache_free < cache_wanted || heap_free < HEAP_NEEDED {
        eprintln!(
            "[coop] {what} can't be made mid-stage: {} KB free in the file cache ({} KB wanted), {} KB in the stage's heap",
            cache_free >> 10,
            cache_wanted >> 10,
            heap_free >> 10
        );
    } else {
        late.made += count;
        late.wanted.push(Wanted { player, archives });
        eprintln!("[coop] making {what} mid-stage");
        return true;
    }
    false
}

/// Makes what was admitted, from the stage's own heap.
pub fn run(c: &mut Cpu, host: u32) -> Vec<Puppet> {
    let wanted = std::mem::take(&mut LATE.lock().unwrap().wanted);
    if wanted.is_empty() {
        return Vec::new();
    }
    BUILDING.store(true, Ordering::Release);
    let before = call(c, fn_805012e0, &[SCENE_HEAP.load(Ordering::Acquire)]);
    let puppets: Vec<Puppet> = wanted.iter().filter_map(|w| figure_make::player_puppet(c, host, &w.archives, w.player)).collect();
    call(c, fn_805012e0, &[before]);
    BUILDING.store(false, Ordering::Release);
    undo_requests(c.mem, &puppets);
    puppets
}

/// Connects the actors made last frame to the game's lists: its movement and, unless the actor is hidden, its draw.
pub fn connect_made(c: &mut Cpu, hidden: &[u32]) {
    let (execute, draw) = (EXECUTE_HOLDER.load(Ordering::Acquire), DRAW_HOLDER.load(Ordering::Acquire));
    if execute == 0 || draw == 0 {
        return;
    }
    let actors = std::mem::take(&mut LATE.lock().unwrap().unconnected);
    for actor in actors {
        connect(c, actor, execute, draw, hidden.contains(&actor));
    }
}

/// The game connects an actor as it places it, at its own point for that: the actor is set as not connected and asked to connect.
fn connect(c: &mut Cpu, actor: u32, execute: u32, draw: u32, hidden: bool) {
    let mem = c.mem;
    let (infos, count) = (mem.r32(execute + HOLDER_INFOS), mem.r32(execute + HOLDER_COUNT));
    let index = i32::from(mem.r16(actor + OBJECT_EXECUTE_INDEX).cast_signed());
    let info = infos.wrapping_add((index as u32).wrapping_mul(INFO_SIZE));
    if index < 0 || index as u32 >= count || !is_ram(info, INFO_SIZE) || mem.r32(info + INFO_OBJECT) != actor {
        return eprintln!("[coop] a model made mid-stage isn't where it was registered: left alone");
    }
    let group = mem.r32(draw) + u32::from(mem.r8(info + INFO_GROUP)) * GROUP_SIZE;
    let place = mem.r16(info + INFO_DRAW_INDEX).cast_signed();
    if place >= 0 && is_ram(group, GROUP_SIZE) && u32::from(place.cast_unsigned()) < mem.r32(group + GROUP_COUNT) {
        let executer = mem.r32(mem.r32(group + GROUP_EXECUTERS) + 4 * u32::from(place.cast_unsigned()));
        if is_ram(executer, EXECUTER_SIZE) && mem.r32(executer + EXECUTER_ACTORS) == 0 {
            call(c, fn_804afc20, &[executer]);
        }
    }
    // Hidden before it is connected, it is as it was made, and showing it later would not connect it.
    for at in [INFO_MOVES, INFO_DRAWS] {
        if [MADE, WAITING].contains(&mem.r8(info + at)) {
            mem.w8(info + at, NOT_CONNECTED);
        }
    }
    call(c, fn_8033ae40, &[actor]);
    // A hidden model keeps its flag and no animation, so connected to the draws it would be drawn as made, full size.
    if !hidden {
        call(c, fn_8033aec0, &[actor]);
    }
}

#[unsafe(no_mangle)]
pub fn hle_coop_room_for_actors(c: &mut Cpu) {
    let list = c.r[3];
    let mem = c.mem;
    if super::active() && is_ram(list, 0x10) && mem.r8(list + CATEGORY_BY_COUNT) != 0 {
        let (counts, number) = (mem.r32(list + CATEGORY_COUNTS), mem.r32(list + CATEGORY_NUMBER));
        for i in 0..number.min(MOST_CATEGORIES) {
            let at = counts + i * CATEGORY_SIZE + CATEGORY_ACTORS;
            if is_ram(at, 4) {
                mem.w32(at, mem.r32(at) + EXTRA_ACTORS);
            }
        }
        ROOM_MADE.store(true, Ordering::Release);
    }
    orig_fn_80339e00(c);
}

#[unsafe(no_mangle)]
pub fn hle_coop_room_for_draws(c: &mut Cpu) {
    if super::active() {
        c.r[4] += EXTRA_DRAW_LISTS;
    }
    orig_fn_804afee0(c);
}

#[unsafe(no_mangle)]
pub fn hle_coop_registered_draw(c: &mut Cpu) {
    let (holder, group) = (c.mem.r32(c.r[3] + ITS_DRAW_HOLDER), c.r[5]);
    DRAW_HOLDER.store(holder, Ordering::Release);
    orig_fn_80343a50(c);
    if !super::active() || !PARTS_DRAW_GROUPS.contains(&group) {
        return;
    }
    let mem = c.mem;
    let (place, group) = (c.r[3], mem.r32(holder) + group * GROUP_SIZE);
    if is_ram(group, GROUP_SIZE) && place < mem.r32(group + GROUP_COUNT) {
        let executer = mem.r32(mem.r32(group + GROUP_EXECUTERS) + 4 * place);
        if is_ram(executer + EXECUTER_HOLDS, 4) && mem.r32(executer + EXECUTER_HOLDS) == 1 {
            mem.w32(executer + EXECUTER_HOLDS, 1 + EXTRA_DRAWERS);
        }
    }
}

#[unsafe(no_mangle)]
pub fn hle_coop_registered_actor(c: &mut Cpu) {
    EXECUTE_HOLDER.store(c.r[3], Ordering::Release);
    orig_fn_8033a820(c);
}

/// A model made mid-stage whose archive the stage has not loaded is mounted and its resources made "on the main thread", then waited
/// for, as a job by its name. Made on the main thread at once, no job is queued, and the wait would go on past the end of its list.
#[unsafe(no_mangle)]
pub fn hle_coop_wait_for_end(c: &mut Cpu) {
    if BUILDING.load(Ordering::Acquire) && !has_job(c.mem, c.r[3], c.r[4]) {
        return;
    }
    orig_fn_804b2b30(c);
}

fn has_job(mem: Mem, executor: u32, name: u32) -> bool {
    let wanted = read_string(mem, name, 127).to_lowercase();
    let count = if is_ram(executor + EXECUTOR_COUNT, 4) { mem.r32(executor + EXECUTOR_COUNT) } else { 0 };
    (0..count.min(MOST_JOBS)).any(|i| {
        let job = mem.r32(executor + EXECUTOR_JOBS + 4 * i);
        is_ram(job + JOB_NAME, 4) && read_string(mem, mem.r32(job + JOB_NAME), 127).to_lowercase() == wanted
    })
}

#[unsafe(no_mangle)]
pub fn hle_coop_request_mount(c: &mut Cpu) {
    note_requests(c.mem, c.r[3]);
    orig_fn_804b1870(c);
}

#[unsafe(no_mangle)]
pub fn hle_coop_request_load(c: &mut Cpu) {
    note_requests(c.mem, c.r[3]);
    orig_fn_804b17a0(c);
}

/// Notes how many file requests the game had when a build asked for its first file.
fn note_requests(mem: Mem, loader: u32) {
    if !BUILDING.load(Ordering::Acquire) || !is_ram(loader + LOADER_COUNT, 4) {
        return;
    }
    let mut late = LATE.lock().unwrap();
    late.requests.get_or_insert((loader, mem.r32(loader + LOADER_COUNT)));
}

/// The game clears its file requests when a scene is made, so those of a build would live on into the next scene's, after the end of
/// the stage had deleted what they stand for. The count is put back, when every request since is one of the puppets' files.
fn undo_requests(mem: Mem, puppets: &[Puppet]) {
    let Some((loader, before)) = LATE.lock().unwrap().requests.take() else { return };
    let (list, count) = (mem.r32(loader + LOADER_REQUESTS), mem.r32(loader + LOADER_COUNT));
    if count <= before || count > MOST_REQUESTS || !is_ram(list, count * REQUEST_SIZE) {
        return;
    }
    let ours: Vec<String> = puppets
        .iter()
        .flat_map(|p| p.models.iter().map(|m| m.file.clone()))
        .chain(water_bubble::files())
        .map(|file| format!("/objectdata/{file}.arc").to_lowercase())
        .collect();
    let others =
        (before..count).map(|i| read_string(mem, list + i * REQUEST_SIZE + REQUEST_NAME, 127).to_lowercase()).find(|name| !ours.contains(name));
    match others {
        Some(name) => eprintln!("[coop] mid-stage file requests left as they are: {name} isn't a puppet's"),
        None => mem.w32(loader + LOADER_COUNT, before),
    }
}
