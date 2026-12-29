//! WIA and RVZ images: Dolphin's compressed disc formats (`docs/WiaAndRvz.md` in Dolphin's
//! source describes them; the layout here follows it and Dolphin's `WIABlob.cpp`).
//!
//! The disc is cut into chunks, each stored as a group: compressed by the image's method (or,
//! in RVZ, stored as it is where that came out smaller), and in RVZ its runs of the disc's junk
//! filler replaced by the seed that makes them again ([`Junk`]). What is outside the partitions
//! (the disc header, the partition table, each partition's ticket and TMD) is kept as on the
//! disc. The partitions' data is kept decrypted, without its hashes: 0x7C00 bytes of each
//! 0x8000-byte cluster. So the clusters are handed to the partition reader as they are
//! ([`DiscImage::read_decrypted_cluster`]), and no key is needed to read them; the encrypted
//! clusters themselves (which would have to be made again, hashes and all) are never read here.

use crate::container::DiscImage;
use crate::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// A cluster on the disc, and its data without the hashes.
const SECTOR: u64 = 0x8000;
const SECTOR_DATA: u64 = 0x7C00;
/// The partition data a hash-exception list is kept for: 64 clusters (2 MiB of the disc).
const EXCEPTION_SPAN: u64 = 0x20_0000;
/// One hash exception: where in the cluster's hashes, and the hash.
const EXCEPTION_SIZE: usize = 2 + 20;
/// The most a table may take, compressed or not, and the most groups and entries: far beyond a
/// Wii disc's (two layers, 8.5 GB, in chunks of 32 KiB at the least).
const MAX_TABLE: usize = 64 << 20;
const MAX_ENTRIES: u32 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    None,
    Purge,
    Bzip2,
    Lzma,
    Lzma2,
    Zstd,
}

/// Disc bytes kept as on the disc, from `start` to `end`, in `groups` groups from `group`.
#[derive(Clone, Copy, Debug)]
struct RawData {
    start: u64,
    end: u64,
    group: u32,
    groups: u32,
}

/// Clusters of a partition, `sectors` from `first` (counted from the start of the disc), kept
/// decrypted in `groups` groups from `group`. `base` is the first cluster of the partition's
/// data: the junk filler is made from the place in the partition's data (see [`Junk`]).
#[derive(Clone, Copy, Debug)]
struct PartData {
    first: u64,
    sectors: u64,
    group: u32,
    groups: u32,
    base: u64,
}

/// Where a group is in the file and how it is kept.
#[derive(Clone, Copy, Debug)]
struct Group {
    offset: u64,
    size: u32,
    /// Compressed by the image's method (always so in WIA but for the method None).
    compressed: bool,
    /// RVZ: the size of its data packed, before the junk filler is made again; 0 for none.
    packed: u32,
}

