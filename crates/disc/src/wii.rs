//! Wii disc structures: disc header, partition table, tickets, and decrypted partition reads.

use crate::aes::Aes128;
use crate::container::DiscImage;
use crate::{Error, Result};
use std::path::Path;

pub const WII_MAGIC: u32 = 0x5D1C_9EA3;
/// A partition cluster on disc: 0x400 bytes of hashes followed by 0x7C00 bytes of data.
pub const CLUSTER_SIZE: u64 = 0x8000;
pub const CLUSTER_HASHES: usize = 0x400;
pub const CLUSTER_DATA: u64 = 0x7C00;

fn be32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

#[derive(Debug, Clone)]
pub struct DiscHeader {
    pub game_id: String,
    pub disc_number: u8,
    pub revision: u8,
    pub title: String,
    pub is_wii: bool,
    pub hashes_disabled: bool,
    pub encryption_disabled: bool,
}

impl DiscHeader {
    pub fn parse(b: &[u8]) -> DiscHeader {
        DiscHeader {
            game_id: cstr(&b[0..6]),
            disc_number: b[6],
            revision: b[7],
            title: cstr(&b[0x20..0x60]),
            is_wii: be32(b, 0x18) == WII_MAGIC,
            hashes_disabled: b[0x60] != 0,
            encryption_disabled: b[0x61] != 0,
        }
    }

