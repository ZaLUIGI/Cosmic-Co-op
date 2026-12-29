//! Extracts a decrypted partition to a folder, using the same layout Dolphin produces:
//! `sys/boot.bin`, `sys/bi2.bin`, `sys/apploader.img`, `sys/main.dol`, `sys/fst.bin`, `files/…`,
//! and beside them what lies outside the encrypted data: `ticket.bin`, `tmd.bin`, `cert.bin`,
//! `h3.bin`, `disc/header.bin` and `disc/region.bin`.

use crate::container::{DiscImage, open_image};
use crate::fst::{BootInfo, Fst};
use crate::wii::{DiscHeader, PartitionInfo, PartitionKind, PartitionReader, read_partition_table};
use crate::{Error, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, Copy)]
pub struct ExtractSummary {
    pub files: usize,
    pub bytes: u64,
}

fn be32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}

/// Size of a DOL from its header: the furthest end of any text or data section.
fn dol_size(header: &[u8]) -> u64 {
    (0..18)
        .map(|i| be32(header, i * 4) as u64 + be32(header, 0x90 + i * 4) as u64)
        .max()
        .unwrap_or(0x100)
        .max(0x100)
}

fn copy_range(
    part: &mut PartitionReader,
    mut offset: u64,
    mut len: u64,
    path: &Path,
    buf: &mut [u8],
) -> Result<()> {
    if offset + len > part.len() {
        return Err(Error::Format(format!("{} extends past the end of the partition", path.display())));
    }
    let mut out = fs::File::create(path)?;
    while len > 0 {
        let n = len.min(buf.len() as u64) as usize;
        part.read(offset, &mut buf[..n])?;
        out.write_all(&buf[..n])?;
        offset += n as u64;
        len -= n as u64;
    }
    Ok(())
}

/// The H3 hash table's size: one SHA-1 for each of the partition's possible 4,915 groups.
const H3_SIZE: usize = 0x18000;
/// The most a ticket's title metadata or certificate chain is taken to be: a title of the most
/// contents a TMD can list is well under it, so more means a damaged image.
const MOST_HEADER_PART: u32 = 1 << 20;

/// The files of the game partition that are not encrypted, read from the image, with the paths
/// Dolphin's extraction gives them: the disc's own header (its first 0x100 bytes) and region
/// settings (0x20 bytes at 0x4E000), and the partition's ticket, title metadata (TMD),
/// certificate chain and H3 hash table. The game reads its title from the TMD and ticket.
pub fn system_files(image: &mut dyn DiscImage, info: &PartitionInfo) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut read = |offset: u64, len: usize| -> Result<Vec<u8>> {
        let mut bytes = vec![0u8; len];
        image.read_at(offset, &mut bytes)?;
        Ok(bytes)
    };
    for (what, size) in [("title metadata", info.tmd_size), ("certificate chain", info.cert_size)] {
        if size == 0 || size > MOST_HEADER_PART {
            return Err(Error::Format(format!("the game partition's {what} is {size} bytes, which no disc has")));
        }
    }
    Ok(vec![
        (Path::new("disc").join("header.bin"), read(0, 0x100)?),
        (Path::new("disc").join("region.bin"), read(0x4_E000, 0x20)?),
        (PathBuf::from("ticket.bin"), read(info.offset, 0x2A4)?),
        (PathBuf::from("tmd.bin"), read(info.tmd_offset, info.tmd_size as usize)?),
        (PathBuf::from("cert.bin"), read(info.cert_offset, info.cert_size as usize)?),
        (PathBuf::from("h3.bin"), read(info.h3_offset, H3_SIZE)?),
    ])
}

/// Extracts the game from the disc image at `image_path` into `out_dir`, as Dolphin's "Extract
/// Entire Disc" lays out the game partition, which is what the game reads: `sys`, `files` and
/// the partition's files that are not encrypted (see [`system_files`]). `common_key` is needed
/// unless the image keeps the data decrypted (WIA, RVZ) or the disc is not encrypted; a wrong
/// key fails before anything is written. `progress` as for [`extract_partition`].
pub fn extract_image(
    image_path: &Path,
    common_key: Option<&[u8; 16]>,
    out_dir: &Path,
    progress: impl FnMut(usize, usize, &str) -> Result<()>,
) -> Result<ExtractSummary> {
    extract_opened(open_image(image_path)?.as_mut(), common_key, out_dir, progress)
}

/// The disc's header and its game partition.
fn game_partition(image: &mut dyn DiscImage) -> Result<(DiscHeader, PartitionInfo)> {
    let header = DiscHeader::read(image)?;
    let entries = read_partition_table(image)?;
    let entry = entries
        .iter()
        .find(|e| e.kind == PartitionKind::Data)
        .ok_or_else(|| Error::Format("no game data partition found".into()))?;
    let info = PartitionInfo::read(image, *entry)?;
    Ok((header, info))
}

