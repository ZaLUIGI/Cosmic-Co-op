//! What is in a save: 12,448 bytes of big-endian data. After a checksum, a version, the number of
//! blocks and the size come the blocks' names and places; `userN` is the progress of the game's
//! file N and `configN` what its file select shows of it.

use std::collections::HashMap;

/// The save's length, which its header repeats.
pub const SAVE_SIZE: usize = 0x30A0;
/// The save's header: checksum, version, block count, size, then the blocks' names and offsets.
pub const HEADER_SIZE: usize = 0x80;
pub const BLOCK_NAMES: [&str; 7] = ["user1", "config1", "user2", "config2", "user3", "config3", "sysconf"];
pub const FILE_COUNT: usize = 3;
const VERSION: u32 = 3;
/// The console's timer ticks in a second.
const TIMER_CLOCK: u64 = 60_750_000;
/// A clock that was never set counts from the start of 2000. The game is from 2010.
const CLOCK_SET: u64 = 10 * 365 * 86_400;

/// One of the game's three files, once begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameFile {
    pub stars: u32,
    /// How many of the stars are Green Stars; 0 until the disc's list of them is known.
    pub green_stars: u32,
    /// When it was last saved, in seconds of the console's clock.
    pub saved: Option<u64>,
}

/// Which scenarios of each galaxy have a Green Star, by the galaxy's hash ([`galaxy_hash`]): bit
/// `s` of a galaxy's mask is scenario `s + 1`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GreenStars(HashMap<u16, u32>);

impl GreenStars {
    pub fn new(masks: impl IntoIterator<Item = (u16, u32)>) -> GreenStars {
        GreenStars(masks.into_iter().filter(|&(_, mask)| mask != 0).collect())
    }

    /// How many of the stars won in a galaxy (`won` has the bits of its scenarios) are green.
    fn among(&self, galaxy: u16, won: u32) -> u32 {
        self.0.get(&galaxy).map_or(0, |green| (green & won).count_ones())
    }
}

/// What the save and the game's lists call a galaxy by: the low 16 bits of the hash of its name.
pub fn galaxy_hash(name: &str) -> u16 {
    name.bytes().fold(0u32, |hash, letter| hash.wrapping_mul(31).wrapping_add(letter as i8 as u32)) as u16
}

/// The files of a save, or `None` if the game would not take `bytes` for one.
pub fn files(bytes: &[u8]) -> Option<[Option<GameFile>; FILE_COUNT]> {
    files_with(bytes, &GreenStars::default())
}

/// [`files`], counting the Green Stars among `green`.
pub fn files_with(bytes: &[u8], green: &GreenStars) -> Option<[Option<GameFile>; FILE_COUNT]> {
    let places = block_places(bytes)?;
    let mut files = [None; FILE_COUNT];
    for (n, file) in files.iter_mut().enumerate() {
        let user = chunks(&bytes[places[2 * n]..places[2 * n + 1]])?;
        let config = chunks(&bytes[places[2 * n + 1]..places[2 * n + 2]])?;
        if *chunk(&config, b"CONF")?.get(BEGUN_AT)? == 0 {
            continue;
        }
        let won = chunk(&user, b"GALA").and_then(won_scenarios).unwrap_or_default();
        let stars = won.iter().map(|&(_, mask)| mask.count_ones()).sum();
        let green_stars = won.iter().map(|&(galaxy, mask)| green.among(galaxy, mask)).sum();
        let ticks = chunk(&config, b"MISC").and_then(|misc| misc.get(12..20)).and_then(|t| t.try_into().ok()).map(u64::from_be_bytes);
        *file = Some(GameFile { stars, green_stars, saved: ticks.map(|t| t / TIMER_CLOCK).filter(|&t| t > CLOCK_SET) });
    }
    Some(files)
}

/// Where a `CONF` chunk says that its file has been begun.
const BEGUN_AT: usize = 12;

/// The save with its file `n` as file 1, and no other file begun.
pub fn only_file(bytes: &[u8], n: usize) -> Option<Vec<u8>> {
    let places = block_places(bytes)?;
    let from = bytes.get(places[2 * n]..places[2 * n + 2])?;
    let mut out = bytes.to_vec();
    out.get_mut(places[0]..places[2]).filter(|to| to.len() == from.len())?.copy_from_slice(from);
    for other in 1..FILE_COUNT {
        let start = places[2 * other + 1];
        let begun = chunk_place(&bytes[start..places[2 * other + 2]], b"CONF")? + BEGUN_AT;
        out[start + begun] = 0;
    }
    seal(&mut out);
    Some(out)
}

