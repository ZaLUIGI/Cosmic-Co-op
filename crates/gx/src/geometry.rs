//! Geometry that is decoded once and then drawn from the GPU: most draws come from display
//! lists that never change, over vertex arrays that never change.
//!
//! The unit kept is a run of consecutive draw commands in a display list with nothing else
//! between them (only no-ops): draws that follow each other with the same state are merged into
//! one anyway. A run is found again by the address it starts at and the vertex layout the
//! registers describe. What it was made from stays valid while the run's own bytes and the parts
//! of the arrays it read are unchanged. Memory is watched in fixed-size chunks; a chunk that
//! changed lately belongs to something the game keeps rewriting (a skinned model's vertices, a
//! list built every frame), and anything made from it is decoded again each time instead of being
//! kept.
//!
//! The first and the last chunk of what a run read are hashed at each display list call, since the
//! game's code runs between them. Those in between only once after each point where the console
//! would see memory rewritten: a new picture, a drawing the game waited for, and the command that
//! empties the vertex cache, which it must give before rewritten arrays are read. A model's lists
//! all read the same arrays, from one end to the other, which were hashed again for every one of
//! them.

use crate::frame::Topology;
use crate::hash::{FastMap, hash_block};
use crate::vertex::Footprint;
use sb4_runtime::Mem;
use sb4_runtime::mem::{MEM1_SIZE, MEM2_PHYS, MEM2_SIZE};

const CHUNK_SHIFT: u32 = 8;
const CHUNK_SIZE: u32 = 1 << CHUNK_SHIFT;
const MEM1_CHUNKS: u32 = MEM1_SIZE >> CHUNK_SHIFT;
const CHUNKS: usize = ((MEM1_SIZE + MEM2_SIZE) >> CHUNK_SHIFT) as usize;

/// Frames a chunk must have gone unchanged before geometry made from it is kept, and the
/// fewer it must when it has changed only once (or long since): memory a level has just loaded
/// is written once and then stays as it is, and decoding what it holds again in each of ten
/// frames takes longer than a frame for a model the size of Starship Mario's.
const STABLE_FRAMES: u32 = 10;
const STABLE_FRAMES_NEW: u32 = 0;

/// A change this many frames after the one before it is a new one-time change, not a repeat.
const REPEAT_WITHIN: u32 = 120;

/// Frames kept geometry may go unused before the renderer is told to drop it.
const KEEP_FRAMES: u32 = 600;

/// What may be kept at most, in bytes of vertices and indices, and what may be added in a frame
/// (so that a scene that appears all at once is spread over some frames).
const MAX_KEPT_BYTES: usize = 1 << 30;
const MAX_NEW_BYTES_PER_FRAME: usize = 24 << 20;

#[derive(Clone, Copy, Default)]
struct Chunk {
    hash: u64,
    /// Time (see [`GeometryCache::begin_list`]) the hash was last taken at (0: never).
    checked: u64,
    /// Frame the hash was last seen to differ in.
    changed: u32,
    /// Time the hash was last seen to differ at: finer than the frame, since memory may be
    /// rewritten between two display list calls of the same frame.
    changed_at: u64,
    /// How many times in a row the hash differed less than [`REPEAT_WITHIN`] frames after the
    /// time before (the first sighting counts): memory rewritten often has more than one.
    changes: u8,
}

/// What a kept run draws.
#[derive(Clone, Copy, Debug)]
pub struct Kept {
    pub id: u64,
    pub topology: Topology,
    pub index_count: u32,
    /// Bytes from the start of the run to its first draw that makes any triangles, lines or
    /// points: the draw the run is known by.
    pub source_offset: u32,
    /// Draw commands in the run, and the vertices they name (for the counts the game's
    /// diagnostics print).
    pub draws: u32,
    pub vertices: u32,
    /// The texture coordinate sets (a bit each) that stay within one copy of their texture: see
    /// [`crate::vertex::coordinates_within_one`].
    pub within_one: u8,
}