/// How many bytes [`extract_image`] writes for this image, read from the game partition's own
/// tables. Checks the key as it does.
pub fn extracted_size(image: &mut dyn DiscImage, common_key: Option<&[u8; 16]>) -> Result<u64> {
    let (header, info) = game_partition(image)?;
    let mut part = PartitionReader::open(image, &header, &info, common_key)?;
    let boot = BootInfo::read(&mut part)?;
    let fst = Fst::read(&mut part, &boot)?;
    let apploader = part.read_vec(0x2440, 0x20)?;
    let dol = part.read_vec(boot.dol_offset, 0x100)?;
    let files: u64 = fst.files.iter().map(|f| f.size as u64).sum();
    let system = 0x100 + 0x20 + 0x2A4 + info.tmd_size as u64 + info.cert_size as u64 + H3_SIZE as u64;
    let loader = 0x20 + be32(&apploader, 0x14) as u64 + be32(&apploader, 0x18) as u64;
    Ok(files + boot.fst_size + 0x2440 + loader + dol_size(&dol) + system)
}

/// [`extract_image`], for an image that is open already.
pub fn extract_opened(
    image: &mut dyn DiscImage,
    common_key: Option<&[u8; 16]>,
    out_dir: &Path,
    progress: impl FnMut(usize, usize, &str) -> Result<()>,
) -> Result<ExtractSummary> {
    let (header, info) = game_partition(image)?;
    let system = system_files(image, &info)?;
    // Opening the partition checks the key: nothing is written with a wrong one.
    let mut part = PartitionReader::open(image, &header, &info, common_key)?;
    for (path, bytes) in &system {
        let path = out_dir.join(path);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, bytes)?;
    }
    let mut summary = extract_partition(&mut part, out_dir, progress)?;
    summary.bytes += system.iter().map(|(_, bytes)| bytes.len() as u64).sum::<u64>();
    Ok(summary)
}

