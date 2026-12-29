//! Guest memory.
//!
//! The console has 24 MiB of MEM1 at physical 0 and 64 MiB of MEM2 at physical 0x1000_0000; here MEM2
//! has the 128 MiB of a development kit, so a stage has room for the other players' models. The
//! game sees each through a cached (0x8…/0x9…) and an uncached (0xC…/0xD…) window; both map to
//! the same bytes, so a guest address is turned into a physical one by dropping its top two bits.
//! Hardware registers sit at physical 0x0C00_0000–0x0DFF_FFFF and the embedded frame buffer's
//! CPU window at 0x0800_0000; the whole 0x0800_0000–0x0FFF_FFFF range is routed to [`Hardware`].
//!
//! The whole 1 GiB physical space is reserved but only MEM1 and MEM2 are backed, so a stray guest
//! pointer faults instead of scribbling over host memory.

use std::sync::OnceLock;

pub const MEM1_SIZE: u32 = 0x0180_0000;
pub const MEM2_PHYS: u32 = 0x1000_0000;
pub const MEM2_SIZE: u32 = 0x0800_0000;
const PHYS_MASK: u32 = 0x3FFF_FFFF;
const SPACE: usize = 0x4000_0000;

/// Memory-mapped hardware registers.
pub trait Hardware: Sync {
    /// `size` is 1, 2 or 4 bytes; the value is returned in the low bits.
    fn read(&self, addr: u32, size: u32) -> u32;
    fn write(&self, addr: u32, size: u32, value: u32);
}

static HARDWARE: OnceLock<&'static dyn Hardware> = OnceLock::new();

/// Installs the hardware register handler. Call once at startup.
pub fn install_hardware(hw: &'static dyn Hardware) {
    if HARDWARE.set(hw).is_err() {
        panic!("hardware installed twice");
    }
}

#[cold]
#[inline(never)]
fn mmio_read(addr: u32, size: u32) -> u32 {
    match HARDWARE.get() {
        Some(hw) => hw.read(addr, size),
        None => panic!("read of hardware register {addr:#010x} with no hardware installed"),
    }
}

#[cold]
#[inline(never)]
fn mmio_write(addr: u32, size: u32, value: u32) {
    match HARDWARE.get() {
        Some(hw) => hw.write(addr, size, value),
        None => panic!("write of hardware register {addr:#010x} with no hardware installed"),
    }
}

/// Handle to guest memory. Cheap to copy; all copies refer to the same memory.
#[derive(Clone, Copy)]
pub struct Mem {
    base: *mut u8,
}

// SAFETY: `base` points to memory that lives for the rest of the process and is never moved or
// freed. Guest threads share it exactly as they share the console's RAM: the accesses are plain
// loads and stores of the guest's own words, as the recompiled game makes them.
unsafe impl Send for Mem {}
// SAFETY: as for `Send`: the pointer is only ever used for loads and stores inside the mapping.
unsafe impl Sync for Mem {}

#[cfg(windows)]
mod sys {
    use core::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn VirtualAlloc(addr: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
    }
    pub const MEM_COMMIT: u32 = 0x1000;
    pub const MEM_RESERVE: u32 = 0x2000;
    pub const PAGE_NOACCESS: u32 = 0x01;
    pub const PAGE_READWRITE: u32 = 0x04;
}