/// A WIA or RVZ image.
pub struct Wia {
    file: File,
    rvz: bool,
    method: Method,
    /// The method's settings: LZMA's properties byte and dictionary size, LZMA2's dictionary.
    props: Vec<u8>,
    chunk: u64,
    /// The disc's first 0x80 bytes.
    head: [u8; 0x80],
    raw: Vec<RawData>,
    parts: Vec<PartData>,
    groups: Vec<Group>,
    /// The group read last, as it is once unpacked, and how it was asked for: its index, size,
    /// exception lists and place (a damaged image may have one group asked for two ways).
    cached: Option<((u32, usize, usize, u64), Vec<u8>)>,
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(b[at..at + 2].try_into().unwrap())
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

fn bad(what: impl Into<String>) -> Error {
    Error::Format(what.into())
}

impl Wia {
    pub fn open(mut file: File) -> Result<Self> {
        let mut first = [0u8; 0x48];
        file.read_exact(&mut first)?;
        let rvz = match &first[0..4] {
            b"WIA\x01" => false,
            b"RVZ\x01" => true,
            _ => return Err(bad("not a WIA or RVZ file")),
        };
        let kind = if rvz { "RVZ" } else { "WIA" };
        // The oldest reader version the file says it can be read by.
        if be32(&first, 0x08) > 0x0100_0000 {
            return Err(bad(format!("this {kind} image needs a newer reader (version {:08x})", be32(&first, 0x08))));
        }
        if (be32(&first, 0x0C) as usize) < 0xDC {
            return Err(bad(format!("the {kind} image's disc description is cut short")));
        }
        let mut disc = [0u8; 0xDC];
        file.read_exact(&mut disc)?;
        let method = match be32(&disc, 0x04) {
            0 => Method::None,
            1 if !rvz => Method::Purge,
            2 => Method::Bzip2,
            3 => Method::Lzma,
            4 => Method::Lzma2,
            5 if rvz => Method::Zstd,
            other => return Err(bad(format!("unknown {kind} compression {other}"))),
        };
        let chunk = be32(&disc, 0x0C) as u64;
        let chunk_ok = if chunk < EXCEPTION_SPAN { rvz && chunk >= SECTOR && chunk.is_power_of_two() } else { chunk % EXCEPTION_SPAN == 0 };
        if !chunk_ok || chunk > 1 << 30 {
            return Err(bad(format!("unsupported {kind} chunk size {chunk:#x}")));
        }
        let mut head = [0u8; 0x80];
        head.copy_from_slice(&disc[0x10..0x90]);
        let props = disc[0xD5..0xD5 + (disc[0xD4] as usize).min(7)].to_vec();
        let mut wia = Wia { file, rvz, method, props, chunk, head, raw: Vec::new(), parts: Vec::new(), groups: Vec::new(), cached: None };

        // The partitions, as they are.
        let (parts, part_size, part_at) = (be32(&disc, 0x90), be32(&disc, 0x94) as usize, be64(&disc, 0x98));
        if parts > 64 || (parts > 0 && part_size < 0x30) {
            return Err(bad(format!("implausible {kind} partition table ({parts} of {part_size} bytes)")));
        }
        let table = if parts > 0 { wia.read_stored(part_at, parts as usize * part_size)? } else { Vec::new() };
        for entry in table.chunks_exact(part_size.max(1)) {
            let base = be32(entry, 0x10) as u64;
            for data in [&entry[0x10..0x20], &entry[0x20..0x30]] {
                let part = PartData { first: be32(data, 0) as u64, sectors: be32(data, 4) as u64, group: be32(data, 8), groups: be32(data, 12), base };
                if part.sectors == 0 {
                    continue;
                }
                if part.group.checked_add(part.groups).is_none() || part.first < base {
                    return Err(bad(format!("a partition of the {kind} image is described wrongly")));
                }
                wia.parts.push(part);
            }
        }

        // The disc bytes kept as they are, and the groups: each table compressed as the groups are.
        let (raws, raw_at, raw_size) = (be32(&disc, 0xB4), be64(&disc, 0xB8), be32(&disc, 0xC0) as usize);
        let (groups, group_at, group_size) = (be32(&disc, 0xC4), be64(&disc, 0xC8), be32(&disc, 0xD0) as usize);
        if raws > MAX_ENTRIES || groups > MAX_ENTRIES {
            return Err(bad(format!("implausible {kind} tables ({raws} entries, {groups} groups)")));
        }
        let stored = wia.read_stored(raw_at, raw_size)?;
        let table = wia.decompress_table(&stored, raws as usize * 0x18)?;
        for entry in table.chunks_exact(0x18) {
            let (offset, size, group, groups) = (be64(entry, 0), be64(entry, 8), be32(entry, 0x10), be32(entry, 0x14));
            // The first starts after the 0x80 bytes the disc description keeps, and its group
            // holds them all the same: a group starts on a cluster.
            let start = offset / SECTOR * SECTOR;
            let end = offset.checked_add(size).filter(|_| group.checked_add(groups).is_some());
            let Some(end) = end else { return Err(bad(format!("a part of the {kind} image's disc is described wrongly"))) };
            wia.raw.push(RawData { start, end, group, groups });
        }
        let entry_size = if rvz { 12 } else { 8 };
        let stored = wia.read_stored(group_at, group_size)?;
        let table = wia.decompress_table(&stored, groups as usize * entry_size)?;
        for entry in table.chunks_exact(entry_size) {
            let size = be32(entry, 4);
            wia.groups.push(if rvz {
                Group { offset: (be32(entry, 0) as u64) << 2, size: size & 0x7FFF_FFFF, compressed: size & 0x8000_0000 != 0, packed: be32(entry, 8) }
            } else {
                Group { offset: (be32(entry, 0) as u64) << 2, size, compressed: method != Method::None, packed: 0 }
            });
        }
        Ok(wia)
    }