/// Extracts everything. `progress(done_files, total_files, path)` is called before each file;
/// an error from it stops the extraction there, and is what this returns.
pub fn extract_partition(
    part: &mut PartitionReader,
    out_dir: &Path,
    mut progress: impl FnMut(usize, usize, &str) -> Result<()>,
) -> Result<ExtractSummary> {
    let boot = BootInfo::read(part)?;
    let fst = Fst::read(part, &boot)?;
    let sys = out_dir.join("sys");
    let files = out_dir.join("files");
    fs::create_dir_all(&sys)?;
    fs::create_dir_all(&files)?;

    // One from an extraction before this one would make a folder broken off now pass for whole.
    match fs::remove_file(sys.join("main.dol")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut buf = vec![0u8; 1 << 20];
    let mut summary = ExtractSummary::default();

    copy_range(part, 0, 0x440, &sys.join("boot.bin"), &mut buf)?;
    copy_range(part, 0x440, 0x2000, &sys.join("bi2.bin"), &mut buf)?;

    let apploader = part.read_vec(0x2440, 0x20)?;
    let apploader_size = 0x20 + be32(&apploader, 0x14) as u64 + be32(&apploader, 0x18) as u64;
    copy_range(part, 0x2440, apploader_size, &sys.join("apploader.img"), &mut buf)?;

    let dol_header = part.read_vec(boot.dol_offset, 0x100)?;
    let dol_len = dol_size(&dol_header);
    copy_range(part, boot.fst_offset, boot.fst_size, &sys.join("fst.bin"), &mut buf)?;
    summary.bytes += 0x2440 + apploader_size + dol_len + boot.fst_size;

    for dir in &fst.dirs {
        fs::create_dir_all(files.join(dir))?;
    }
    let total = fst.files.len();
    // In the order they lie on the disc, not the list's: the list's order jumps back and forth
    // over the disc, and a compressed image unpacked a group of clusters again at each jump (an
    // RVZ of 8 MiB groups was unpacked twelve times over, and took ten times as long).
    let mut in_place: Vec<&crate::fst::FstFile> = fst.files.iter().collect();
    in_place.sort_by_key(|file| file.offset);
    for (i, file) in in_place.into_iter().enumerate() {
        progress(i, total, &file.path)?;
        copy_range(part, file.offset, file.size as u64, &files.join(&file.path), &mut buf)?;
        summary.files += 1;
        summary.bytes += file.size as u64;
    }
    // Last, and whole or not at all: the folder passes for a complete one as soon as
    // `sys/main.dol` is there, so an extraction that stops half-way must not have written it.
    let (dol, dol_part) = (sys.join("main.dol"), sys.join("main.dol.part"));
    copy_range(part, boot.dol_offset, dol_len, &dol_part, &mut buf)?;
    fs::rename(&dol_part, &dol)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wii::{PartitionEntry, WII_MAGIC};

    struct Memory(Vec<u8>);

    impl DiscImage for Memory {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
            let from = offset as usize;
            buf.copy_from_slice(self.0.get(from..from + buf.len()).ok_or_else(|| Error::Format("past the end".into()))?);
            Ok(())
        }
        fn kind(&self) -> &'static str {
            "memory"
        }
    }

    /// A plain partition with one file, `f.bin`, whose data starts at `file_at`.
    fn disc(file_at: u32) -> Memory {
        let mut p = vec![0u8; 0x4000];
        p[..6].copy_from_slice(b"SB4E01");
        p[0x18..0x1C].copy_from_slice(&WII_MAGIC.to_be_bytes());
        for (at, value) in [(0x420, 0x3000u32 >> 2), (0x424, 0x3800 >> 2), (0x428, 32 >> 2)] {
            p[at..at + 4].copy_from_slice(&value.to_be_bytes());
        }
        // A DOL with one section of 0x10 bytes at 0x100.
        p[0x3000..0x3004].copy_from_slice(&0x100u32.to_be_bytes());
        p[0x3090..0x3094].copy_from_slice(&0x10u32.to_be_bytes());
        // Two FST entries: the root and the file, named `f.bin`.
        let fst = &mut p[0x3800..0x3820];
        fst[8..12].copy_from_slice(&2u32.to_be_bytes());
        fst[12..16].copy_from_slice(&1u32.to_be_bytes());
        fst[16..20].copy_from_slice(&(file_at >> 2).to_be_bytes());
        fst[20..24].copy_from_slice(&0x10u32.to_be_bytes());
        fst[24..30].copy_from_slice(b"\0f.bin");
        Memory(p)
    }

    fn extract_to(file_at: u32, out: &Path) -> Result<ExtractSummary> {
        let mut image = disc(file_at);
        let header = DiscHeader { game_id: "SB4E01".into(), disc_number: 0, revision: 0, title: String::new(), is_wii: true, hashes_disabled: true, encryption_disabled: true };
        let info = PartitionInfo { offset: 0, kind: PartitionKind::Data, title_id: [0; 8], encrypted_title_key: [0; 16], common_key_index: 0, tmd_offset: 0, tmd_size: 0, cert_offset: 0, cert_size: 0, h3_offset: 0, data_offset: 0, data_size: 0x4000 };
        let mut part = PartitionReader::open(&mut image, &header, &info, None)?;
        extract_partition(&mut part, out, |_, _, _| Ok(()))
    }

    #[test]
    fn the_executable_is_written_last() {
        let out = std::env::temp_dir().join(format!("sb4-disc-extract-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        // A file reaching past the end of the partition stops the extraction: no executable yet.
        assert!(extract_to(0x10000, &out).is_err());
        assert!(out.join("sys").join("boot.bin").is_file() && !out.join("sys").join("main.dol").exists());
        let _ = fs::remove_dir_all(&out);
        let summary = extract_to(0x3A00, &out).unwrap();
        assert_eq!((summary.files, fs::metadata(out.join("sys").join("main.dol")).unwrap().len()), (1, 0x110));
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn the_files_outside_the_encrypted_data_are_read_where_the_partition_header_says() {
        const PART: usize = 0x5_0000;
        let mut disc: Vec<u8> = (0..PART + 0x2_0000).map(|i| (i * 13 % 251) as u8).collect();
        let put = |disc: &mut Vec<u8>, at: usize, value: u32| disc[at..at + 4].copy_from_slice(&value.to_be_bytes());
        // The title metadata at 0x2C0, the certificate chain at 0x500, the H3 table at 0x8000
        // and the data at 0x20000 of the partition, as on a disc.
        put(&mut disc, PART + 0x2A4, 0x208);
        put(&mut disc, PART + 0x2A8, 0x2C0 >> 2);
        put(&mut disc, PART + 0x2AC, 0xA00);
        put(&mut disc, PART + 0x2B0, 0x500 >> 2);
        put(&mut disc, PART + 0x2B4, 0x8000 >> 2);
        put(&mut disc, PART + 0x2B8, 0x2_0000 >> 2);
        put(&mut disc, PART + 0x2BC, 0);
        let dir = std::env::temp_dir().join(format!("sb4-disc-system-files-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("disc.iso");
        let read = |disc: &[u8]| {
            fs::write(&path, disc).unwrap();
            let mut image = open_image(&path).unwrap();
            let entry = PartitionEntry { offset: PART as u64, kind: PartitionKind::Data };
            let info = PartitionInfo::read(image.as_mut(), entry).unwrap();
            system_files(image.as_mut(), &info)
        };
        let files = read(&disc).unwrap();
        let expected = [
            ("disc/header.bin", 0, 0x100),
            ("disc/region.bin", 0x4_E000, 0x20),
            ("ticket.bin", PART, 0x2A4),
            ("tmd.bin", PART + 0x2C0, 0x208),
            ("cert.bin", PART + 0x500, 0xA00),
            ("h3.bin", PART + 0x8000, 0x1_8000),
        ];
        assert_eq!(files.len(), expected.len());
        for ((path, bytes), (name, at, len)) in files.iter().zip(expected) {
            assert_eq!(path, &PathBuf::from(name), "the files' names and order");
            assert!(bytes[..] == disc[at..at + len], "{name}: the bytes at {at:#x}");
        }
        // A size no disc has, as a damaged image gives: an error, not 4 GiB asked for.
        for size in [0, u32::MAX] {
            put(&mut disc, PART + 0x2AC, size);
            assert!(read(&disc).is_err(), "a certificate chain of {size} bytes");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
