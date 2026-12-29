//! Disc image containers: WBFS (sparse block container), CISO and plain ISO; WIA and RVZ are in
//! `wia.rs`.

use crate::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Random access to the raw (still partition-encrypted) Wii disc.
pub trait DiscImage {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()>;
    fn kind(&self) -> &'static str;

    /// For a container that keeps the partitions' data decrypted (WIA, RVZ) instead of the
    /// encrypted clusters the disc has: the decrypted data (`CLUSTER_DATA` bytes) of cluster
    /// `cluster` of the partition whose data starts at `data_offset` on the disc. `None` for a
    /// container that has the clusters as on the disc, read with [`DiscImage::read_at`].
    fn read_decrypted_cluster(&mut self, _data_offset: u64, _cluster: u64, _out: &mut [u8]) -> Option<Result<()>> {
        None
    }

    /// The container keeps the partitions' data decrypted: reading it needs no key.
    fn keeps_decrypted(&self) -> bool {
        false
    }
}

/// Opens a disc image, detecting the container from its first bytes.
pub fn open_image(path: &Path) -> Result<Box<dyn DiscImage>> {
    open_image_file(File::open(path)?)
}

/// The same for an image that is open already, read from its start: on Android the system's file
/// picker gives an open file, and no path that can be opened again.
pub fn open_image_file(mut file: File) -> Result<Box<dyn DiscImage>> {
    file.seek(SeekFrom::Start(0))?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)?;
    file.seek(SeekFrom::Start(0))?;
    match &magic {
        b"WBFS" => Ok(Box::new(Wbfs::open(file)?)),
        b"RVZ\x01" | b"WIA\x01" => Ok(Box::new(crate::wia::Wia::open(file)?)),
        b"CISO" => Ok(Box::new(Ciso::open(file)?)),
        _ => Ok(Box::new(RawIso { file })),
    }
}

struct RawIso {
    file: File,
}

impl DiscImage for RawIso {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read_exact(buf)?;
        Ok(())
    }
    fn kind(&self) -> &'static str {
        "ISO"
    }
}

/// A CISO image (Dolphin's "compact ISO"): a 0x8000-byte header holding the magic word, the
/// block size (little-endian) and one byte per block of the disc, 1 where the block is stored;
/// the stored blocks follow the header in order, and the others read as zeros.
pub struct Ciso {
    file: File,
    block_size: u64,
    /// Where each block of the disc is in the file, if it is stored.
    blocks: Vec<Option<u64>>,
}

const CISO_HEADER: u64 = 0x8000;

impl Ciso {
    pub fn open(mut file: File) -> Result<Self> {
        let mut head = vec![0u8; CISO_HEADER as usize];
        file.read_exact(&mut head)?;
        if &head[0..4] != b"CISO" {
            return Err(Error::Format("not a CISO file".into()));
        }
        let block_size = u32::from_le_bytes(head[4..8].try_into().unwrap()) as u64;
        if block_size == 0 || block_size > 1 << 30 {
            return Err(Error::Format(format!("unsupported CISO block size {block_size}")));
        }
        let mut stored = 0;
        let blocks = head[8..]
            .iter()
            .map(|&present| {
                (present == 1).then(|| {
                    stored += 1;
                    CISO_HEADER + (stored - 1) * block_size
                })
            })
            .collect();
        Ok(Ciso { file, block_size, blocks })
    }
}

impl DiscImage for Ciso {
    fn read_at(&mut self, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let block = (offset / self.block_size) as usize;
            let within = offset % self.block_size;
            let n = buf.len().min((self.block_size - within) as usize);
            let (head, tail) = buf.split_at_mut(n);
            match self.blocks.get(block).copied().flatten() {
                None => head.fill(0),
                Some(at) => {
                    self.file.seek(SeekFrom::Start(at + within))?;
                    self.file.read_exact(head)?;
                }
            }
            buf = tail;
            offset += n as u64;
        }
        Ok(())
    }
    fn kind(&self) -> &'static str {
        "CISO"
    }
}

/// A single-file WBFS container holding one disc.
///
/// Layout: a header sector (magic, sector shifts, one used-flag byte per disc slot), then for each
/// slot a disc-info block: 0x100 bytes of disc header followed by a big-endian `u16` table mapping
/// each WBFS-sized block of the disc to a block in the file (0 = block not stored, reads as zero).
pub struct Wbfs {
    file: File,
    block_shift: u32,
    table: Vec<u16>,
}

