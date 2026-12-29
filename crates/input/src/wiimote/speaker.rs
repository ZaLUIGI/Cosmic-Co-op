//! Optional real remote output for the game's existing 6 kHz mono stream.
//! The HID thread takes one 20-byte, 2 kHz signed PCM report every 10 ms.
//! Protocol reference: https://www.wiibrew.org/wiki/Wii_Remote#Speaker
use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Channel {
    active: bool,
    samples: VecDeque<i16>,
    next: Option<Instant>,
}

static CHANNELS: LazyLock<[Mutex<Channel>; super::REMOTES]> = LazyLock::new(Default::default);
const PACKET: usize = 60;
const LIMIT: usize = PACKET * 10;
const PERIOD: Duration = Duration::from_millis(10);

fn channel(slot: usize) -> Option<std::sync::MutexGuard<'static, Channel>> {
    Some(CHANNELS.get(slot)?.lock().unwrap_or_else(|e| e.into_inner()))
}

pub(super) fn off(slot: usize) {
    if let Some(mut ch) = channel(slot) {
        *ch = Channel::default();
    }
}

pub(crate) fn clear(slot: u32) {
    if let Some(mut ch) = channel(slot as usize) {
        ch.samples.clear();
        ch.next = None;
    }
}

pub(crate) fn push(slot: u32, samples: &[i16], rate: u32, gain: f32) -> bool {
    let Some(mut ch) = channel(slot as usize) else { return false };
    if rate != 6000 || !ch.active {
        return false;
    }
    let level = crate::pad_speaker::volume();
    if level > 0.0 {
        let recent = &samples[samples.len().saturating_sub(LIMIT)..];
        let excess = (ch.samples.len() + recent.len()).saturating_sub(LIMIT);
        ch.samples.drain(..excess);
        ch.samples.extend(recent.iter().map(|&s| (s as f32 * gain) as i16));
    } else {
        ch.samples.clear();
    }
    true
}

pub(crate) fn backlog(slot: u32) -> Option<usize> {
    let ch = channel(slot as usize)?;
    ch.active.then_some(ch.samples.len())
}

impl Channel {
    fn packet(&mut self, now: Instant, motor: bool, volume: f32) -> Option<Vec<u8>> {
        if volume <= 0.0 {
            self.samples.clear();
        }
        if self.samples.is_empty() || self.next.is_some_and(|at| now < at) {
            return None;
        }
        // Keep a steady schedule across short input polling jitter. A long
        // pause is never paid back with a burst of Bluetooth output.
        self.next = Some(self.next.filter(|&at| now.saturating_duration_since(at) < PERIOD).unwrap_or(now) + PERIOD);
        let mut report = vec![0; 22];
        report[0] = 0x18;
        report[1] = 20 << 3 | u8::from(motor);
        let mut samples = self.samples.drain(..PACKET.min(self.samples.len())).map(i32::from);
        for b in &mut report[2..] {
            let sum: i32 = samples.by_ref().take(3).sum();
            *b = ((sum as f32 * volume / 768.0).round() as i8) as u8;
        }
        Some(report)
    }
}

pub(super) fn poll(slot: usize, enabled: bool, motor: bool, now: Instant) -> Option<Vec<u8>> {
    let mut ch = channel(slot)?;
    if !enabled {
        if ch.active {
            *ch = Channel::default();
        }
        return None;
    }
    ch.active = true;
    ch.packet(now, motor, crate::pad_speaker::volume())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_reports_are_signed_paced_and_keep_the_rumble_bit() {
        let mut ch = Channel { samples: [i16::MIN; 120].into(), ..Default::default() };
        let now = Instant::now();
        let report = ch.packet(now, true, 1.0).unwrap();
        assert_eq!(&report[..2], &[0x18, 0xa1]);
        assert_eq!(&report[2..], &[128; 20]);
        assert!(ch.packet(now + PERIOD / 2, false, 1.0).is_none());
        assert_eq!(ch.packet(now + PERIOD, false, 0.5).unwrap()[2], 192);
        assert!(ch.samples.is_empty());
        ch.samples.extend([768, -768, 768, 768]);
        assert_eq!(&ch.packet(now + PERIOD * 2, false, 1.0).unwrap()[2..5], &[1, 1, 0]);
        ch.samples.push_back(7);
        assert!(ch.packet(now + PERIOD * 2, false, 0.0).is_none());
        assert!(ch.samples.is_empty());
    }
}
