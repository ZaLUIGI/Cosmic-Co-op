//! The MEM2 the game has here beyond a console's goes to its stages. The game gives its resident heap all of MEM2 but a fixed share, so
//! that heap is kept at its console size, and the heap after it, which each stage's files and objects come from, has the rest.

use sb4_code::at;
use sb4_hw::boot::EXTRA_MEMORY;
use sb4_runtime::Cpu;

unsafe extern "Rust" {
    /// `createExpHeap(size, parent, errors)`.
    safe fn orig_fn_804bc930(c: &mut Cpu);
    /// `HeapMemoryWatcher::createFileCacheHeapOnGameHeap(this, size)`.
    safe fn orig_fn_804bcb40(c: &mut Cpu);
}

/// Where `HeapMemoryWatcher::createHeaps` makes the resident heap in MEM2.
const RESIDENT_HEAP_MADE: u32 = at(0x804B_CF0C);
/// The share of a stage's files (archives, models, textures); its objects have the rest.
const EXTRA_FILES: u32 = 24 << 20;

#[unsafe(no_mangle)]
pub fn hle_memory_make_heap(c: &mut Cpu) {
    if c.lr == RESIDENT_HEAP_MADE && c.r[3] != u32::MAX {
        c.r[3] = c.r[3].saturating_sub(EXTRA_MEMORY);
    }
    orig_fn_804bc930(c);
}

#[unsafe(no_mangle)]
pub fn hle_memory_make_file_cache(c: &mut Cpu) {
    c.r[4] += EXTRA_FILES;
    orig_fn_804bcb40(c);
}
