//! The mail protocol, driven the way the game drives it (sequences taken from the game's own
//! mails at boot).

use super::*;

const VPBS: u32 = 0x8010_0000;
const TABLES: u32 = 0x8011_0000;
const AFC: u32 = 0x8011_1000;
const REVERB: u32 = 0x8011_2000;
const LEFT: u32 = 0x8012_0000;
const RIGHT: u32 = 0x8012_1000;
const ARAM: u32 = 0x8013_0000;

struct Harness {
    mem: Mem,
    dac: Dac,
    mails: Vec<Mail>,
}

impl Harness {
    fn new() -> Harness {
        let mem = Mem::new();
        let mut dac = Dac::default();
        let mut mails = Vec::new();
        dac.start(&mut mails);
        assert_eq!(mails, vec![(DSP_INIT, true), (0xF355_1111, false)]);
        mails.clear();
        Harness { mem, dac, mails }
    }

    fn send(&mut self, mail: u32) -> Next {
        self.dac.handle_mail(mail, self.mem, &mut self.mails)
    }

    fn command(&mut self, words: &[u32]) {
        self.send(words.len() as u32);
        for &w in words {
            self.send(w);
        }
    }

    fn take(&mut self) -> Vec<Mail> {
        std::mem::take(&mut self.mails)
    }

    /// The game's per-frame voice release: a zero mail, then group and flags, per 16 voices.
    fn release_groups(&mut self, groups: u32, flags: impl Fn(u32) -> u16) {
        for g in 0..groups {
            self.send(0);
            self.send(g << 16 | flags(g) as u32);
        }
    }

    fn setup(&mut self) {
        self.command(&[0x8E00_0000, ARAM]);
        assert_eq!(self.take(), vec![(DSP_SYNC, true), (0xF355_8E00, false)]);
        self.command(&[0x8100_0040, VPBS, TABLES, AFC, REVERB]);
        assert_eq!(self.take(), vec![(DSP_SYNC, true), (0xF355_8100, false)]);
    }
}

#[test]
fn program_hash_matches_dolphins_hash_ector() {
    assert_eq!(program_hash(&[]), 0);
    // crc ^= byte, then rotate left by 3.
    assert_eq!(program_hash(&[1]), 8);
    assert_eq!(program_hash(&[1, 1]), (8 ^ 1) << 3);
    assert_eq!(program_hash(&[0xFF; 1]), 0x7F8);
    assert_eq!(identify(0xD643_001F), Some("Super Mario Galaxy 1 and 2"));
    assert_eq!(identify(0x1234_5678), None);
}

#[test]
fn commands_are_acknowledged_with_their_sync_word() {
    let mut h = Harness::new();
    h.setup();
    // Nop-like commands still answer.
    h.command(&[0x8312_0000]);
    assert_eq!(h.take(), vec![(DSP_SYNC, true), (0xF355_8312, false)]);
    h.command(&[0x8D00_0000, 0xABCD]);
    assert_eq!(h.take(), vec![(DSP_SYNC, true), (0xF355_8D00, false)]);
}

#[test]
fn a_render_command_mixes_frames_as_the_game_releases_voices() {
    let mut h = Harness::new();
    h.setup();
    // Two frames, output volume 1.0, then the left and right buffers and two unused words.
    h.command(&[0x8202_1000, LEFT, RIGHT, 0, 0]);
    assert!(h.take().is_empty(), "nothing is mixed before the first group is released");

    h.release_groups(3, |_| 0);
    assert!(h.take().is_empty(), "the frame needs all four groups");
    h.release_groups(1, |_| 0);
    // Group numbers are absolute: the fourth mail named group 0 again, so the frame is still
    // waiting for group 3.
    assert!(h.take().is_empty());
    h.send(0);
    h.send(3 << 16);
    assert_eq!(h.take(), vec![(DSP_SYNC, true), (0xF355_FF00, false)]);

    h.release_groups(4, |_| 0);
    assert_eq!(h.take(), vec![(DSP_SYNC, true), (0xF355_FF01, false), (DSP_FRAME_END, true)]);

    // Commands wait for "continue" after a frame end.
    h.command(&[0x8E00_0000, ARAM]);
    assert!(h.take().is_empty());
    h.send(MAIL_CONTINUE);
    assert_eq!(h.take(), vec![(DSP_SYNC, true), (0xF355_8E00, false)]);
}