    /// `size` bytes of the file at `offset`.
    fn read_stored(&mut self, offset: u64, size: usize) -> Result<Vec<u8>> {
        if size > MAX_TABLE {
            return Err(bad(format!("a part of the image of {} MiB, too large to be one", size >> 20)));
        }
        let mut bytes = vec![0u8; size];
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    /// A table, `size` bytes once out of the image's method.
    fn decompress_table(&self, stored: &[u8], size: usize) -> Result<Vec<u8>> {
        let mut table = match self.method {
            Method::None => stored.to_vec(),
            Method::Purge => purged(stored, size)?,
            method => decompress(method, &self.props, stored, size)?,
        };
        if table.len() < size {
            return Err(bad("a table of the image is cut short"));
        }
        table.truncate(size);
        Ok(table)
    }

    /// The data of group `index`: `size` bytes (the disc bytes it covers, or for a partition's
    /// clusters their data without the hashes), after `lists` hash-exception lists, its junk
    /// filler made from the place `place` its data starts at.
    fn group(&mut self, index: u32, size: usize, lists: usize, place: u64) -> Result<&[u8]> {
        let asked = (index, size, lists, place);
        if self.cached.as_ref().is_none_or(|(cached, _)| *cached != asked) {
            self.cached = None;
            let data = self.read_group(index, size, lists, place)?;
            self.cached = Some((asked, data));
        }
        Ok(&self.cached.as_ref().unwrap().1)
    }

    fn read_group(&mut self, index: u32, size: usize, lists: usize, place: u64) -> Result<Vec<u8>> {
        let group = *self.groups.get(index as usize).ok_or_else(|| bad(format!("the image has no group {index}")))?;
        // Nothing kept: all zeros, and no hash exceptions.
        if group.size == 0 {
            return Ok(vec![0; size]);
        }
        let stored = self.read_stored(group.offset, group.size as usize)?;
        let method = if group.compressed { self.method } else { Method::None };
        // What comes out of the method: the packed data in RVZ, else the data. Packed, the data
        // takes a few bytes more at the most (a size before each run, a seed for each run of
        // filler): far less than twice as many.
        if group.packed as usize > 2 * size + 0x1_0000 {
            return Err(bad(format!("group {index} of the image claims {} bytes packed, for {size}", group.packed)));
        }
        let wanted = if group.packed != 0 { group.packed as usize } else { size };
        let data = match method {
            // The exception lists as they are before the data, padded to four bytes.
            Method::None | Method::Purge => {
                let at = after_lists(&stored, lists)?;
                let at = if lists > 0 { at.next_multiple_of(4) } else { at };
                let body = stored.get(at..).ok_or_else(|| bad("a group of the image is cut short"))?;
                if method == Method::Purge { purged(body, wanted)? } else { body.to_vec() }
            }
            // The exception lists compressed with the data, before it.
            method => {
                let bound = wanted + lists * (2 + EXCEPTION_SIZE * 0x1000) + 0x1000;
                let all = decompress(method, &self.props, &stored, bound)?;
                let at = after_lists(&all, lists)?;
                all[at..].to_vec()
            }
        };
        let mut data = if group.packed != 0 { unpack(&data, size, place)? } else { data };
        if data.len() < size {
            return Err(bad(format!("group {index} of the image is cut short")));
        }
        data.truncate(size);
        Ok(data)
    }

    /// The disc bytes kept as they are that `offset` falls in: the entry, and which of its
    /// groups.
    fn raw_at(&self, offset: u64) -> Option<(RawData, u64)> {
        let raw = *self.raw.iter().find(|raw| (raw.start..raw.end).contains(&offset))?;
        Some((raw, (offset - raw.start) / self.chunk))
    }

    /// Clusters per group of a partition's data.
    fn sectors_per_group(&self) -> u64 {
        (self.chunk / SECTOR).max(1)
    }
}

impl DiscImage for Wia {
    fn read_at(&mut self, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let n;
            if let Some((raw, k)) = self.raw_at(offset) {
                if k >= raw.groups as u64 {
                    return Err(bad(format!("the image's groups end before disc offset {offset:#x}")));
                }
                let start = raw.start + k * self.chunk;
                let size = self.chunk.min(raw.end - start);
                let within = (offset - start) as usize;
                n = buf.len().min(size as usize - within);
                let data = self.group(raw.group + k as u32, size as usize, 0, start)?;
                let part = data.get(within..within + n).ok_or_else(|| bad("a group of the image is cut short"))?;
                buf[..n].copy_from_slice(part);
            } else if offset < 0x80 {
                n = buf.len().min(0x80 - offset as usize);
                buf[..n].copy_from_slice(&self.head[offset as usize..offset as usize + n]);
            } else if self.parts.iter().any(|part| (part.first * SECTOR..(part.first + part.sectors) * SECTOR).contains(&offset)) {
                return Err(bad("this image keeps the partitions' data decrypted: it is read through the partition"));
            } else {
                // Not kept: nothing the disc needs is there. Up to whatever is kept next.
                let next = self.raw.iter().map(|raw| raw.start).chain(self.parts.iter().map(|part| part.first * SECTOR)).filter(|&s| s > offset).min();
                n = next.map_or(buf.len(), |next| buf.len().min((next - offset) as usize));
                buf[..n].fill(0);
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }

    fn kind(&self) -> &'static str {
        if self.rvz { "RVZ" } else { "WIA" }
    }

    fn read_decrypted_cluster(&mut self, data_offset: u64, cluster: u64, out: &mut [u8]) -> Option<Result<()>> {
        let sector = data_offset / SECTOR + cluster;
        let Some(part) = self.parts.iter().copied().find(|part| (part.first..part.first + part.sectors).contains(&sector)) else {
            out.fill(0);
            return Some(Ok(()));
        };
        let per_group = self.sectors_per_group();
        let (k, within) = ((sector - part.first) / per_group, (sector - part.first) % per_group);
        if k >= part.groups as u64 {
            return Some(Err(bad(format!("the image's groups end before cluster {cluster}"))));
        }
        let sectors = per_group.min(part.sectors - k * per_group);
        let lists = (self.chunk / EXCEPTION_SPAN).max(1) as usize;
        let place = (part.first - part.base + k * per_group) * SECTOR_DATA;
        let at = (within * SECTOR_DATA) as usize;
        Some(self.group(part.group + k as u32, (sectors * SECTOR_DATA) as usize, lists, place).and_then(|data| {
            out.copy_from_slice(data.get(at..at + SECTOR_DATA as usize).ok_or_else(|| bad("a group of the image is cut short"))?);
            Ok(())
        }))
    }