impl Mem {
    /// Allocates zeroed guest memory. It lives for the rest of the process.
    pub fn new() -> Mem {
        #[cfg(windows)]
        let base = unsafe {
            use sys::*;
            let base = VirtualAlloc(core::ptr::null_mut(), SPACE, MEM_RESERVE, PAGE_NOACCESS) as *mut u8;
            assert!(!base.is_null(), "could not reserve guest address space");
            for (start, size) in [(0u32, MEM1_SIZE), (MEM2_PHYS, MEM2_SIZE)] {
                let p = VirtualAlloc(base.add(start as usize).cast(), size as usize, MEM_COMMIT, PAGE_READWRITE);
                assert!(!p.is_null(), "could not commit guest memory");
            }
            base
        };
        #[cfg(unix)]
        let base = unsafe {
            let reserved = libc::mmap(
                core::ptr::null_mut(),
                SPACE,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE,
                -1,
                0,
            );
            assert!(reserved != libc::MAP_FAILED, "could not reserve guest address space");
            let base = reserved as *mut u8;
            for (start, size) in [(0u32, MEM1_SIZE), (MEM2_PHYS, MEM2_SIZE)] {
                let rw = libc::PROT_READ | libc::PROT_WRITE;
                let status = libc::mprotect(base.add(start as usize).cast(), size as usize, rw);
                assert!(status == 0, "could not commit guest memory");
                // Linux: large pages for it, where the system gives them to who asks (most do,
                // and only to who asks). Every load and store of the game's code goes into these
                // 88 MB, far more than a processor's table of small pages reaches. (Asked for,
                // not needed: what the system answers is not looked at. Not measured on a PC of
                // ours: the Linux here has no such pages.)
                #[cfg(target_os = "linux")]
                libc::madvise(base.add(start as usize).cast(), size as usize, libc::MADV_HUGEPAGE);
            }
            base
        };
        #[cfg(not(any(windows, unix)))]
        let base = unsafe {
            let layout = std::alloc::Layout::from_size_align(SPACE, 4096).unwrap();
            let base = std::alloc::alloc_zeroed(layout);
            assert!(!base.is_null(), "could not allocate guest memory");
            base
        };
        Mem { base }
    }

    /// The physical guest address a host pointer falls on, if it lies in the guest's reserved
    /// address space (for reporting faults).
    pub fn physical_of(&self, host: usize) -> Option<u32> {
        let base = self.base as usize;
        (host >= base && host < base + SPACE).then(|| (host - base) as u32)
    }

    /// True if a guest address refers to hardware (registers, the frame buffer window) rather
    /// than RAM.
    #[inline(always)]
    pub fn is_mmio(addr: u32) -> bool {
        addr & 0x3800_0000 == 0x0800_0000
    }

    /// True if `len` bytes at `addr` lie entirely inside MEM1 or MEM2.
    #[inline]
    pub fn is_ram(addr: u32, len: u32) -> bool {
        Mem::is_ram_wide(addr, len as u64)
    }

    /// [`Mem::is_ram`] for a length that has not been checked to fit 32 bits: a host buffer of
    /// 4 GiB and a few bytes must not pass for one of a few bytes.
    #[inline]
    fn is_ram_wide(addr: u32, len: u64) -> bool {
        let phys = addr & PHYS_MASK;
        let end = phys as u64 + len.min(u64::MAX / 2);
        // Guest code uses the 0x8/0x9/0xC/0xD windows; system software passes physical
        // addresses (0x0/0x1).
        let window_ok = matches!(addr >> 28, 0x0 | 0x1 | 0x8 | 0x9 | 0xC | 0xD);
        window_ok
            && (end <= MEM1_SIZE as u64
                || (phys >= MEM2_PHYS && end <= MEM2_PHYS as u64 + MEM2_SIZE as u64))
    }

    #[inline(always)]
    fn ptr(&self, addr: u32) -> *mut u8 {
        // SAFETY: the offset is under 1 GiB, which is the size of the reserved mapping, so the
        // result stays inside it. (Reading or writing where nothing is backed faults, which is
        // the point of reserving the whole space.)
        unsafe { self.base.add((addr & PHYS_MASK) as usize) }
    }

