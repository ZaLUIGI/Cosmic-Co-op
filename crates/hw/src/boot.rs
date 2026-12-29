//! The state the console's boot code leaves behind before the game's entry point runs: the
//! executable loaded, the disc's file table in memory, and the low-memory globals the OS reads.

use sb4_runtime::Mem;
use std::path::Path;

pub struct BootImage<'a> {
    /// First 0x20 bytes are copied to the start of memory (game ID and disc header).
    pub boot_bin: &'a [u8],
    pub bi2_bin: &'a [u8],
    pub fst_bin: &'a [u8],
    /// The system-software version the title asks for (from its TMD), as major number.
    pub ios_version: u32,
}

const MEM1_END: u32 = 0x8180_0000;

/// Where the game's share of MEM2 ends. A console's system software keeps the top 10 MiB of 64 for itself; here it is the host's, so
/// the game has all but what the port keeps.
const MEM2_END: u32 = PORT_MEMORY.0;
const MEM2_ARENA_END: u32 = MEM2_END - 0x2_0000;
/// Where the arena ends on a console.
const CONSOLE_ARENA_END: u32 = 0x935E_0000;
/// How much more MEM2 the game has than on a console.
pub const EXTRA_MEMORY: u32 = MEM2_ARENA_END - CONSOLE_ARENA_END;
/// The buffer between the arena and MEM2_END that the OS uses for requests to IOS.
const IPC_BUFFER: (u32, u32) = (MEM2_ARENA_END, MEM2_END);
/// What the game is told IOS keeps for itself.
const IOS_RESERVED: (u32, u32) = (MEM2_END, MEM2_END + 0x2_0000);
/// Guest memory the PC port keeps for data of its own that the game reads (the message text
/// for the controller in use): the top of MEM2, which the game is told is not its own.
pub const PORT_MEMORY: (u32, u32) = (MEM2_TOP - 0x4_0000, MEM2_TOP);
const MEM2_TOP: u32 = 0x9000_0000 + sb4_runtime::mem::MEM2_SIZE;

/// Reads the system-software (IOS) number the title requires from its TMD.
pub fn ios_version_from_tmd(tmd: &[u8]) -> Option<u32> {
    let bytes = tmd.get(0x184..0x18C)?;
    Some(u32::from_be_bytes(bytes[4..8].try_into().unwrap()))
}

/// Reads a file the game cannot start without, at least `least` bytes long. The error names it.
pub fn read_file(path: &Path, least: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind::InvalidData};
    let bytes = std::fs::read(path).map_err(|e| Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    if bytes.len() < least {
        return Err(Error::new(InvalidData, format!("{} is cut off: extract the disc again", path.display())));
    }
    Ok(bytes)
}

pub fn read_boot_files(disc_dir: &Path) -> std::io::Result<(Vec<u8>, Vec<u8>, Vec<u8>, Option<u32>)> {
    let sys = disc_dir.join("sys");
    let boot = read_file(&sys.join("boot.bin"), 0x20)?;
    let bi2 = read_file(&sys.join("bi2.bin"), 0)?;
    // The disc's file table, with the places of the files the mods turned on replace.
    let fst = crate::mods::layout(disc_dir).map_err(std::io::Error::other)?.fst.to_vec();
    let ios = std::fs::read(disc_dir.join("tmd.bin")).ok().and_then(|tmd| ios_version_from_tmd(&tmd));
    Ok((boot, bi2, fst, ios))
}

/// Writes boot state into guest memory. Returns the address the file table was placed at.
pub fn setup(mem: Mem, image: &BootImage) -> u32 {
    let w = |addr: u32, value: u32| mem.w32(addr, value);

    // What the disc's loader does: file table at the top of MEM1, disc info block below it.
    let fst_addr = (MEM1_END - image.fst_bin.len() as u32) & !0x1F;
    let bi2_addr = fst_addr - 0x2000;
    mem.write_bytes(fst_addr, image.fst_bin);
    mem.write_bytes(bi2_addr, &image.bi2_bin[..image.bi2_bin.len().min(0x2000)]);
    mem.write_bytes(0x8000_0000, &image.boot_bin[..0x20]);

    w(0x8000_0020, 0x0D15_EA5E); // boot kind: normal
    w(0x8000_0024, 0x0000_0001);
    w(0x8000_0028, 0x0180_0000); // MEM1 size
    w(0x8000_002C, 0x0000_0023); // retail console
    w(0x8000_0030, 0x0000_0000); // arena low: set by the OS
    w(0x8000_0034, bi2_addr); // arena high
    w(0x8000_0038, fst_addr);
    w(0x8000_003C, image.fst_bin.len() as u32);
    w(0x8000_0060, 0x38A0_0040);
    w(0x8000_00CC, (image.boot_bin[3] == b'P') as u32); // video standard: 0 NTSC, 1 PAL (Europe)
    w(0x8000_00EC, MEM1_END);
    w(0x8000_00F0, 0x0180_0000); // simulated memory size
    w(0x8000_00F4, bi2_addr);
    w(0x8000_00F8, 243_000_000); // bus clock
    w(0x8000_00FC, 729_000_000); // CPU clock

    // The system-software globals at 0x3100.
    w(0x8000_3100, 0x0180_0000); // MEM1 physical size
    w(0x8000_3104, 0x0180_0000); // MEM1 simulated size
    w(0x8000_3108, MEM1_END);
    w(0x8000_310C, 0);
    w(0x8000_3110, 0);
    w(0x8000_3114, 0xDEAD_BEEF);
    w(0x8000_3118, sb4_runtime::mem::MEM2_SIZE); // MEM2 physical size
    w(0x8000_311C, sb4_runtime::mem::MEM2_SIZE); // MEM2 simulated size
    w(0x8000_3120, MEM2_END); // end of MEM2 usable by the game side
    w(0x8000_3124, 0x9000_0800); // MEM2 arena start
    w(0x8000_3128, MEM2_ARENA_END);
    w(0x8000_312C, 0xDEAD_BEEF);
    w(0x8000_3130, IPC_BUFFER.0);
    w(0x8000_3134, IPC_BUFFER.1);
    w(0x8000_3138, 0x0000_0011); // Hollywood revision
    w(0x8000_313C, 0xDEAD_BEEF);
    w(0x8000_3140, image.ios_version << 16 | 0x161D); // system-software version
    w(0x8000_3144, 0x0006_2507); // its build date
    w(0x8000_3148, IOS_RESERVED.0);
    w(0x8000_314C, IOS_RESERVED.1);
    w(0x8000_3150, 0xDEAD_BEEF);
    w(0x8000_3154, 0xDEAD_BEEF);
    w(0x8000_3158, 0x0000_FF16);
    mem.w8(0x8000_315C, 0x80); // booted from disc
    w(0x8000_3160, 0);
    mem.write_bytes(0x8000_3180, &image.boot_bin[..4]); // game code
    w(0x8000_3184, 0x8000_0000); // application type: disc game
    // The version the title requires: the OS checks the running version is at least this.
    w(0x8000_3188, image.ios_version << 16 | 0x161D);
    mem.w16(0x8000_30E6, 0); // not a development console

    fst_addr
}