struct Entry {
    kept: Kept,
    address: u32,
    /// Bytes of the run in the display list.
    len: u32,
    /// The registers the run reads (see [`layout_words`]).
    layout: Box<[u32]>,
    /// Chunks the run was made from, as inclusive ranges.
    deps: Box<[(u32, u32)]>,
    /// Time (see [`GeometryCache::begin_list`]) the run was kept at.
    built: u64,
    used: u32,
    bytes: usize,
    /// With checking on: what the run decoded to, to compare with a fresh decode.
    reference: Option<Box<(Vec<u8>, Vec<u32>)>>,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct GeometryStats {
    /// Runs drawn from kept geometry.
    pub hits: u64,
    /// Runs kept for the first time.
    pub kept: u64,
    /// Runs decoded and sent each frame because they could not be kept.
    pub streamed: u64,
    /// Kept runs dropped because what they were made from changed.
    pub invalidated: u64,
    /// With checking on: kept runs that a fresh decode did not reproduce.
    pub mismatches: u64,
    /// Bytes of memory hashed to find out whether it changed.
    pub hashed: u64,
}

pub struct GeometryCache {
    chunks: Vec<Chunk>,
    entries: FastMap<u64, Entry>,
    by_address: FastMap<u32, Vec<u64>>,
    next_id: u64,
    frame: u32,
    /// Counts the display list calls: the game's own code runs between them, and may write
    /// memory, so what a chunk held is looked at again for each. (There are thousands in a
    /// frame: 32 bits would run out within a day's play.)
    time: u64,
    /// The time from which a chunk looked at is not looked at again, inside what a run read (see
    /// the module's words, and [`GeometryCache::begin_epoch`]).
    epoch: u64,
    kept_bytes: usize,
    new_bytes: usize,
    scratch: Vec<u32>,
    pub stats: GeometryStats,
    /// Keep what each run decoded to, for [`GeometryCache::reference`].
    check: bool,
}

/// The chunk RAM address `addr` (a guest address) falls in.
fn chunk_of(addr: u32) -> Option<u32> {
    let phys = addr & 0x3FFF_FFFF;
    if phys < MEM1_SIZE {
        Some(phys >> CHUNK_SHIFT)
    } else if (MEM2_PHYS..MEM2_PHYS + MEM2_SIZE).contains(&phys) {
        Some(MEM1_CHUNKS + ((phys - MEM2_PHYS) >> CHUNK_SHIFT))
    } else {
        None
    }
}

fn chunk_address(chunk: u32) -> u32 {
    if chunk < MEM1_CHUNKS { chunk << CHUNK_SHIFT } else { MEM2_PHYS + ((chunk - MEM1_CHUNKS) << CHUNK_SHIFT) }
}

/// The words of the registers a run reads, to compare with later: the vertex descriptors, the
/// default matrix indices, the attribute formats of the vertex formats the run's draws use
/// (`vats`, a bit each), and the base and stride of each array an attribute is indexed from.
pub fn layout_words(cp: &[u32; 256], vats: u8, out: &mut Vec<u32>) {
    use crate::vertex::cp as r;
    out.clear();
    let (low, high) = (cp[r::VCD_LOW], cp[r::VCD_HIGH]);
    out.extend([low, high, cp[r::MATRIX_INDEX_A], cp[r::MATRIX_INDEX_B], vats as u32]);
    for vat in (0..8).filter(|v| vats >> v & 1 != 0) {
        out.extend([cp[r::VAT_A + vat], cp[r::VAT_B + vat], cp[r::VAT_C + vat]]);
    }
    let indexed = |desc: u32| desc >= 2;
    let arrays = [
        indexed(low >> 9 & 3),
        indexed(low >> 11 & 3),
        indexed(low >> 13 & 3),
        indexed(low >> 15 & 3),
        indexed(high & 3),
        indexed(high >> 2 & 3),
        indexed(high >> 4 & 3),
        indexed(high >> 6 & 3),
        indexed(high >> 8 & 3),
        indexed(high >> 10 & 3),
        indexed(high >> 12 & 3),
        indexed(high >> 14 & 3),
    ];
    for (array, _) in arrays.iter().enumerate().filter(|&(_, &used)| used) {
        out.extend([cp[r::ARRAY_BASE + array] & 0x3FFF_FFFF, cp[r::ARRAY_STRIDE + array] & 0xFF]);
    }
}

impl GeometryCache {
    pub fn new(check: bool) -> GeometryCache {
        GeometryCache {
            chunks: vec![Chunk::default(); CHUNKS],
            entries: FastMap::default(),
            by_address: FastMap::default(),
            next_id: 0,
            frame: 1,
            time: 1,
            epoch: 1,
            kept_bytes: 0,
            new_bytes: 0,
            scratch: Vec::new(),
            stats: GeometryStats::default(),
            check,
        }
    }