    pub fn read(image: &mut dyn DiscImage) -> Result<DiscHeader> {
        let mut b = [0u8; 0x100];
        image.read_at(0, &mut b)?;
        let header = DiscHeader::parse(&b);
        if !header.is_wii {
            return Err(Error::Format("not a Wii disc (magic word missing at 0x18)".into()));
        }
        Ok(header)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionKind {
    Data,
    Update,
    Channel,
    Other(u32),
}

impl From<u32> for PartitionKind {
    fn from(v: u32) -> Self {
        match v {
            0 => PartitionKind::Data,
            1 => PartitionKind::Update,
            2 => PartitionKind::Channel,
            other => PartitionKind::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PartitionEntry {
    pub offset: u64,
    pub kind: PartitionKind,
}

/// Reads the four partition groups at 0x40000.
pub fn read_partition_table(image: &mut dyn DiscImage) -> Result<Vec<PartitionEntry>> {
    let mut groups = [0u8; 32];
    image.read_at(0x40000, &mut groups)?;
    let mut out = Vec::new();
    for g in 0..4 {
        let count = be32(&groups, g * 8) as usize;
        let offset = (be32(&groups, g * 8 + 4) as u64) << 2;
        if count == 0 {
            continue;
        }
        if count > 64 {
            return Err(Error::Format(format!("implausible partition count {count}")));
        }
        let mut entries = vec![0u8; count * 8];
        image.read_at(offset, &mut entries)?;
        for e in entries.chunks_exact(8) {
            out.push(PartitionEntry { offset: (be32(e, 0) as u64) << 2, kind: be32(e, 4).into() });
        }
    }
    Ok(out)
}

/// The plaintext partition header: ticket fields and where the encrypted data lives.
#[derive(Debug, Clone)]
pub struct PartitionInfo {
    pub offset: u64,
    pub kind: PartitionKind,
    pub title_id: [u8; 8],
    pub encrypted_title_key: [u8; 16],
    /// 0 = standard common key, 1 = Korean, 2 = vWii.
    pub common_key_index: u8,
    pub tmd_offset: u64,
    pub tmd_size: u32,
    /// Absolute offset and size of the certificate chain.
    pub cert_offset: u64,
    pub cert_size: u32,
    /// Absolute offset of the H3 hash table (0x18000 bytes).
    pub h3_offset: u64,
    /// Absolute offset of the first data cluster.
    pub data_offset: u64,
    pub data_size: u64,
}

impl PartitionInfo {
    pub fn read(image: &mut dyn DiscImage, entry: PartitionEntry) -> Result<PartitionInfo> {
        let mut h = [0u8; 0x2C0];
        image.read_at(entry.offset, &mut h)?;
        Ok(PartitionInfo {
            offset: entry.offset,
            kind: entry.kind,
            title_id: h[0x1DC..0x1E4].try_into().unwrap(),
            encrypted_title_key: h[0x1BF..0x1CF].try_into().unwrap(),
            common_key_index: h[0x1F1],
            tmd_size: be32(&h, 0x2A4),
            tmd_offset: entry.offset + ((be32(&h, 0x2A8) as u64) << 2),
            cert_size: be32(&h, 0x2AC),
            cert_offset: entry.offset + ((be32(&h, 0x2B0) as u64) << 2),
            h3_offset: entry.offset + ((be32(&h, 0x2B4) as u64) << 2),
            data_offset: entry.offset + ((be32(&h, 0x2B8) as u64) << 2),
            data_size: (be32(&h, 0x2BC) as u64) << 2,
        })
    }

    /// Decrypts this partition's title key with the console common key.
    pub fn title_key(&self, common_key: &[u8; 16]) -> [u8; 16] {
        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&self.title_id);
        let mut key = self.encrypted_title_key;
        Aes128::new(common_key).decrypt_cbc(&iv, &mut key);
        key
    }
}

/// Loads a 16-byte key from a file holding either the raw bytes or 32 hex digits.
pub fn load_key_file(path: &Path) -> Result<[u8; 16]> {
    let bytes = std::fs::read(path)?;
    if bytes.len() == 16 {
        return Ok(bytes.try_into().unwrap());
    }
    let text: String = String::from_utf8_lossy(&bytes).chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if text.len() != 32 {
        return Err(Error::Key(format!(
            "{}: expected 16 raw bytes or 32 hex digits, found {} bytes",
            path.display(),
            bytes.len()
        )));
    }
    let mut key = [0u8; 16];
    for (i, k) in key.iter_mut().enumerate() {
        *k = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap();
    }
    Ok(key)
}

/// Random access to the decrypted contents of one partition.
pub struct PartitionReader<'a> {
    image: &'a mut dyn DiscImage,
    data_offset: u64,
    data_size: u64,
    key: Option<Aes128>,
    /// Hash blocks are absent (rare "no hashes" images): data is a flat byte stream.
    flat: bool,
    raw: Vec<u8>,
    plain: Vec<u8>,
    cached: Option<u64>,
}

impl<'a> PartitionReader<'a> {
    /// Opens a partition. `common_key` is required unless the disc header says encryption is
    /// disabled. Fails with [`Error::Key`] if the decrypted data does not look like `header`'s game.
    pub fn open(
        image: &'a mut dyn DiscImage,
        header: &DiscHeader,
        info: &PartitionInfo,
        common_key: Option<&[u8; 16]>,
    ) -> Result<Self> {
        let key = if header.encryption_disabled || image.keeps_decrypted() {
            None
        } else {
            let common = common_key.ok_or_else(|| {
                Error::Key("this disc image is encrypted; a common key file is required".into())
            })?;
            Some(Aes128::new(&info.title_key(common)))
        };
        let mut reader = PartitionReader {
            image,
            data_offset: info.data_offset,
            data_size: info.data_size,
            key,
            flat: header.hashes_disabled,
            raw: vec![0u8; CLUSTER_SIZE as usize],
            plain: vec![0u8; CLUSTER_DATA as usize],
            cached: None,
        };
        let mut boot = [0u8; 0x20];
        reader.read(0, &mut boot)?;
        // (An ID cut short by a NUL is not this partition's: no panic over it.)
        if be32(&boot, 0x18) != WII_MAGIC || header.game_id.as_bytes().get(..4) != Some(&boot[0..4]) {
            return Err(Error::Key(
                "partition did not decrypt to a valid game header; the key file is not the right key"
                    .into(),
            ));
        }
        Ok(reader)
    }

    /// Size of the decrypted data stream in bytes.
    pub fn len(&self) -> u64 {
        if self.flat { self.data_size } else { self.data_size / CLUSTER_SIZE * CLUSTER_DATA }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn read(&mut self, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        if self.flat {
            return self.image.read_at(self.data_offset + offset, buf);
        }
        while !buf.is_empty() {
            let cluster = offset / CLUSTER_DATA;
            let within = (offset % CLUSTER_DATA) as usize;
            self.load_cluster(cluster)?;
            let n = buf.len().min(CLUSTER_DATA as usize - within);
            let (head, tail) = buf.split_at_mut(n);
            head.copy_from_slice(&self.plain[within..within + n]);
            buf = tail;
            offset += n as u64;
        }
        Ok(())
    }

    pub fn read_vec(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let mut v = vec![0u8; len];
        self.read(offset, &mut v)?;
        Ok(v)
    }

    fn load_cluster(&mut self, cluster: u64) -> Result<()> {
        if self.cached == Some(cluster) {
            return Ok(());
        }
        self.cached = None;
        if let Some(read) = self.image.read_decrypted_cluster(self.data_offset, cluster, &mut self.plain) {
            read?;
            self.cached = Some(cluster);
            return Ok(());
        }
        self.image.read_at(self.data_offset + cluster * CLUSTER_SIZE, &mut self.raw)?;
        self.plain.copy_from_slice(&self.raw[CLUSTER_HASHES..]);
        if let Some(aes) = &self.key {
            // The data IV is stored inside the (still encrypted) hash block.
            let iv: [u8; 16] = self.raw[0x3D0..0x3E0].try_into().unwrap();
            aes.decrypt_cbc(&iv, &mut self.plain);
        }
        self.cached = Some(cluster);
        Ok(())
    }
}