    #[inline(always)]
    pub fn r8(&self, addr: u32) -> u8 {
        if Mem::is_mmio(addr) {
            return mmio_read(addr, 1) as u8;
        }
        unsafe { self.ptr(addr).read() }
    }
    #[inline(always)]
    pub fn r16(&self, addr: u32) -> u16 {
        if Mem::is_mmio(addr) {
            return mmio_read(addr, 2) as u16;
        }
        u16::from_be(unsafe { self.ptr(addr).cast::<u16>().read_unaligned() })
    }
    #[inline(always)]
    pub fn r32(&self, addr: u32) -> u32 {
        if Mem::is_mmio(addr) {
            return mmio_read(addr, 4);
        }
        u32::from_be(unsafe { self.ptr(addr).cast::<u32>().read_unaligned() })
    }
    #[inline(always)]
    pub fn r64(&self, addr: u32) -> u64 {
        if Mem::is_mmio(addr) {
            return (mmio_read(addr, 4) as u64) << 32 | mmio_read(addr.wrapping_add(4), 4) as u64;
        }
        u64::from_be(unsafe { self.ptr(addr).cast::<u64>().read_unaligned() })
    }
    #[inline(always)]
    pub fn w8(&self, addr: u32, v: u8) {
        if Mem::is_mmio(addr) {
            return mmio_write(addr, 1, v as u32);
        }
        unsafe { self.ptr(addr).write(v) }
    }
    #[inline(always)]
    pub fn w16(&self, addr: u32, v: u16) {
        if Mem::is_mmio(addr) {
            return mmio_write(addr, 2, v as u32);
        }
        unsafe { self.ptr(addr).cast::<u16>().write_unaligned(v.to_be()) }
    }
    #[inline(always)]
    pub fn w32(&self, addr: u32, v: u32) {
        if Mem::is_mmio(addr) {
            return mmio_write(addr, 4, v);
        }
        unsafe { self.ptr(addr).cast::<u32>().write_unaligned(v.to_be()) }
    }
    #[inline(always)]
    pub fn w64(&self, addr: u32, v: u64) {
        if Mem::is_mmio(addr) {
            mmio_write(addr, 4, (v >> 32) as u32);
            return mmio_write(addr.wrapping_add(4), 4, v as u32);
        }
        unsafe { self.ptr(addr).cast::<u64>().write_unaligned(v.to_be()) }
    }

    /// Byte-reversed (little-endian) accesses for `lhbrx`/`lwbrx`/`sthbrx`/`stwbrx`.
    #[inline(always)]
    pub fn r16le(&self, addr: u32) -> u16 {
        self.r16(addr).swap_bytes()
    }
    #[inline(always)]
    pub fn r32le(&self, addr: u32) -> u32 {
        self.r32(addr).swap_bytes()
    }
    #[inline(always)]
    pub fn w16le(&self, addr: u32, v: u16) {
        self.w16(addr, v.swap_bytes())
    }
    #[inline(always)]
    pub fn w32le(&self, addr: u32, v: u32) {
        self.w32(addr, v.swap_bytes())
    }

    #[inline(always)]
    pub fn rf32(&self, addr: u32) -> f32 {
        f32::from_bits(self.r32(addr))
    }
    #[inline(always)]
    pub fn rf64(&self, addr: u32) -> f64 {
        f64::from_bits(self.r64(addr))
    }
    #[inline(always)]
    pub fn wf32(&self, addr: u32, v: f32) {
        self.w32(addr, v.to_bits())
    }
    #[inline(always)]
    pub fn wf64(&self, addr: u32, v: f64) {
        self.w64(addr, v.to_bits())
    }

    /// `dcbz`: clears the 32-byte cache block containing `addr`.
    #[inline(always)]
    pub fn zero_block(&self, addr: u32) {
        let block = addr & !31;
        if Mem::is_mmio(block) {
            return;
        }
        // SAFETY: the block is not hardware, and a guest address that is not backed faults, as
        // for every other access.
        unsafe { self.ptr(block).write_bytes(0, 32) }
    }

    /// Copies host bytes into guest RAM. Panics if the range is not RAM.
    pub fn write_bytes(&self, addr: u32, data: &[u8]) {
        assert!(Mem::is_ram_wide(addr, data.len() as u64), "guest range {addr:#010x}+{:#x} is not RAM", data.len());
        // SAFETY: the range is inside RAM (checked above, with the full length), and a host
        // slice cannot overlap the guest mapping, which nothing else hands out for writing.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr(addr), data.len()) }
    }

    /// Copies guest RAM out to a host buffer. Panics if the range is not RAM.
    pub fn read_bytes(&self, addr: u32, len: u32) -> Vec<u8> {
        assert!(Mem::is_ram(addr, len), "guest range {addr:#010x}+{len:#x} is not RAM");
        let mut out = vec![0u8; len as usize];
        // SAFETY: the range is inside RAM (checked above), and `out` holds `len` bytes of its own.
        unsafe { core::ptr::copy_nonoverlapping(self.ptr(addr), out.as_mut_ptr(), len as usize) }
        out
    }