/// Wii sectors in a dual-layer disc, the fixed disc size WBFS tables are sized for.
const WII_SECTORS_PER_DISC: u64 = 143_432 * 2;
const WII_SECTOR_SHIFT: u32 = 15;

impl Wbfs {
    pub fn open(mut file: File) -> Result<Self> {
        let mut head = [0u8; 12];
        file.read_exact(&mut head)?;
        if &head[0..4] != b"WBFS" {
            return Err(Error::Format("not a WBFS file".into()));
        }
        let hd_shift = head[8] as u32;
        let block_shift = head[9] as u32;
        if !(9..=16).contains(&hd_shift) || !(WII_SECTOR_SHIFT..=32).contains(&block_shift) {
            return Err(Error::Format(format!(
                "unsupported WBFS geometry (sector shift {hd_shift}, block shift {block_shift})"
            )));
        }
        let hd_size = 1u64 << hd_shift;

        let mut slots = vec![0u8; hd_size as usize - 12];
        file.read_exact(&mut slots)?;
        let slot = slots
            .iter()
            .position(|&b| b != 0)
            .ok_or_else(|| Error::Format("WBFS file contains no disc".into()))? as u64;

        let blocks_per_disc = WII_SECTORS_PER_DISC >> (block_shift - WII_SECTOR_SHIFT);
        let info_size = (0x100 + blocks_per_disc * 2).div_ceil(hd_size) * hd_size;
        let info_offset = hd_size + slot * info_size;

        let mut raw = vec![0u8; blocks_per_disc as usize * 2];
        file.seek(SeekFrom::Start(info_offset + 0x100))?;
        file.read_exact(&mut raw)?;
        let table = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();

        Ok(Wbfs { file, block_shift, table })
    }

    /// Number of disc blocks actually stored in the file.
    pub fn stored_blocks(&self) -> usize {
        self.table.iter().filter(|&&b| b != 0).count()
    }
}

impl DiscImage for Wbfs {
    fn read_at(&mut self, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        let block_size = 1u64 << self.block_shift;
        while !buf.is_empty() {
            let block = (offset >> self.block_shift) as usize;
            let within = offset & (block_size - 1);
            let n = buf.len().min((block_size - within) as usize);
            let (head, tail) = buf.split_at_mut(n);
            match self.table.get(block).copied().unwrap_or(0) {
                0 => head.fill(0),
                lba => {
                    self.file.seek(SeekFrom::Start(((lba as u64) << self.block_shift) + within))?;
                    self.file.read_exact(head)?;
                }
            }
            buf = tail;
            offset += n as u64;
        }
        Ok(())
    }
    fn kind(&self) -> &'static str {
        "WBFS"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-disc-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_ciso_reads_its_stored_blocks_in_order_and_the_others_as_zeros() {
        // Blocks of 0x8000: 0 and 2 stored, 1 not, 3 stored.
        let size = 0x8000usize;
        let mut file = vec![0u8; CISO_HEADER as usize];
        file[0..4].copy_from_slice(b"CISO");
        file[4..8].copy_from_slice(&(size as u32).to_le_bytes());
        for (block, present) in [1u8, 0, 1, 1].into_iter().enumerate() {
            file[8 + block] = present;
        }
        for value in [0xA0u8, 0xA2, 0xA3] {
            file.extend(std::iter::repeat_n(value, size));
        }
        let path = scratch("ciso").join("disc.ciso");
        std::fs::write(&path, &file).unwrap();
        let mut image = open_image(&path).unwrap();
        assert_eq!(image.kind(), "CISO");
        // Across the end of block 0, all of the missing block 1 and into block 2.
        let mut buf = vec![0u8; size + 32];
        image.read_at(size as u64 - 16, &mut buf).unwrap();
        assert!(buf[..16].iter().all(|&b| b == 0xA0));
        assert!(buf[16..16 + size].iter().all(|&b| b == 0));
        assert!(buf[16 + size..].iter().all(|&b| b == 0xA2));
        let mut last = [0u8; 4];
        image.read_at(3 * size as u64 + 8, &mut last).unwrap();
        assert_eq!(last, [0xA3; 4]);
        // Past the stored blocks: zeros, as for a block not stored.
        image.read_at(9 * size as u64, &mut last).unwrap();
        assert_eq!(last, [0; 4]);
        assert!(!image.keeps_decrypted());
        drop(image);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