    fn keeps_decrypted(&self) -> bool {
        true
    }
}

/// Where the data starts after `lists` hash-exception lists at the start of `bytes`.
fn after_lists(bytes: &[u8], lists: usize) -> Result<usize> {
    let mut at = 0;
    for _ in 0..lists {
        let count = bytes.get(at..at + 2).map(|b| be16(b, 0) as usize).ok_or_else(|| bad("a group's hash exceptions are cut short"))?;
        at += 2 + count * EXCEPTION_SIZE;
    }
    if at > bytes.len() {
        return Err(bad("a group's hash exceptions are cut short"));
    }
    Ok(at)
}

/// WIA's Purge method: the runs of bytes that are not zero, each its place and size (32 bits
/// each) and the bytes, then a SHA-1 of it all (not checked here); the rest is zeros.
fn purged(stored: &[u8], size: usize) -> Result<Vec<u8>> {
    let body = stored.len().checked_sub(20).map(|end| &stored[..end]).ok_or_else(|| bad("a purged part of the image is cut short"))?;
    let mut out = vec![0u8; size];
    let mut at = 0;
    while at < body.len() {
        let head = body.get(at..at + 8).ok_or_else(|| bad("a purged run is cut short"))?;
        let (place, length) = (be32(head, 0) as usize, be32(head, 4) as usize);
        let bytes = body.get(at + 8..at + 8 + length).ok_or_else(|| bad("a purged run is cut short"))?;
        let to = out.get_mut(place..place + length).ok_or_else(|| bad("a purged run is outside its part"))?;
        to.copy_from_slice(bytes);
        at += 8 + length;
    }
    Ok(out)
}

/// `stored`, decompressed by `method` (with its settings `props`): at most `bound` bytes.
fn decompress(method: Method, props: &[u8], stored: &[u8], bound: usize) -> Result<Vec<u8>> {
    let failed = |what: &str, e: &dyn std::fmt::Display| bad(format!("a {what} part of the image cannot be decompressed: {e}"));
    match method {
        Method::None => Ok(stored.to_vec()),
        Method::Purge => purged(stored, bound),
        Method::Bzip2 => {
            let mut out = Vec::new();
            bzip2::read::BzDecoder::new(stored).take(bound as u64).read_to_end(&mut out).map_err(|e| failed("bzip2", &e))?;
            Ok(out)
        }
        Method::Zstd => {
            // The frame decoder driven a megabyte at a time: through the streaming one's `Read`,
            // each small read was a step of its own, and a group of 2 MiB took four times as long
            // as Dolphin takes. One frame; whatever follows it is not read.
            use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
            let mut decoder = FrameDecoder::new();
            let mut input = stored;
            decoder.init(&mut input).map_err(|e| failed("Zstandard", &e))?;
            let mut out = Vec::with_capacity(bound.min(4 << 20));
            loop {
                decoder.decode_blocks(&mut input, BlockDecodingStrategy::UptoBytes(1 << 20)).map_err(|e| failed("Zstandard", &e))?;
                if let Some(bytes) = decoder.collect() {
                    out.extend_from_slice(&bytes);
                }
                if out.len() >= bound || decoder.is_finished() {
                    break;
                }
            }
            if let Some(bytes) = decoder.collect() {
                out.extend_from_slice(&bytes);
            }
            out.truncate(bound);
            Ok(out)
        }
        Method::Lzma | Method::Lzma2 => {
            use liblzma::stream::{Action, Filters, LzmaOptions, Status, Stream};
            let mut options = LzmaOptions::new_preset(6).map_err(|e| failed("LZMA", &e))?;
            let mut filters = Filters::new();
            if method == Method::Lzma {
                // The properties byte (lc, lp and pb), then the dictionary size, little-endian.
                let [byte, d0, d1, d2, d3] = props.get(..5).and_then(|p| <[u8; 5]>::try_from(p).ok()).ok_or_else(|| bad("the image's LZMA settings are missing"))?;
                if byte >= 9 * 5 * 5 {
                    return Err(bad("the image's LZMA settings are not LZMA's"));
                }
                let (lc, lp, pb) = (byte % 9, byte / 9 % 5, byte / 45);
                options.literal_context_bits(lc.into()).literal_position_bits(lp.into()).position_bits(pb.into());
                options.dict_size(u32::from_le_bytes([d0, d1, d2, d3]));
                filters.lzma1(&options);
            } else {
                let p = *props.first().ok_or_else(|| bad("the image's LZMA2 settings are missing"))? as u32;
                if p > 40 {
                    return Err(bad("the image's LZMA2 settings are not LZMA2's"));
                }
                options.dict_size(if p == 40 { u32::MAX } else { (2 | (p & 1)) << (p / 2 + 11) });
                filters.lzma2(&options);
            }
            let mut stream = Stream::new_raw_decoder(&filters).map_err(|e| failed("LZMA", &e))?;
            let mut out = Vec::new();
            let mut input = stored;
            // Until it ends, or the input is used up and nothing more comes: the image's
            // streams may or may not have an end mark. The room it writes in grows as it
            // fills, up to the bound.
            while out.len() < bound {
                if out.len() == out.capacity() {
                    out.reserve_exact((out.capacity().max(stored.len()).max(1 << 16)).min(bound - out.len()));
                }
                let (read, written) = (stream.total_in(), out.len());
                let status = stream.process_vec(input, &mut out, Action::Run).map_err(|e| failed("LZMA", &e))?;
                input = &input[(stream.total_in() - read) as usize..];
                if status == Status::StreamEnd || (stream.total_in() == read && out.len() == written) {
                    break;
                }
            }
            Ok(out)
        }
    }
}

/// RVZ's packed data: runs, each a 32-bit size, then that many bytes as they are or, with the
/// size's top bit set, the seed of junk filler of that size ([`Junk`]); `place` is where the
/// data starts (on the disc, or in a partition's data), which the filler is made from.
fn unpack(packed: &[u8], size: usize, mut place: u64) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut at = 0;
    while out.len() < size && at + 4 <= packed.len() {
        let word = be32(packed, at);
        at += 4;
        let length = (word & 0x7FFF_FFFF) as usize;
        if length > size - out.len() {
            return Err(bad("a packed run of the image is longer than its group"));
        }
        if word & 0x8000_0000 != 0 {
            let seed = packed.get(at..at + Junk::SEED_BYTES).ok_or_else(|| bad("a packed run's seed is cut short"))?;
            at += Junk::SEED_BYTES;
            let mut junk = Junk::new(seed.try_into().unwrap());
            junk.skip((place % SECTOR) as usize);
            junk.fill(&mut out, length);
        } else {
            let bytes = packed.get(at..at + length).ok_or_else(|| bad("a packed run is cut short"))?;
            out.extend_from_slice(bytes);
            at += length;
        }
        place += length as u64;
    }
    Ok(out)
}

/// The filler Wii and GameCube discs have where nothing is, made by a lagged Fibonacci
/// generator from 17 words of seed (as Dolphin's `LaggedFibonacciGenerator` makes it).
struct Junk {
    /// Its 521 words, each as its four bytes come out, most significant first.
    words: [u32; Junk::K],
    /// The next byte to come out.
    at: usize,
}

impl Junk {
    const K: usize = 521;
    const J: usize = 32;
    const SEED_WORDS: usize = 17;
    const SEED_BYTES: usize = 4 * Junk::SEED_WORDS;
    const BYTES: usize = 4 * Junk::K;