    pub fn checking(&self) -> bool {
        self.check
    }

    /// Starts frame `frame` (counting from 1).
    pub fn begin_frame(&mut self, frame: u64) {
        self.frame = frame as u32;
        self.begin_epoch();
        self.new_bytes = 0;
    }

    /// The console would see from here on what the game has rewritten: everything is looked at
    /// again. (The time moves on first, or what the list just before looked at would still count.)
    pub fn begin_epoch(&mut self) {
        self.time += 1;
        self.epoch = self.time;
    }

    /// A display list is called: the game may have written memory since the last one.
    pub fn begin_list(&mut self) {
        self.time += 1;
    }

    /// From when on a look at `chunk`, one of `first..=last`, still counts.
    #[inline]
    fn since(&self, chunk: u32, first: u32, last: u32) -> u64 {
        if chunk == first || chunk == last { self.time } else { self.epoch }
    }

    /// Hashes a chunk if it has not been hashed since the time `since`, noting whether it changed.
    #[inline]
    fn touch(&mut self, mem: Mem, chunk: u32, since: u64) {
        let c = &mut self.chunks[chunk as usize];
        if c.checked >= since {
            return;
        }
        let hash = mem.bytes(chunk_address(chunk), CHUNK_SIZE).map_or(0, |b| hash_block(b, 0));
        self.stats.hashed += CHUNK_SIZE as u64;
        if c.checked == 0 || hash != c.hash {
            c.changes = if c.checked == 0 || self.frame.saturating_sub(c.changed) > REPEAT_WITHIN { 1 } else { c.changes.saturating_add(1) };
            c.hash = hash;
            c.changed = self.frame;
            c.changed_at = self.time;
        }
        c.checked = self.time;
    }

    /// Whether every chunk in `ranges` has been the same for long enough, after looking at the
    /// ones that are due (`all`: at every one not looked at for this very list).
    fn all_stable(&mut self, mem: Mem, ranges: &[(u32, u32)], all: bool) -> bool {
        let mut stable = true;
        for &(first, last) in ranges {
            for chunk in first..=last {
                let since = if all { self.time } else { self.since(chunk, first, last) };
                self.touch(mem, chunk, since);
                let c = &self.chunks[chunk as usize];
                stable &= self.frame - c.changed >= if c.changes > 1 { STABLE_FRAMES } else { STABLE_FRAMES_NEW };
            }
        }
        stable
    }

    /// The chunks holding `len` bytes at `address`, added to `ranges`; false if they are not RAM.
    fn add_range(ranges: &mut Vec<(u32, u32)>, address: u32, len: u32) -> bool {
        let end = address.wrapping_add(len.max(1) - 1);
        let (Some(first), Some(last)) = (chunk_of(address), chunk_of(end)) else { return false };
        if last < first || !Mem::is_ram(address, len) {
            return false;
        }
        ranges.push((first, last));
        true
    }

    /// Finds the kept run that starts at `address`, is `len` bytes long and reads `layout`,
    /// if what it was made from is still as it was.
    pub fn find(&mut self, mem: Mem, address: u32, len: u32, layout: &[u32], dropped: &mut Vec<u64>) -> Option<Kept> {
        let entries = &self.entries;
        let id = *self.by_address.get(&address)?.iter().find(|id| entries.get(id).is_some_and(|e| e.len == len && *e.layout == *layout))?;
        let frame = self.frame;
        let e = self.entries.get_mut(&id)?;
        e.used = frame;
        let (built, deps) = (e.built, std::mem::take(&mut e.deps));
        let valid = deps.iter().all(|&(first, last)| {
            (first..=last).all(|chunk| {
                self.touch(mem, chunk, self.since(chunk, first, last));
                self.chunks[chunk as usize].changed_at <= built
            })
        });
        let e = self.entries.get_mut(&id)?;
        e.deps = deps;
        if valid {
            self.stats.hits += 1;
            return Some(e.kept);
        }
        self.stats.invalidated += 1;
        self.remove(id, dropped);
        None
    }

