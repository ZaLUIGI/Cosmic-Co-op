//! `audit`: how each texture's HD copy, brought back to the original's size, compares with the
//! original (see [`crate::fidelity`]): which copies lost fine detail such as grain or dither,
//! and which the network redrew.

use crate::fidelity::{self, Measure};
use crate::scan::Found;
use crate::upscale::{self, Rgba};
use std::path::Path;

/// One texture's numbers.
pub struct Audit {
    /// Index into the scan's list.
    pub index: usize,
    pub measure: Measure,
}

/// The largest level of the texture's copy in the pack.
pub fn copy_of(pack: &Path, f: &Found) -> Option<Rgba> {
    let bytes = std::fs::read(crate::pack::file_for(pack, f.key)).ok()?;
    let texture = sb4_hd::dds::read(&bytes)?;
    let pixels = sb4_hd::dds::level_rgba(&texture, 0)?;
    Some(Rgba { width: texture.width, height: texture.height, pixels })
}

/// Every texture in `found` that has a copy in `pack`, audited on all cores.
pub fn audit_all(found: &[Found], pack: &Path) -> Vec<Audit> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<Audit> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(f) = found.get(index) else { break };
                        let Some(copy) = copy_of(pack, f) else { continue };
                        let original = upscale::decode_level(&f.texture, 0);
                        if (copy.width, copy.height) != (original.width * 4, original.height * 4) {
                            continue;
                        }
                        let wrap = (f.texture.wrap_s, f.texture.wrap_t);
                        mine.push(Audit { index, measure: fidelity::measure(&original, &copy, wrap) });
                    }
                    mine
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|stopped| std::panic::resume_unwind(stopped))).collect()
    });
    out.sort_by_key(|a| a.index);
    out
}