    fn new(seed: &[u8; Junk::SEED_BYTES]) -> Junk {
        let mut words = [0u32; Junk::K];
        for (i, word) in seed.chunks_exact(4).enumerate() {
            words[i] = u32::from_be_bytes(word.try_into().unwrap());
        }
        for i in Junk::SEED_WORDS..Junk::K {
            words[i] = (words[i - 17] << 23) ^ (words[i - 16] >> 9) ^ words[i - 1];
        }
        // The third byte of each word comes from two bits further up than the others.
        for word in &mut words {
            *word = (*word & 0xFF00_FFFF) | ((*word >> 2) & 0x00FF_0000);
        }
        let mut junk = Junk { words, at: 0 };
        for _ in 0..4 {
            junk.step();
        }
        junk
    }

    fn step(&mut self) {
        for i in 0..Junk::J {
            self.words[i] ^= self.words[i + Junk::K - Junk::J];
        }
        for i in Junk::J..Junk::K {
            self.words[i] ^= self.words[i - Junk::J];
        }
    }

    /// Passes over `count` bytes.
    fn skip(&mut self, count: usize) {
        self.at += count;
        while self.at >= Junk::BYTES {
            self.step();
            self.at -= Junk::BYTES;
        }
    }

    /// Adds the next `count` bytes to `out`.
    fn fill(&mut self, out: &mut Vec<u8>, mut count: usize) {
        while count > 0 {
            let byte = self.words[self.at / 4].to_be_bytes()[self.at % 4];
            out.push(byte);
            count -= 1;
            self.at += 1;
            if self.at == Junk::BYTES {
                self.step();
                self.at = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wii::{DiscHeader, PartitionInfo, PartitionReader, read_partition_table};
    use std::io::Write;

    /// The partition starts at 0x50000 on the disc, its header there, its data at 0x60000:
    /// clusters 12 on, `CLUSTERS` of them.
    const PART: u64 = 0x5_0000;
    const DATA: u64 = 0x6_0000;
    const CLUSTERS: u64 = 3;

    /// What the test disc's partition holds, decrypted: a game header, then bytes from a pattern.
    fn partition_data() -> Vec<u8> {
        let mut data: Vec<u8> = (0..CLUSTERS * SECTOR_DATA).map(|i| (i * 7 % 251) as u8).collect();
        data[..6].copy_from_slice(b"SB4E01");
        data[0x18..0x1C].copy_from_slice(&0x5D1C_9EA3u32.to_be_bytes());
        data
    }

    /// The disc outside the partition's data: the header, the partition table and the
    /// partition's header.
    fn disc_head() -> Vec<u8> {
        let mut disc = vec![0u8; DATA as usize];
        disc[..6].copy_from_slice(b"SB4E01");
        disc[0x18..0x1C].copy_from_slice(&0x5D1C_9EA3u32.to_be_bytes());
        disc[0x20..0x31].copy_from_slice(b"SUPER MARIO TESTS");
        // One partition in the first group, its entry at 0x40020.
        disc[0x4_0000..0x4_0004].copy_from_slice(&1u32.to_be_bytes());
        disc[0x4_0004..0x4_0008].copy_from_slice(&((0x4_0020u32) >> 2).to_be_bytes());
        disc[0x4_0020..0x4_0024].copy_from_slice(&((PART as u32) >> 2).to_be_bytes());
        let header = PART as usize;
        disc[header + 0x2B8..header + 0x2BC].copy_from_slice(&(((DATA - PART) as u32) >> 2).to_be_bytes());
        disc[header + 0x2BC..header + 0x2C0].copy_from_slice(&(((CLUSTERS * SECTOR) as u32) >> 2).to_be_bytes());
        disc
    }

    fn compress(method: Method, bytes: &[u8]) -> Vec<u8> {
        match method {
            Method::None => bytes.to_vec(),
            Method::Bzip2 => {
                let mut out = Vec::new();
                bzip2::read::BzEncoder::new(bytes, bzip2::Compression::default()).read_to_end(&mut out).unwrap();
                out
            }
            Method::Lzma2 => {
                use liblzma::stream::{Action, Filters, LzmaOptions, Status, Stream};
                let mut options = LzmaOptions::new_preset(6).unwrap();
                options.dict_size(1 << 20);
                let mut stream = Stream::new_raw_encoder(Filters::new().lzma2(&options)).unwrap();
                let mut out = Vec::new();
                let mut input = bytes;
                loop {
                    out.reserve(1 << 16);
                    let read = stream.total_in();
                    let status = stream.process_vec(input, &mut out, Action::Finish).unwrap();
                    input = &input[(stream.total_in() - read) as usize..];
                    if status == Status::StreamEnd {
                        break out;
                    }
                }
            }
            other => panic!("not made in these tests: {other:?}"),
        }
    }

    /// Writes a WIA (or RVZ) image of the test disc with `method`, chunks of `chunk` bytes, and
    /// for RVZ the partition's last cluster made junk filler from `seed`.
    fn image(method: Method, rvz: bool, chunk: u64, seed: Option<[u8; Junk::SEED_BYTES]>) -> (std::path::PathBuf, Vec<u8>) {
        let code = match method {
            Method::None => 0,
            Method::Purge => 1,
            Method::Bzip2 => 2,
            Method::Lzma => 3,
            Method::Lzma2 => 4,
            Method::Zstd => 5,
        };
        let (head, mut data) = (disc_head(), partition_data());
        if let Some(seed) = seed {
            // The last cluster is filler, as the disc would have it.
            let last = ((CLUSTERS - 1) * SECTOR_DATA) as usize;
            let mut junk = Junk::new(&seed);
            junk.skip(last % SECTOR as usize);
            data.truncate(last);
            junk.fill(&mut data, SECTOR_DATA as usize);
        }
        let mut groups: Vec<Vec<u8>> = Vec::new();
        let mut entries: Vec<(u32, u32)> = Vec::new();
        let mut file = vec![0u8; 0x8000];
        let mut add = |stored: Vec<u8>, packed: u32, file: &mut Vec<u8>, compressed: bool| {
            let size = stored.len() as u32 | if rvz && compressed { 0x8000_0000 } else { 0 };
            entries.push(((file.len() as u32) >> 2, size));
            groups.push(packed.to_be_bytes().to_vec());
            file.extend(&stored);
            while file.len() % 4 != 0 {
                file.push(0);
            }
        };
        // The raw groups: 0x80 to the partition's data, in chunks.
        let mut at = 0u64;
        let mut raw_groups = 0;
        while at < DATA {
            let end = (at + chunk).min(DATA);
            add(compress(method, &head[at as usize..end as usize]), 0, &mut file, method != Method::None);
            raw_groups += 1;
            at = end;
        }
        // The partition's groups: one empty exception list each, then the data (with RVZ, the
        // last cluster packed as filler).
        let per_group = (chunk / SECTOR).max(1);
        let mut part_groups = 0;
        for first in (0..CLUSTERS).step_by(per_group as usize) {
            let last = (first + per_group).min(CLUSTERS);
            let slice = &data[(first * SECTOR_DATA) as usize..(last * SECTOR_DATA) as usize];
            let (body, packed) = match seed {
                // The group with the last cluster: what comes before it as it is, then the seed.
                Some(seed) if last == CLUSTERS => {
                    let filler = ((CLUSTERS - 1) * SECTOR_DATA - first * SECTOR_DATA) as usize;
                    let mut packed = Vec::new();
                    packed.extend(&(filler as u32).to_be_bytes());
                    packed.extend(&slice[..filler]);
                    packed.extend(&(0x8000_0000 | SECTOR_DATA as u32).to_be_bytes());
                    packed.extend(&seed);
                    let size = packed.len() as u32;
                    (packed, size)
                }
                _ => (slice.to_vec(), 0),
            };
            let lists = vec![0u8; 2 * (chunk / EXCEPTION_SPAN).max(1) as usize];
            let stored = if method == Method::None {
                let mut stored = lists;
                while stored.len() % 4 != 0 {
                    stored.push(0);
                }
                stored.extend(&body);
                stored
            } else {
                compress(method, &[lists, body].concat())
            };
            add(stored, packed, &mut file, method != Method::None);
            part_groups += 1;
        }
        // The tables.
        let mut part = vec![0u8; 0x30];
        // All of the data in the first of the two entries; the second is empty.
        for (at, value) in [(0x10, DATA / SECTOR), (0x14, CLUSTERS), (0x18, raw_groups), (0x1C, part_groups)] {
            part[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
        }
        let part_at = file.len() as u64;
        file.extend(&part);
        let mut raw = Vec::new();
        raw.extend(&0x80u64.to_be_bytes());
        raw.extend(&(DATA - 0x80).to_be_bytes());
        raw.extend(&0u32.to_be_bytes());
        raw.extend(&(raw_groups as u32).to_be_bytes());
        let raw = compress(method, &raw);
        let raw_at = file.len() as u64;
        file.extend(&raw);
        let mut table = Vec::new();
        for ((offset, size), packed) in entries.iter().zip(&groups) {
            table.extend(&offset.to_be_bytes());
            table.extend(&size.to_be_bytes());
            if rvz {
                table.extend(packed);
            }
        }
        let table = compress(method, &table);
        let group_at = file.len() as u64;
        file.extend(&table);
        // The two headers.
        file[0..4].copy_from_slice(if rvz { b"RVZ\x01" } else { b"WIA\x01" });
        file[0x04..0x08].copy_from_slice(&0x0100_0000u32.to_be_bytes());
        file[0x08..0x0C].copy_from_slice(&0x0003_0000u32.to_be_bytes());
        file[0x0C..0x10].copy_from_slice(&0xDCu32.to_be_bytes());
        let d = 0x48;
        file[d..d + 4].copy_from_slice(&2u32.to_be_bytes());
        file[d + 4..d + 8].copy_from_slice(&(code as u32).to_be_bytes());
        file[d + 0xC..d + 0x10].copy_from_slice(&(chunk as u32).to_be_bytes());
        file[d + 0x10..d + 0x90].copy_from_slice(&head[..0x80]);
        file[d + 0x90..d + 0x94].copy_from_slice(&1u32.to_be_bytes());
        file[d + 0x94..d + 0x98].copy_from_slice(&0x30u32.to_be_bytes());
        file[d + 0x98..d + 0xA0].copy_from_slice(&part_at.to_be_bytes());
        file[d + 0xB4..d + 0xB8].copy_from_slice(&1u32.to_be_bytes());
        file[d + 0xB8..d + 0xC0].copy_from_slice(&raw_at.to_be_bytes());
        file[d + 0xC0..d + 0xC4].copy_from_slice(&(raw.len() as u32).to_be_bytes());
        file[d + 0xC4..d + 0xC8].copy_from_slice(&(entries.len() as u32).to_be_bytes());
        file[d + 0xC8..d + 0xD0].copy_from_slice(&group_at.to_be_bytes());
        file[d + 0xD0..d + 0xD4].copy_from_slice(&(table.len() as u32).to_be_bytes());
        if method == Method::Lzma2 {
            // A dictionary of 1 MiB: (2 | 0) << (16 / 2 + 11).
            file[d + 0xD4] = 1;
            file[d + 0xD5] = 16;
        }
        let dir = std::env::temp_dir().join(format!("sb4-disc-test-{}-wia-{code}-{rvz}-{chunk:x}-{}", std::process::id(), seed.is_some()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(if rvz { "disc.rvz" } else { "disc.wia" });
        std::fs::File::create(&path).unwrap().write_all(&file).unwrap();
        (path, data)
    }

    /// Opens the image as the extraction does, with no key, and reads the partition's data.
    fn read_back(path: &std::path::Path) -> (DiscHeader, Vec<u8>, &'static str) {
        let mut image = crate::open_image(path).unwrap();
        let header = DiscHeader::read(image.as_mut()).unwrap();
        let entries = read_partition_table(image.as_mut()).unwrap();
        assert_eq!(entries.len(), 1);
        let info = PartitionInfo::read(image.as_mut(), entries[0]).unwrap();
        assert_eq!((info.data_offset, info.data_size), (DATA, CLUSTERS * SECTOR));
        let kind = image.kind();
        let mut part = PartitionReader::open(image.as_mut(), &header, &info, None).unwrap();
        let data = part.read_vec(0, (CLUSTERS * SECTOR_DATA) as usize).unwrap();
        (header, data, kind)
    }

    #[test]
    fn wia_images_are_read_with_no_key_whatever_their_method() {
        for (method, chunk) in [(Method::None, 0x20_0000), (Method::Bzip2, 0x20_0000), (Method::Lzma2, 0x40_0000)] {
            let (path, data) = image(method, false, chunk, None);
            let (header, read, kind) = read_back(&path);
            assert_eq!((header.game_id.as_str(), header.title.as_str(), kind), ("SB4E01", "SUPER MARIO TESTS", "WIA"), "{method:?}");
            assert!(read == data, "{method:?}: the partition's data");
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn rvz_images_make_their_junk_filler_again() {
        let seed: [u8; Junk::SEED_BYTES] = std::array::from_fn(|i| (i * 37 + 5) as u8);
        // Chunks of one cluster (the smallest RVZ has), and of 2 MiB; stored as they are, and
        // compressed.
        for (method, chunk) in [(Method::None, SECTOR), (Method::None, 0x20_0000), (Method::Bzip2, SECTOR)] {
            let (path, data) = image(method, true, chunk, Some(seed));
            let (_, read, kind) = read_back(&path);
            assert_eq!(kind, "RVZ");
            assert!(read == data, "{method:?} in chunks of {chunk:#x}");
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_damaged_image_is_an_error_not_a_crash() {
        let (path, _) = image(Method::None, true, SECTOR, None);
        let mut file = std::fs::read(&path).unwrap();
        let d = 0x48;
        let group_at = be64(&file, d + 0xC8) as usize;
        let groups = be32(&file, d + 0xC4) as usize;
        // The last group claims to unpack from 4 GiB.
        let last = group_at + (groups - 1) * 12;
        file[last + 8..last + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(&path, &file).unwrap();
        let mut image = crate::open_image(&path).unwrap();
        let header = DiscHeader::read(image.as_mut()).unwrap();
        let entries = read_partition_table(image.as_mut()).unwrap();
        let info = PartitionInfo::read(image.as_mut(), entries[0]).unwrap();
        let mut part = PartitionReader::open(image.as_mut(), &header, &info, None).unwrap();
        assert!(part.read_vec((CLUSTERS - 1) * SECTOR_DATA, 16).is_err());
        // No partitions, and entries of no size: nothing to read in them, and no crash.
        file[d + 0x90..d + 0x98].fill(0);
        std::fs::write(&path, &file).unwrap();
        let mut image = crate::open_image(&path).unwrap();
        assert_eq!(DiscHeader::read(image.as_mut()).unwrap().game_id, "SB4E01");
        // A part of the disc that ends past the end of numbers.
        let raw_at = be64(&file, d + 0xB8) as usize;
        file[raw_at + 8..raw_at + 16].copy_from_slice(&u64::MAX.to_be_bytes());
        std::fs::write(&path, &file).unwrap();
        assert!(crate::open_image(&path).is_err());
        drop(image);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn junk_filler_skipped_ahead_is_the_same_bytes() {
        let seed: [u8; Junk::SEED_BYTES] = std::array::from_fn(|i| (i * 11 + 3) as u8);
        let mut whole = Vec::new();
        Junk::new(&seed).fill(&mut whole, 3 * Junk::BYTES + 100);
        let mut junk = Junk::new(&seed);
        junk.skip(2 * Junk::BYTES + 7);
        let mut part = Vec::new();
        junk.fill(&mut part, Junk::BYTES);
        assert_eq!(part, whole[2 * Junk::BYTES + 7..3 * Junk::BYTES + 7]);
        // Not the same as another seed's, and not a run of one byte.
        let mut other = Vec::new();
        Junk::new(&[0; Junk::SEED_BYTES]).fill(&mut other, 64);
        assert_ne!(other, whole[..64]);
        assert!(whole.windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn purged_runs_land_in_zeros() {
        let mut stored = Vec::new();
        for (place, bytes) in [(4u32, &[1u8, 2, 3][..]), (10, &[9][..])] {
            stored.extend(&place.to_be_bytes());
            stored.extend(&(bytes.len() as u32).to_be_bytes());
            stored.extend(bytes);
        }
        stored.extend(&[0u8; 20]);
        assert_eq!(purged(&stored, 12).unwrap(), [0, 0, 0, 0, 1, 2, 3, 0, 0, 0, 9, 0]);
        assert!(purged(&stored, 8).is_err(), "a run past the end");
    }
}