    fn remove(&mut self, id: u64, dropped: &mut Vec<u64>) {
        let Some(e) = self.entries.remove(&id) else { return };
        if let Some(ids) = self.by_address.get_mut(&e.address) {
            ids.retain(|&i| i != id);
            if ids.is_empty() {
                self.by_address.remove(&e.address);
            }
        }
        self.kept_bytes -= e.bytes;
        dropped.push(id);
    }

    /// What a run decoded to is known (`footprint` says what it read from arrays): keeps it
    /// under a new id if everything it was made from has been unchanged for long enough, and
    /// there is room. `bytes` is the size of what was decoded; `within_one` gives
    /// [`Kept::within_one`] of a run that is kept, and with checking on `reference` the decoded
    /// data itself.
    #[allow(clippy::too_many_arguments)]
    pub fn keep(
        &mut self,
        mem: Mem,
        address: u32,
        len: u32,
        layout: &[u32],
        footprint: &Footprint,
        run: Kept,
        bytes: usize,
        within_one: impl FnOnce() -> u8,
        reference: impl FnOnce() -> (Vec<u8>, Vec<u32>),
    ) -> Option<Kept> {
        let mut ranges = Vec::with_capacity(4);
        let mut inside = Self::add_range(&mut ranges, address, len) && !footprint.outside;
        for (_, lo, hi) in footprint.used() {
            inside &= Self::add_range(&mut ranges, lo, hi.wrapping_sub(lo));
        }
        // Looked at in any case, so that what changes often is known to.
        let stable = inside && self.all_stable(mem, &ranges, false);
        let room = bytes <= MAX_NEW_BYTES_PER_FRAME && self.new_bytes + bytes <= MAX_NEW_BYTES_PER_FRAME && self.kept_bytes + bytes <= MAX_KEPT_BYTES;
        // What is kept is what memory holds now, all of it: one more look, at the chunks an
        // earlier list's look still counted for. (Memory rewritten since, and put back as it was
        // before the next look, would leave the run as it is this moment for good.)
        if !stable || !room || !self.all_stable(mem, &ranges, true) {
            self.stats.streamed += 1;
            return None;
        }
        self.next_id += 1;
        let kept = Kept { id: self.next_id, within_one: within_one(), ..run };
        ranges.sort_unstable();
        ranges.dedup();
        let entry = Entry {
            kept,
            address,
            len,
            layout: layout.into(),
            deps: ranges.into(),
            built: self.time,
            used: self.frame,
            bytes,
            reference: self.check.then(|| Box::new(reference())),
        };
        self.by_address.entry(address).or_default().push(kept.id);
        self.entries.insert(kept.id, entry);
        self.kept_bytes += bytes;
        self.new_bytes += bytes;
        self.stats.kept += 1;
        Some(kept)
    }

    /// What a kept run decoded to when it was kept (only with checking on).
    pub fn reference(&self, id: u64) -> Option<&(Vec<u8>, Vec<u32>)> {
        self.entries.get(&id)?.reference.as_deref()
    }

    /// Drops what has not been used for a long time, listing it in `dropped`.
    pub fn sweep(&mut self, dropped: &mut Vec<u64>) {
        let frame = self.frame;
        let old: Vec<u64> = self.entries.iter().filter(|(_, e)| frame.saturating_sub(e.used) >= KEEP_FRAMES).map(|(&id, _)| id).collect();
        for id in old {
            self.remove(id, dropped);
        }
    }

    /// A scratch vector for [`layout_words`].
    pub fn take_scratch(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.scratch)
    }

    pub fn give_scratch(&mut self, scratch: Vec<u32>) {
        self.scratch = scratch;
    }

    /// Number of runs kept.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: u32 = 0x8000_4000;

