//! Expansion interface: three serial channels. The only device present is the one on channel 0,
//! chip select 1, which holds the real-time clock and the small battery-backed settings block
//! (SRAM). Everything else reads as "nothing connected".

use sb4_runtime::Mem;
use std::time::{SystemTime, UNIX_EPOCH};

const CSR_TCINT_MASK: u32 = 1 << 2;
const CSR_TCINT: u32 = 1 << 3;
const CSR_EXIINT_MASK: u32 = 1 << 0;
const CSR_EXIINT: u32 = 1 << 1;
const CSR_EXTINT_MASK: u32 = 1 << 10;
const CSR_EXTINT: u32 = 1 << 11;
const CSR_CS1: u32 = 1 << 8;
/// Status bits cleared by writing 1.
const CSR_STATUS: u32 = CSR_EXIINT | CSR_TCINT | CSR_EXTINT;

/// Byte addresses inside the clock/settings device.
const RTC_BASE: u32 = 0x80_0000;
const SRAM_BASE: u32 = 0x80_0004;
const SRAM_SIZE: u32 = 64;
/// Seconds between the Unix epoch and the console clock's epoch (2000-01-01).
const CLOCK_EPOCH: u64 = 946_684_800;

/// Seconds the player's own clock is ahead of UTC now, daylight saving time included.
#[cfg(windows)]
fn local_offset() -> i64 {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION};
    // Windows.h: the half of the year GetTimeZoneInformation says it is.
    const STANDARD: u32 = 1;
    const DAYLIGHT: u32 = 2;
    // SAFETY: the structure is plain data the call fills in.
    let (zone, season) = unsafe {
        let mut zone: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let season = GetTimeZoneInformation(&mut zone);
        (zone, season)
    };
    let bias = match season {
        TIME_ZONE_ID_INVALID => return 0,
        STANDARD => zone.Bias + zone.StandardBias,
        DAYLIGHT => zone.Bias + zone.DaylightBias,
        _ => zone.Bias,
    };
    -i64::from(bias) * 60
}

#[cfg(unix)]
fn local_offset() -> i64 {
    // SAFETY: `localtime_r` fills the structure it is given and keeps no pointer to it.
    unsafe {
        let now = libc::time(core::ptr::null_mut());
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut local).is_null() {
            return 0;
        }
        i64::from(local.tm_gmtoff)
    }
}

#[cfg(not(any(windows, unix)))]
fn local_offset() -> i64 {
    0
}

/// The time where the player is, in seconds since the console's clock began (2000-01-01): the
/// date and time the game gives a save, and shows on its file select.
pub(crate) fn console_seconds() -> u32 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(CLOCK_EPOCH);
    now.saturating_add_signed(local_offset()).saturating_sub(CLOCK_EPOCH) as u32
}

struct ClockDevice {
    command: Vec<u8>,
    cursor: u32,
    writing: bool,
    sram: [u8; SRAM_SIZE as usize],
}

impl ClockDevice {
    fn new() -> Self {
        let mut sram = [0u8; SRAM_SIZE as usize];
        // Checksums over the (all-zero) settings words: sum and sum of complements.
        sram[2..4].copy_from_slice(&0xFFFCu16.to_be_bytes());
        ClockDevice { command: Vec::new(), cursor: 0, writing: false, sram }
    }

    fn deselect(&mut self) {
        self.command.clear();
    }

    fn read_byte(&mut self) -> u8 {
        let addr = self.cursor;
        self.cursor += 1;
        match addr {
            a if (RTC_BASE..RTC_BASE + 4).contains(&a) => console_seconds().to_be_bytes()[(a - RTC_BASE) as usize],
            a if (SRAM_BASE..SRAM_BASE + SRAM_SIZE).contains(&a) => self.sram[(a - SRAM_BASE) as usize],
            _ => 0,
        }
    }