/// Why `bytes` cannot be one of the game's saves, or `None` if it can.
pub fn why_not_a_save(bytes: &[u8]) -> Option<String> {
    let word = |at| be32(bytes, at);
    if bytes.len() != SAVE_SIZE {
        return Some(format!("{} bytes, not {SAVE_SIZE}", bytes.len()));
    }
    if word(4) != Some(VERSION) {
        return Some(format!("header version {}, not {VERSION}", word(4).unwrap_or(0)));
    }
    if word(12) != Some(SAVE_SIZE as u32) {
        return Some(format!("header size field {}, not {SAVE_SIZE}", word(12).unwrap_or(0)));
    }
    if word(0) != Some(checksum(bytes)) {
        return Some("checksum mismatch (damaged or edited file)".into());
    }
    block_places(bytes).is_none().then(|| "its blocks are not the game's".into())
}

/// Puts the check number in that `bytes` should have.
pub fn seal(bytes: &mut [u8]) {
    let sum = checksum(bytes);
    bytes[..4].copy_from_slice(&sum.to_be_bytes());
}

/// Where each block begins, and the save ends.
fn block_places(bytes: &[u8]) -> Option<[usize; BLOCK_NAMES.len() + 1]> {
    let word = |at| be32(bytes, at);
    let whole = bytes.len() == SAVE_SIZE && word(0)? == checksum(bytes);
    if !whole || word(4)? != VERSION || word(8)? as usize != BLOCK_NAMES.len() || word(12)? as usize != SAVE_SIZE {
        return None;
    }
    let mut places = [SAVE_SIZE; BLOCK_NAMES.len() + 1];
    for (i, name) in BLOCK_NAMES.iter().enumerate() {
        let entry = 16 + 16 * i;
        if !bytes[entry..].starts_with(name.as_bytes()) {
            return None;
        }
        places[i] = word(entry + 12)? as usize;
    }
    (places[0] >= HEADER_SIZE && places.is_sorted()).then_some(places)
}

fn chunk_place(block: &[u8], tag: &[u8; 4]) -> Option<usize> {
    let whole = chunk(&chunks(block)?, tag)?;
    Some(whole.as_ptr() as usize - block.as_ptr() as usize)
}

/// The save's check number: the sum of its 16-bit words after it in the upper half, the sum of
/// their complements in the lower half.
pub fn checksum(bytes: &[u8]) -> u32 {
    let (mut sum, mut inverse) = (0u16, 0u16);
    for word in bytes.get(4..).unwrap_or_default().chunks_exact(2) {
        let w = u16::from_be_bytes([word[0], word[1]]);
        sum = sum.wrapping_add(w);
        inverse = inverse.wrapping_add(!w);
    }
    u32::from(sum) << 16 | u32::from(inverse)
}

pub fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The chunks of a block: tag and the whole chunk.
pub fn chunks(block: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    if block.len() < 4 || block[0] != 2 {
        return None;
    }
    let mut at = 4;
    let mut found = Vec::new();
    for _ in 0..block[1] {
        let total = be32(block, at + 8)? as usize;
        if total < 12 || at + total > block.len() {
            return None;
        }
        found.push((&block[at..at + 4], &block[at..at + total]));
        at += total;
    }
    Some(found)
}

pub fn chunk<'a>(chunks: &[(&[u8], &'a [u8])], tag: &[u8; 4]) -> Option<&'a [u8]> {
    chunks.iter().find(|(t, _)| t == tag).map(|(_, whole)| *whole)
}

/// The Power Stars in a `GALA` chunk.
pub fn count_stars(gala: &[u8]) -> Option<u32> {
    Some(won_scenarios(gala)?.iter().map(|&(_, mask)| mask.count_ones()).sum())
}

/// The scenarios with a Power Star won in a `GALA` chunk: each galaxy's hash and a mask with the
/// bit of every scenario won. The records start after a short header whose length is not worked
/// out here: the start is the first place from which the records follow one another exactly to
/// the end of the chunk, as many as the chunk says.
fn won_scenarios(gala: &[u8]) -> Option<Vec<(u16, u32)>> {
    let body = gala.get(12..)?;
    let count = usize::from(be16(body, 0)?);
    if count == 0 {
        return None;
    }
    (2..body.len().min(96)).find_map(|start| walk_records(body, start, count))
}

/// A galaxy's record: its hash, the record's length, the number of its scenarios and two more
/// bytes, then six bytes for each scenario, whose last byte has its lowest bit set once the star is won.
fn walk_records(body: &[u8], start: usize, count: usize) -> Option<Vec<(u16, u32)>> {
    let mut at = start;
    let mut galaxies = Vec::with_capacity(count);
    for _ in 0..count {
        let missions = usize::from(*body.get(at + 4)?);
        let size = usize::from(be16(body, at + 2)?);
        if size != 7 + 6 * missions || at + size > body.len() {
            return None;
        }
        let won = (0..missions.min(32)).filter(|&m| body[at + 12 + 6 * m] & 1 != 0).fold(0u32, |mask, m| mask | 1 << m);
        galaxies.push((be16(body, at)?, won));
        at += size;
    }
    (at == body.len()).then_some(galaxies)
}