    fn kept() -> Kept {
        Kept { id: 0, topology: Topology::Triangles, index_count: 3, source_offset: 0, draws: 1, vertices: 3, within_one: 0 }
    }

    /// Keeps a run of 64 bytes at `LIST` that read 16 bytes of array 0 at `array`.
    fn keep(cache: &mut GeometryCache, mem: Mem, array: u32, layout: &[u32]) -> Option<Kept> {
        let mut footprint = Footprint::default();
        footprint.arrays[0] = (array, array + 16);
        cache.keep(mem, LIST, 64, layout, &footprint, kept(), 100, || 0, || (Vec::new(), Vec::new()))
    }

    /// A run that read a whole model's array: `CHUNKS_READ` chunks from `MODEL`.
    const MODEL: u32 = 0x3000;
    const CHUNKS_READ: u32 = 8;

    fn keep_model(cache: &mut GeometryCache, mem: Mem) -> Option<Kept> {
        let mut footprint = Footprint::default();
        footprint.arrays[0] = (MODEL, MODEL + CHUNKS_READ * CHUNK_SIZE);
        cache.keep(mem, LIST, 64, &[1], &footprint, kept(), 100, || 0, || (Vec::new(), Vec::new()))
    }

    #[test]
    fn a_models_arrays_are_hashed_once_for_all_its_lists() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        cache.begin_frame(1);
        let id = keep_model(&mut cache, mem).unwrap().id;
        cache.begin_frame(2);
        let mut hashed = Vec::new();
        for _ in 0..3 {
            cache.begin_list();
            let before = cache.stats.hashed;
            assert_eq!(cache.find(mem, LIST, 64, &[1], &mut Vec::new()).map(|k| k.id), Some(id));
            hashed.push((cache.stats.hashed - before) / CHUNK_SIZE as u64);
        }
        // The list's own chunk, and the array: whole, then its two ends.
        assert_eq!(hashed, vec![1 + CHUNKS_READ as u64, 3, 3]);
    }

    #[test]
    fn an_array_rewritten_after_the_drawing_was_waited_for_is_noticed_in_the_same_frame() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        cache.begin_frame(1);
        let id = keep_model(&mut cache, mem).unwrap().id;
        cache.begin_frame(2);
        cache.begin_list();
        let mut dropped = Vec::new();
        assert!(cache.find(mem, LIST, 64, &[1], &mut dropped).is_some());
        cache.begin_epoch();
        mem.w8(MODEL + 3 * CHUNK_SIZE, 0x77);
        cache.begin_list();
        assert!(cache.find(mem, LIST, 64, &[1], &mut dropped).is_none());
        assert_eq!(dropped, vec![id]);
    }

    #[test]
    fn what_is_kept_is_what_memory_holds_as_it_is_kept() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        cache.begin_frame(1);
        let id = keep_model(&mut cache, mem).unwrap().id;
        cache.begin_frame(200);
        cache.begin_list();
        assert!(cache.find(mem, LIST, 64, &[1], &mut Vec::new()).is_some());
        // Rewritten with nothing said, and a second run made from it as it is now; then put back.
        let inside = MODEL + 3 * CHUNK_SIZE;
        mem.w8(inside, 0x77);
        cache.begin_list();
        let mut footprint = Footprint::default();
        footprint.arrays[0] = (MODEL, MODEL + CHUNKS_READ * CHUNK_SIZE);
        let second = LIST + 0x1000;
        let run = cache.keep(mem, second, 64, &[1], &footprint, kept(), 100, || 0, || (Vec::new(), Vec::new())).unwrap();
        mem.w8(inside, 0);
        cache.begin_frame(201);
        let mut dropped = Vec::new();
        assert!(cache.find(mem, second, 64, &[1], &mut dropped).is_none());
        assert!(cache.find(mem, LIST, 64, &[1], &mut dropped).is_none());
        assert_eq!(dropped, vec![run.id, id]);
    }

    /// Runs `frames` frames in which the run is looked for (and kept if it is not found).
    fn run(cache: &mut GeometryCache, mem: Mem, first: u64, frames: u64, layout: &[u32]) -> Vec<Option<u64>> {
        (first..first + frames)
            .map(|f| {
                cache.begin_frame(f);
                let mut dropped = Vec::new();
                cache.find(mem, LIST, 64, layout, &mut dropped).or_else(|| keep(cache, mem, 0x2000, layout)).map(|k| k.id)
            })
            .collect()
    }

    #[test]
    fn a_run_is_kept_once_its_memory_has_settled() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        let found = run(&mut cache, mem, 1, 14, &[1, 2]);
        // Kept as soon as it is seen, then found again.
        let id = found[0].unwrap();
        assert!(found.iter().all(|&f| f == Some(id)));
        assert_eq!((cache.stats.kept, cache.stats.hits), (1, 13));
    }

    #[test]
    fn a_changed_list_or_array_drops_the_run() {
        for (address, what) in [(LIST + 40, "list"), (0x2008, "array")] {
            let mem = Mem::new();
            let mut cache = GeometryCache::new(false);
            let found = run(&mut cache, mem, 1, 14, &[1, 2]);
            let id = found[13].unwrap();
            mem.w8(address, 0x55);
            cache.begin_frame(15);
            let mut dropped = Vec::new();
            assert!(cache.find(mem, LIST, 64, &[1, 2], &mut dropped).is_none(), "{what}");
            assert_eq!(dropped, vec![id], "{what}");
            // The changed memory is not kept again until it has settled once more.
            let again = run(&mut cache, mem, 15, 12, &[1, 2]);
            assert!(again[..STABLE_FRAMES as usize].iter().all(|f| f.is_none()), "{what}");
            assert!(again[STABLE_FRAMES as usize..].iter().all(|f| f.is_some_and(|n| n != id)), "{what}");
        }
    }

    #[test]
    fn an_array_rewritten_between_two_lists_of_a_frame_is_noticed() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        let found = run(&mut cache, mem, 1, 14, &[1, 2]);
        let id = found[13].unwrap();
        // Still the same frame: the game writes the array again before calling its next list.
        cache.begin_list();
        let mut dropped = Vec::new();
        assert!(cache.find(mem, LIST, 64, &[1, 2], &mut dropped).is_some());
        mem.w8(0x2004, 0x77);
        cache.begin_list();
        assert!(cache.find(mem, LIST, 64, &[1, 2], &mut dropped).is_none());
        assert_eq!(dropped, vec![id]);
    }

    #[test]
    fn memory_that_changes_every_frame_is_kept_only_when_first_seen() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        for f in 1..40u64 {
            // Rewritten twice in a frame, before and after the run is looked for.
            mem.w8(0x2004, f as u8);
            cache.begin_frame(f);
            let mut dropped = Vec::new();
            assert!(cache.find(mem, LIST, 64, &[1, 2], &mut dropped).is_none());
            assert_eq!(keep(&mut cache, mem, 0x2000, &[1, 2]).is_some(), f == 1, "frame {f}");
            mem.w8(0x2004, !(f as u8));
        }
        assert_eq!((cache.stats.kept, cache.stats.streamed), (1, 38));
    }

    #[test]
    fn other_descriptors_are_other_runs() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        let a = run(&mut cache, mem, 1, 12, &[1, 2])[11].unwrap();
        // The same list under other descriptors misses, and is kept next to the first.
        let b = run(&mut cache, mem, 13, 12, &[1, 3]);
        assert!(b[0].is_some_and(|b| b != a));
        assert!(b[11].is_some_and(|b| b != a));
        assert_eq!(run(&mut cache, mem, 25, 1, &[1, 2])[0], Some(a));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn unused_runs_are_dropped_after_a_while() {
        let mem = Mem::new();
        let mut cache = GeometryCache::new(false);
        let id = run(&mut cache, mem, 1, 12, &[1, 2])[11].unwrap();
        cache.begin_frame(12 + KEEP_FRAMES as u64 - 1);
        let mut dropped = Vec::new();
        cache.sweep(&mut dropped);
        assert!(dropped.is_empty());
        cache.begin_frame(12 + KEEP_FRAMES as u64);
        cache.sweep(&mut dropped);
        assert_eq!(dropped, vec![id]);
        assert!(cache.is_empty());
    }
}