    /// A view of `len` bytes of guest RAM at `addr`, or `None` if the range is not RAM.
    ///
    /// The view aliases live guest memory: only read it while no other host thread can be
    /// writing that range (the graphics stream reads it on the guest thread that issued it).
    #[inline]
    pub fn bytes(&self, addr: u32, len: u32) -> Option<&'static [u8]> {
        if !Mem::is_ram(addr, len) {
            return None;
        }
        // SAFETY: the range is inside RAM, which is mapped for the life of the process.
        Some(unsafe { core::slice::from_raw_parts(self.ptr(addr), len as usize) })
    }

    /// Reads a NUL-terminated string (at most `max` bytes) from guest RAM.
    pub fn read_cstr(&self, addr: u32, max: u32) -> String {
        let mut bytes = Vec::new();
        for i in 0..max {
            if !Mem::is_ram(addr.wrapping_add(i), 1) {
                break;
            }
            let b = self.r8(addr.wrapping_add(i));
            if b == 0 {
                break;
            }
            bytes.push(b);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Fills guest RAM with a byte. Panics if the range is not RAM.
    pub fn fill(&self, addr: u32, value: u8, len: u32) {
        assert!(Mem::is_ram(addr, len), "guest range {addr:#010x}+{len:#x} is not RAM");
        // SAFETY: the range is inside RAM (checked above).
        unsafe { self.ptr(addr).write_bytes(value, len as usize) }
    }
}

impl Default for Mem {
    fn default() -> Self {
        Mem::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_endian_and_mirrors() {
        let m = Mem::new();
        m.w32(0x8000_1000, 0x1122_3344);
        assert_eq!(m.r8(0x8000_1000), 0x11);
        assert_eq!(m.r16(0x8000_1002), 0x3344);
        assert_eq!(m.r32(0xC000_1000), 0x1122_3344, "uncached mirror sees the same bytes");
        assert_eq!(m.r32le(0x8000_1000), 0x4433_2211);
        m.w64(0x9000_0008, 0x0102_0304_0506_0708);
        assert_eq!(m.r32(0xD000_000C), 0x0506_0708, "MEM2 mirror");
        m.wf32(0x8000_2000, 1.5);
        assert_eq!(m.rf32(0x8000_2000), 1.5);
        m.wf64(0x8000_2008, -2.25);
        assert_eq!(m.rf64(0x8000_2008), -2.25);
    }

    #[test]
    fn ranges() {
        assert!(Mem::is_mmio(0xCC00_8000));
        assert!(Mem::is_mmio(0xCD00_6000));
        assert!(Mem::is_mmio(0xC840_0000), "frame buffer window");
        assert!(!Mem::is_mmio(0x8000_0000));
        assert!(!Mem::is_mmio(0x9300_0000));
        assert!(!Mem::is_mmio(0xC100_0000));
        assert!(Mem::is_ram(0x8000_0000, MEM1_SIZE));
        assert!(!Mem::is_ram(0x8000_0000, MEM1_SIZE + 1));
        assert!(Mem::is_ram(0x9000_0000, MEM2_SIZE));
        assert!(Mem::is_ram(0x0000_0000, 4), "physical addresses are accepted");
        assert!(!Mem::is_ram(0x2000_0000, 4));
        assert!(!Mem::is_ram(0x0180_0000, 4));
        assert!(!Mem::is_ram(0xCC00_8000, 4));
    }

    #[test]
    fn a_host_buffer_of_over_four_gigabytes_is_not_taken_for_a_small_one() {
        // `data.len() as u32` made 4 GiB + 16 bytes into 16, which fits; the whole length must be
        // asked about, as it is what gets copied.
        assert!(Mem::is_ram_wide(0x8000_0000, 16));
        assert!(!Mem::is_ram_wide(0x8000_0000, (1 << 32) + 16));
        assert!(!Mem::is_ram_wide(0x8000_0000, u64::MAX));
        assert!(!Mem::is_ram(0x8000_0000, u32::MAX));
    }

    #[test]
    fn zero_block_clears_aligned_32() {
        let m = Mem::new();
        m.fill(0x8000_3000, 0xFF, 96);
        m.zero_block(0x8000_3027);
        assert_eq!(m.r8(0x8000_301F), 0xFF);
        assert_eq!(m.r32(0x8000_3020), 0);
        assert_eq!(m.r32(0x8000_303C), 0);
        assert_eq!(m.r8(0x8000_3040), 0xFF);
    }
}