    fn write_byte(&mut self, byte: u8) {
        if self.command.len() < 4 {
            self.command.push(byte);
            if self.command.len() == 4 {
                let command = u32::from_be_bytes(self.command[..].try_into().unwrap());
                self.writing = command & 0x8000_0000 != 0;
                self.cursor = (command & 0x7FFF_FFFF) >> 6;
            }
            return;
        }
        let addr = self.cursor;
        self.cursor += 1;
        if self.writing && (SRAM_BASE..SRAM_BASE + SRAM_SIZE).contains(&addr) {
            self.sram[(addr - SRAM_BASE) as usize] = byte;
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Channel {
    csr: u32,
    mar: u32,
    length: u32,
    cr: u32,
    data: u32,
}

pub struct Exi {
    channels: [Channel; 3],
    clock: ClockDevice,
}

impl Exi {
    pub fn new() -> Self {
        Exi { channels: [Channel::default(); 3], clock: ClockDevice::new() }
    }

    pub fn interrupt_line(&self) -> bool {
        self.channels.iter().any(|c| {
            (c.csr & CSR_EXIINT != 0 && c.csr & CSR_EXIINT_MASK != 0)
                || (c.csr & CSR_TCINT != 0 && c.csr & CSR_TCINT_MASK != 0)
                || (c.csr & CSR_EXTINT != 0 && c.csr & CSR_EXTINT_MASK != 0)
        })
    }

    pub fn read(&self, offset: u32) -> u32 {
        let Some(channel) = self.channels.get((offset / 0x14) as usize) else { return 0 };
        match offset % 0x14 {
            0x00 => channel.csr,
            0x04 => channel.mar,
            0x08 => channel.length,
            0x0C => channel.cr,
            _ => channel.data,
        }
    }

    pub fn write(&mut self, offset: u32, value: u32, mem: Mem) {
        let index = (offset / 0x14) as usize;
        if index >= self.channels.len() {
            return;
        }
        match offset % 0x14 {
            0x00 => {
                let channel = &mut self.channels[index];
                let was_selected = channel.csr & CSR_CS1 != 0;
                let status = channel.csr & CSR_STATUS & !value;
                channel.csr = (value & !CSR_STATUS) | status;
                if index == 0 && was_selected && channel.csr & CSR_CS1 == 0 {
                    self.clock.deselect();
                }
            }
            0x04 => self.channels[index].mar = value,
            0x08 => self.channels[index].length = value,
            0x0C => {
                self.channels[index].cr = value;
                if value & 1 != 0 {
                    self.transfer(index, mem);
                }
            }
            _ => self.channels[index].data = value,
        }
    }

    /// Runs a transfer to completion: transfers are instantaneous here.
    fn transfer(&mut self, index: usize, mem: Mem) {
        let channel = self.channels[index];
        let has_device = index == 0 && channel.csr & CSR_CS1 != 0;
        let write = (channel.cr >> 2) & 3 == 1;
        if channel.cr & 2 != 0 {
            // DMA between the device and guest memory.
            for i in 0..channel.length {
                let addr = channel.mar.wrapping_add(i);
                if write {
                    let byte = mem.r8(addr);
                    if has_device {
                        self.clock.write_byte(byte);
                    }
                } else {
                    mem.w8(addr, if has_device { self.clock.read_byte() } else { 0xFF });
                }
            }
        } else {
            // Immediate: 1–4 bytes through the data register, most significant byte first.
            let len = ((channel.cr >> 4) & 3) + 1;
            if write {
                for i in 0..len {
                    if has_device {
                        self.clock.write_byte((channel.data >> (24 - 8 * i)) as u8);
                    }
                }
            } else {
                let mut data = 0u32;
                for i in 0..len {
                    let byte = if has_device { self.clock.read_byte() } else { 0xFF };
                    data |= (byte as u32) << (24 - 8 * i);
                }
                self.channels[index].data = data;
            }
        }
        let channel = &mut self.channels[index];
        channel.cr &= !1;
        channel.csr |= CSR_TCINT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_runtime::cpu::TIMEBASE_HZ;

    #[test]
    fn the_clock_is_the_players_own() {
        let offset = local_offset();
        assert!((-12 * 3600..=14 * 3600).contains(&offset) && offset % 900 == 0, "{offset}");
        let utc = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let shown = i64::from(console_seconds()) + CLOCK_EPOCH as i64;
        assert!((shown - utc - offset).abs() <= 1);
        // To the game the time base is the date: it counts on from there.
        crate::set_clock();
        let seconds = sb4_runtime::cpu::time_base() / TIMEBASE_HZ;
        assert!(seconds.abs_diff(u64::from(console_seconds())) <= 1, "{seconds}");
    }

    #[test]
    fn absent_device_reads_all_ones_and_completes() {
        let mem = Mem::new();
        let mut exi = Exi::new();
        exi.write(0x00, 1 << 9, mem); // chip select 2: nothing there
        exi.write(0x10, 0, mem);
        exi.write(0x0C, 0x15, mem); // write 2 bytes
        assert_eq!(exi.read(0x0C) & 1, 0, "transfer finished");
        exi.write(0x0C, 0x31, mem); // read 4 bytes
        assert_eq!(exi.read(0x10), 0xFFFF_FFFF);
    }

    #[test]
    fn sram_reads_back_with_valid_checksum_and_clock_ticks() {
        let mem = Mem::new();
        let mut exi = Exi::new();
        exi.write(0x00, CSR_CS1, mem);
        exi.write(0x10, 0x2000_0100, mem); // read SRAM
        exi.write(0x0C, 0x35, mem); // write 4 bytes (the command)
        exi.write(0x04, 0x8000_1000, mem);
        exi.write(0x08, 64, mem);
        exi.write(0x0C, 0x03, mem); // DMA read
        assert_eq!(mem.r16(0x8000_1002), 0xFFFC);
        exi.write(0x00, 0, mem); // deselect

        exi.write(0x00, CSR_CS1, mem);
        exi.write(0x10, 0x2000_0000, mem); // read clock
        exi.write(0x0C, 0x35, mem);
        exi.write(0x0C, 0x31, mem);
        assert!(exi.read(0x10) > 800_000_000, "seconds since 2000");
        assert!(exi.read(0x00) & CSR_TCINT != 0);
        exi.write(0x00, CSR_CS1 | CSR_TCINT, mem);
        assert_eq!(exi.read(0x00) & CSR_TCINT, 0, "status bit cleared by writing 1");
    }
}
