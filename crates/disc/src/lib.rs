//! Wii disc image reading: WBFS, CISO, WIA, RVZ and ISO containers, the partition table, title-key and cluster
//! decryption, the file-system table, and extraction to a folder.
//!
//! No console keys are embedded here. Encrypted images need the Wii common key from a file the
//! user supplies.
#![forbid(unsafe_code)]

mod added;
mod aes;
mod container;
mod extract;
mod fst;
mod patches;
mod replaced;
pub mod text;
mod wia;
mod wii;

pub use aes::Aes128;
pub use container::{Ciso, DiscImage, Wbfs, open_image, open_image_file};
pub use wia::Wia;
pub use extract::{ExtractSummary, extract_image, extract_opened, extract_partition, extracted_size, system_files};
pub use fst::{BootInfo, Fst, FstFile, sanitize as safe_name, with_files_added, with_files_moved};
pub use patches::Patches;
pub use replaced::{replaced, replaced_in, set_replaced};
pub use wii::{
    CLUSTER_DATA, CLUSTER_SIZE, DiscHeader, PartitionEntry, PartitionInfo, PartitionKind,
    PartitionReader, load_key_file, read_partition_table,
};

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// The image is malformed or of an unsupported kind.
    Format(String),
    /// The key is missing, unreadable, or does not decrypt this disc.
    Key(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Format(m) => write!(f, "{m}"),
            Error::Key(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