#[test]
fn released_voices_reach_the_output_buffers() {
    let mut h = Harness::new();
    let mem = h.mem;
    // Resampling filter: first tap only, full scale.
    let mut tables = vec![0u8; 0x500];
    for row in 0..0x40 {
        tables[row * 8..row * 8 + 2].copy_from_slice(&0x7FFFu16.to_be_bytes());
    }
    mem.write_bytes(TABLES, &tables);
    mem.write_bytes(AFC, &[0; 64]);
    mem.write_bytes(REVERB, &[0; 0x80]);
    // Voice 17: PCM16 at 1:1 from the audio area, to front right at 0x7FFF.
    let mut vpb = vpb::Vpb::zeroed();
    vpb.w[vpb::ENABLED] = 1;
    vpb.w[vpb::RESAMPLING_RATIO] = 0x1000;
    vpb.w[vpb::SOURCE] = vpb::source::PCM16;
    vpb.w[vpb::RESET] = 1;
    vpb.w[vpb::LOOP_START_POSITION + 1] = 0x200;
    for i in 0..4 {
        vpb.w[vpb::RESAMPLE_HISTORY + i] = 0x4000;
    }
    vpb.w[vpb::Vpb::channel(0, 0)] = 0x0D60;
    vpb.w[vpb::Vpb::channel(0, 1)] = 0x7FFF;
    vpb.w[vpb::Vpb::channel(0, 2)] = 0x7FFF;
    let words: Vec<u8> = vpb.w.iter().flat_map(|w| w.to_be_bytes()).collect();
    mem.write_bytes(VPBS + 17 * 0x180, &words);
    mem.write_bytes(ARAM, &[0x40, 0x00].repeat(0x200));
    h.setup();

    h.command(&[0x8202_1000, LEFT, RIGHT, 0, 0]);
    // Voice 17 is group 1, bit 14 (bit 15 is the group's first voice).
    let flags = |g: u32| if g == 1 { 1 << 14 } else { 0 };
    h.release_groups(4, flags);
    h.release_groups(4, flags);
    assert_eq!(h.take().last(), Some(&(DSP_FRAME_END, true)));

    let read = |addr: u32| -> Vec<i16> {
        mem.read_bytes(addr, 2 * FRAME as u32 * 2).chunks_exact(2).map(|p| i16::from_be_bytes([p[0], p[1]])).collect()
    };
    let right = read(RIGHT);
    assert!(right.iter().all(|&s| s == 8191), "both frames, one after the other: {right:?}");
    assert!(read(LEFT).iter().all(|&s| s == 0));

    // A voice whose flag is clear is not touched.
    let flags_clear = |_| 0;
    h.send(MAIL_CONTINUE);
    h.command(&[0x8201_1000, LEFT, RIGHT, 0, 0]);
    h.release_groups(4, flags_clear);
    assert_eq!(h.take().last(), Some(&(DSP_FRAME_END, true)));
    assert!(read(RIGHT)[..FRAME].iter().all(|&s| s == 0));
}

#[test]
fn a_sync_mail_outside_rendering_halts_the_program() {
    let mut h = Harness::new();
    h.setup();
    h.send(0);
    assert!(h.dac.halted());
    let notices = h.dac.take_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    // Mail after a halt is ignored.
    h.command(&[0x8E00_0000, ARAM]);
    assert!(h.take().is_empty());
}

#[test]
fn unknown_commands_halt() {
    let mut h = Harness::new();
    h.command(&[0x8500_0000]);
    assert!(h.dac.halted());
    assert!(h.take().is_empty());
}

#[test]
fn a_new_program_is_described_in_ten_mails() {
    let mut h = Harness::new();
    h.setup();
    h.command(&[0x8201_1000, LEFT, RIGHT, 0, 0]);
    h.release_groups(4, |_| 0);
    h.take();
    assert_eq!(h.send(MAIL_NEW_UCODE), Next::Stay);
    let words = [0, 0, 0, 0x8070_0000, 0x1F00, 0, 0x10, 0, 0, 0];
    for (i, &w) in words.iter().enumerate() {
        let next = h.send(w);
        if i < 9 {
            assert_eq!(next, Next::Stay);
        } else {
            assert_eq!(next, Next::Switch { address: 0x8070_0000, length: 0x1F00 });
        }
    }
    assert_eq!(h.send(MAIL_RESET), Next::Reset);
}
