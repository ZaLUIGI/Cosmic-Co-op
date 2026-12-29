use super::*;

const VPBS: u32 = 0x8010_0000;
const TABLES: u32 = 0x8011_0000;
const AFC_COEFFS: u32 = 0x8011_1000;
const OUT_LEFT: u32 = 0x8012_0000;
const OUT_RIGHT: u32 = 0x8012_1000;
/// Base of the area standing in for audio RAM; voice addresses are offsets from it.
const ARAM: u32 = 0x8013_0000;
const MRAM_SAMPLES: u32 = 0x8014_0000;
const MRAM_LOOP: u32 = 0x8015_0000;
const REVERB_PBS: u32 = 0x8016_0000;
const DELAY_LINE: u32 = 0x8017_0000;

const FRONT_LEFT: u16 = 0x0D00;
const FRONT_RIGHT: u16 = 0x0D60;

fn write_words(mem: Mem, addr: u32, words: &[u16]) {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    mem.write_bytes(addr, &bytes);
}

fn read_samples(mem: Mem, addr: u32, count: usize) -> Vec<i16> {
    mem.read_bytes(addr, count as u32 * 2).chunks_exact(2).map(|p| i16::from_be_bytes([p[0], p[1]])).collect()
}

/// A renderer whose resampling filter takes only the first tap, at full scale, so a 1:1 voice
/// comes out as its input delayed by the four history samples (times 0x7FFF/0x8000).
fn setup() -> (Mem, Renderer) {
    let mem = Mem::new();
    let mut tables = vec![0u16; 0x280];
    for row in 0..0x40 {
        tables[row * 4] = 0x7FFF;
    }
    // Sine table: 1.0 at 0, falling to 0 at 0x7F.
    for i in 0..0x80 {
        tables[0x200 + i] = ((0x7F - i) as u32 * 0x7FFF / 0x7F) as u16;
    }
    write_words(mem, TABLES, &tables);
    // AFC coefficient pair 0 is (0, 0): no prediction.
    write_words(mem, AFC_COEFFS, &[0; 32]);
    let mut r = Renderer::default();
    r.set_vpb_base(VPBS);
    r.load_tables(mem, TABLES, AFC_COEFFS);
    r.set_aram_base(ARAM);
    r.set_output(0x1000, OUT_LEFT, OUT_RIGHT);
    (mem, r)
}

fn voice(fields: &[(usize, u16)]) -> Vpb {
    let mut vpb = Vpb::zeroed();
    vpb.w[vpb::ENABLED] = 1;
    vpb.w[vpb::RESAMPLING_RATIO] = 0x1000;
    for &(at, value) in fields {
        vpb.w[at] = value;
    }
    vpb
}

fn put_voice(mem: Mem, id: u16, vpb: &Vpb) {
    write_words(mem, VPBS + id as u32 * 0x180, &vpb.w);
}

fn get_voice(mem: Mem, id: u16) -> Vpb {
    Vpb::load(mem, VPBS + id as u32 * 0x180).unwrap()
}

fn render_frame(mem: Mem, r: &mut Renderer, voices: &[u16]) {
    r.prepare_frame(mem);
    for &v in voices {
        r.add_voice(mem, v);
    }
    r.finalize_frame(mem);
}

/// PCM16 samples at `offset` in the audio RAM area.
fn put_pcm16(mem: Mem, offset: u32, samples: &[i16]) {
    let words: Vec<u16> = samples.iter().map(|&s| s as u16).collect();
    write_words(mem, ARAM + offset, &words);
}

#[test]
fn a_pcm16_voice_mixes_into_its_channel_and_reaches_the_output() {
    let (mem, mut r) = setup();
    put_pcm16(mem, 0, &[0x4000; 0x100]);
    let vpb = voice(&[
        (vpb::SOURCE, source::PCM16),
        (vpb::RESET, 1),
        (vpb::LOOP_START_POSITION + 1, 0x100),
        (Vpb::channel(0, 0), FRONT_LEFT),
        (Vpb::channel(0, 1), 0x7FFF),
        (Vpb::channel(0, 2), 0x7FFF),
    ]);
    put_voice(mem, 0, &vpb);
    render_frame(mem, &mut r, &[0]);

    // Resampled 0x4000 * 0xFFFE >> 16 = 16383, mixed at 0x7FFF: 16383 * 0x7FFF >> 16 = 8191.
    let left = read_samples(mem, OUT_LEFT, FRAME);
    assert_eq!(&left[..4], &[0; 4], "the four history samples come first");
    assert!(left[4..].iter().all(|&s| s == 8191), "{left:?}");
    assert!(read_samples(mem, OUT_RIGHT, FRAME).iter().all(|&s| s == 0));

    let after = get_voice(mem, 0);
    assert_eq!(after.w[vpb::RESET], 0, "reset consumed");
    assert_eq!(after.get32(vpb::REMAINING_LENGTH), 0x100 - 0x50);
    assert_eq!(after.get32(vpb::CURRENT_ARAM_ADDRESS), 0xA0);
    assert_eq!(&after.w[vpb::RESAMPLE_HISTORY..vpb::RESAMPLE_HISTORY + 4], &[0x4000; 4]);
    assert!(!after.flag(vpb::DONE));

    // The next frame goes to the following output block.
    render_frame(mem, &mut r, &[0]);
    let left = read_samples(mem, OUT_LEFT + 0xA0, FRAME);
    assert!(left.iter().all(|&s| s == 8191), "history carried over: {left:?}");
}

#[test]
fn output_volume_is_four_point_twelve() {
    let (mem, mut r) = setup();
    put_pcm16(mem, 0, &[0x4000; 0x100]);
    put_voice(
        mem,
        0,
        &voice(&[
            (vpb::SOURCE, source::PCM16),
            (vpb::RESET, 1),
            (vpb::LOOP_START_POSITION + 1, 0x100),
            (Vpb::channel(0, 0), FRONT_RIGHT),
            (Vpb::channel(0, 1), 0x7FFF),
            (Vpb::channel(0, 2), 0x7FFF),
        ]),
    );
    r.set_output(0x2000, OUT_LEFT, OUT_RIGHT);
    render_frame(mem, &mut r, &[0]);
    assert_eq!(read_samples(mem, OUT_RIGHT, FRAME)[10], 8191 * 2);
}

#[test]
fn looping_pcm16_continues_from_the_loop_point() {
    let (mem, r) = setup();
    let samples: Vec<i16> = (0..0x30).collect();
    put_pcm16(mem, 0x200, &samples);
    let mut vpb = voice(&[
        (vpb::SOURCE, source::PCM16),
        (vpb::RESET, 1),
        (vpb::LOOPING, 1),
        (vpb::BASE_ADDRESS + 1, 0x200),
        (vpb::LOOP_START_POSITION + 1, 0x30),
        (vpb::LOOP_ADDRESS + 1, 0x10),
    ]);
    let mut out = [0i16; 0x50];
    r.download_pcm(mem, &mut out, &mut vpb, 0x50, 2);
    let expected: Vec<i16> = (0..0x30).chain(0x10..0x30).collect();
    assert_eq!(out.to_vec(), expected);
    assert!(!vpb.flag(vpb::DONE));

    vpb.w[vpb::RESET] = 0;
    r.download_pcm(mem, &mut out, &mut vpb, 0x30, 2);
    let expected: Vec<i16> = (0x10..0x30).chain(0x10..0x20).collect();
    assert_eq!(&out[..0x30], &expected[..]);
}

#[test]
fn a_sound_without_loop_ends_in_silence_and_is_done() {
    let (mem, r) = setup();
    put_pcm16(mem, 0, &[0x1234; 0x20]);
    let mut vpb = voice(&[(vpb::SOURCE, source::PCM16), (vpb::RESET, 1), (vpb::LOOP_START_POSITION + 1, 0x20)]);
    let mut out = [7i16; 0x50];
    r.download_pcm(mem, &mut out, &mut vpb, 0x50, 2);
    assert!(out[..0x20].iter().all(|&s| s == 0x1234));
    assert!(out[0x20..].iter().all(|&s| s == 0));
    assert!(vpb.flag(vpb::DONE));
}

#[test]
fn pcm8_is_scaled_to_sixteen_bits() {
    let (mem, r) = setup();
    mem.write_bytes(ARAM + 0x40, &[0x01, 0xFF, 0x7F, 0x80]);
    let mut vpb = voice(&[(vpb::SOURCE, source::PCM8), (vpb::RESET, 1), (vpb::BASE_ADDRESS + 1, 0x40), (vpb::LOOP_START_POSITION + 1, 4)]);
    let mut out = [0i16; 4];
    r.download_pcm(mem, &mut out, &mut vpb, 4, 1);
    assert_eq!(out, [0x0100, -0x0100, 0x7F00, -0x8000]);
}

/// AFC four-bit blocks with exponent 0 and no prediction: sample = nibble.
fn afc_blocks(values: &[[i8; 16]]) -> Vec<u8> {
    let mut out = Vec::new();
    for block in values {
        out.push(0x00);
        for pair in block.chunks(2) {
            out.push(((pair[0] as u8 & 0xF) << 4) | (pair[1] as u8 & 0xF));
        }
    }
    out
}

fn ramp_block(start: i8) -> [i8; 16] {
    std::array::from_fn(|i| ((start as i32 + i as i32) % 15 - 7) as i8)
}

#[test]
fn afc_frames_of_any_size_reassemble_the_stream() {
    let (mem, r) = setup();
    let blocks: Vec<[i8; 16]> = (0..16).map(|b| ramp_block(b as i8)).collect();
    mem.write_bytes(ARAM, &afc_blocks(&blocks));
    let stream: Vec<i16> = blocks.iter().flatten().map(|&v| v as i16).collect();
    let mut vpb = voice(&[(vpb::SOURCE, source::AFC_HQ), (vpb::RESET, 1), (vpb::LOOP_START_POSITION + 1, 0x100)]);
    let mut got = Vec::new();
    for (i, count) in [0x50u16, 0x48, 10, 0x33, 7].into_iter().enumerate() {
        if i == 1 {
            vpb.w[vpb::RESET] = 0;
        }
        let mut out = [0i16; 0x60];
        r.download_afc(mem, &mut out, &mut vpb, count);
        got.extend_from_slice(&out[..count as usize]);
    }
    assert_eq!(got, stream[..got.len()]);
}

#[test]
fn afc_loops_back_to_the_loop_block() {
    let (mem, r) = setup();
    let blocks = [ramp_block(0), ramp_block(3), ramp_block(6)];
    mem.write_bytes(ARAM, &afc_blocks(&blocks));
    let mut vpb = voice(&[
        (vpb::SOURCE, source::AFC_HQ),
        (vpb::RESET, 1),
        (vpb::LOOPING, 1),
        (vpb::LOOP_START_POSITION + 1, 48),
        (vpb::LOOP_ADDRESS + 1, 16),
    ]);
    let mut out = [0i16; 0x60];
    r.download_afc(mem, &mut out, &mut vpb, 0x50);
    let expected: Vec<i16> = [0, 1, 2, 1, 2].iter().flat_map(|&b| blocks[b]).map(|v| v as i16).collect();
    assert_eq!(&out[..0x50], &expected[..]);
    assert!(!vpb.flag(vpb::DONE));
}

#[test]
fn afc_without_loop_ends_mid_block() {
    let (mem, r) = setup();
    let blocks = [ramp_block(1), ramp_block(2), ramp_block(3)];
    mem.write_bytes(ARAM, &afc_blocks(&blocks));
    let mut vpb = voice(&[(vpb::SOURCE, source::AFC_HQ), (vpb::RESET, 1), (vpb::LOOP_START_POSITION + 1, 40)]);
    let mut out = [0i16; 0x60];
    r.download_afc(mem, &mut out, &mut vpb, 0x50);
    let stream: Vec<i16> = blocks.iter().flatten().map(|&v| v as i16).collect();
    assert_eq!(&out[..40], &stream[..40]);
    assert!(out[40..0x50].iter().all(|&s| s == 0));
    assert!(vpb.flag(vpb::DONE));
}

#[test]
fn main_memory_samples_switch_to_the_loop_address() {
    let mem = Mem::new();
    let first: Vec<u16> = (0..0x30).map(|i| 0x100 + i).collect();
    let loop_part: Vec<u16> = (0..0x40).map(|i| 0x200 + i).collect();
    write_words(mem, MRAM_SAMPLES, &first);
    write_words(mem, MRAM_LOOP, &loop_part);
    let mut vpb = voice(&[(vpb::SOURCE, source::PCM16_MRAM), (vpb::LOOP_START_POSITION, 0x30)]);
    vpb.set32(vpb::BASE_ADDRESS, MRAM_SAMPLES);
    vpb.set32(vpb::LOOP_ADDRESS, MRAM_LOOP);
    vpb.set32(vpb::REMAINING_LENGTH, 0x1000);
    let mut out = [0i16; 0x50];
    download_from_mram(mem, &mut out, &mut vpb, 0x50);
    let expected: Vec<i16> = (0x100..0x130).chain(0x200..0x220).collect();
    assert_eq!(out.to_vec(), expected);
    assert_eq!(vpb.get32(vpb::BASE_ADDRESS), MRAM_LOOP);
    assert_eq!(vpb.w[vpb::CURRENT_POSITION], 0x20);
    assert_eq!(vpb.get32(vpb::REMAINING_LENGTH), 0x1000 - 0x50);

    // Running out of length holds the last sample and ends the voice.
    vpb.set32(vpb::REMAINING_LENGTH, 4);
    vpb.w[vpb::LOOP_START_POSITION] = 0x40;
    download_from_mram(mem, &mut out, &mut vpb, 0x10);
    assert_eq!(&out[..6], &[0x220, 0x221, 0x222, 0x223, 0x223, 0x223]);
    assert!(vpb.flag(vpb::DONE));
}

#[test]
fn resampling_steps_through_the_raw_samples() {
    let (mem, r) = setup();
    // Ratio 2.0 reads 0xA0 raw samples per frame; ratio 0.5 reads 0x28.
    for (ratio, needed) in [(0x2000u16, 0xA0u16), (0x0800, 0x28), (0x1000, 0x50)] {
        let vpb = voice(&[(vpb::RESAMPLING_RATIO, ratio)]);
        assert_eq!(needed_raw_samples(&vpb), needed);
    }
    // A 2:1 ratio on a ramp takes every other sample (after the history).
    let mut vpb = voice(&[(vpb::RESAMPLING_RATIO, 0x2000)]);
    let src: Vec<i16> = (0..4 + 0xA0).map(|i| i as i16 * 16).collect();
    let mut out = [0i16; FRAME];
    r.resample(&mut vpb, &src, &mut out);
    for (j, &s) in out.iter().enumerate() {
        let expected = ((2 * 0x7FFF * src[2 * j] as i64) >> 16) as i16;
        assert_eq!(s, expected);
    }
    // Above 4:1 samples are picked without filtering, after stepping.
    let mut vpb = voice(&[(vpb::RESAMPLING_RATIO, 0x4000)]);
    let src: Vec<i16> = (0..4 + 0x140).map(|i| i as i16).collect();
    r.resample(&mut vpb, &src, &mut out);
    assert_eq!(&out[..3], &[4, 8, 12]);
    assert_eq!(vpb.w[vpb::POSITION_FRACTION], 0);
    let _ = mem;
}

#[test]
fn volume_ramps_from_current_to_target_over_the_frame() {
    let (mem, mut r) = setup();
    put_pcm16(mem, 0, &[0x4000; 0x100]);
    put_voice(
        mem,
        0,
        &voice(&[
            (vpb::SOURCE, source::PCM16),
            (vpb::RESET, 1),
            (vpb::LOOP_START_POSITION + 1, 0x100),
            (vpb::RESAMPLE_HISTORY, 0x4000),
            (vpb::RESAMPLE_HISTORY + 1, 0x4000),
            (vpb::RESAMPLE_HISTORY + 2, 0x4000),
            (vpb::RESAMPLE_HISTORY + 3, 0x4000),
            (Vpb::channel(0, 0), FRONT_LEFT),
            (Vpb::channel(0, 1), 0x4000),
            (Vpb::channel(0, 2), 0),
        ]),
    );
    render_frame(mem, &mut r, &[0]);
    let left = read_samples(mem, OUT_LEFT, FRAME);
    assert_eq!(left[0], 0);
    assert!(left.windows(2).all(|w| w[1] >= w[0]), "{left:?}");
    assert!(left[FRAME - 1] > 4000 && left[FRAME - 1] <= 4096, "{}", left[FRAME - 1]);
    // 0x50 steps of 0x4000/0x50 (truncated) land just under the target.
    assert_eq!(get_voice(mem, 0).w[Vpb::channel(0, 2)], 0x3FFF);
}

#[test]
fn an_end_request_fades_the_voice_out_then_marks_it_done() {
    let (mem, mut r) = setup();
    put_pcm16(mem, 0, &[0x4000; 0x400]);
    put_voice(
        mem,
        0,
        &voice(&[
            (vpb::SOURCE, source::PCM16),
            (vpb::RESET, 1),
            (vpb::LOOP_START_POSITION + 1, 0x400),
            (vpb::END_REQUESTED, 1),
            (Vpb::channel(0, 0), FRONT_LEFT),
            (Vpb::channel(0, 1), 0x7FFF),
            (Vpb::channel(0, 2), 0x40),
        ]),
    );
    let mut frames = 0;
    while !get_voice(mem, 0).flag(vpb::DONE) {
        render_frame(mem, &mut r, &[0]);
        frames += 1;
        assert!(frames < 20, "the voice never ended");
    }
    // 0x40 halves to zero in seven frames.
    assert_eq!(frames, 7);
}

#[test]
fn a_disabled_or_finished_voice_is_left_alone() {
    let (mem, mut r) = setup();
    let mut vpb = voice(&[(vpb::SOURCE, 0x77), (vpb::DONE, 1)]);
    put_voice(mem, 0, &vpb);
    vpb.w[vpb::DONE] = 0;
    vpb.w[vpb::ENABLED] = 0;
    put_voice(mem, 1, &vpb);
    render_frame(mem, &mut r, &[0, 1]);
    assert!(r.notices.is_empty(), "neither voice was read past its flags");
}

#[test]
fn surround_position_picks_the_quadrant() {
    let (mem, mut r) = setup();
    put_pcm16(mem, 0, &[0x4000; 0x100]);
    put_voice(
        mem,
        0,
        &voice(&[
            (vpb::SOURCE, source::PCM16),
            (vpb::RESET, 1),
            (vpb::LOOP_START_POSITION + 1, 0x100),
            (vpb::USE_DOLBY_VOLUME, 1),
            // Fully left and front.
            (vpb::DOLBY_POSITION, 0x7F7F),
            (vpb::DOLBY_VOLUME_CURRENT, 0x7FFF),
            (vpb::DOLBY_VOLUME_TARGET, 0x7FFF),
        ]),
    );
    render_frame(mem, &mut r, &[0]);
    let left = read_samples(mem, OUT_LEFT, FRAME);
    let right = read_samples(mem, OUT_RIGHT, FRAME);
    // Quadrant volume (0x7FFF * 0x7FFF >> 15) * 0x7FFF >> 15 = 0x7FFD, then 16383 * 0x7FFD >> 16.
    assert_eq!(left[10], ((16383i64 * 0x7FFD) >> 16) as i16);
    assert!(right.iter().all(|&s| s == 0));
}

#[test]
fn unknown_sources_are_silent_and_reported() {
    let (mem, mut r) = setup();
    put_voice(mem, 0, &voice(&[(vpb::SOURCE, 0x77), (Vpb::channel(0, 0), FRONT_LEFT), (Vpb::channel(0, 2), 0x7FFF)]));
    render_frame(mem, &mut r, &[0]);
    assert_eq!(r.notices, vec![Notice::UnknownSource(0x77)]);
    assert!(read_samples(mem, OUT_LEFT, FRAME).iter().all(|&s| s == 0));
}

#[test]
fn reverb_returns_the_delay_line_and_writes_the_frame_back() {
    let (mem, mut r) = setup();
    r.set_reverb_pb_base(REVERB_PBS);
    // Block 0: on, no filter, two delay blocks, mixed to front left at full volume.
    let mut pb = [0u16; 16];
    pb[0] = 4;
    pb[1] = 2;
    pb[2] = (DELAY_LINE >> 16) as u16;
    pb[3] = DELAY_LINE as u16;
    pb[4] = FRONT_LEFT;
    pb[5] = 0x7FFF;
    write_words(mem, REVERB_PBS, &pb);
    write_words(mem, REVERB_PBS + 0x20, &[0; 16 * 3]);
    write_words(mem, DELAY_LINE, &[0x2000; 0x50]);
    render_frame(mem, &mut r, &[]);

    // The return is eight samples late (the filter's history) and mixed at 0x7FFF.
    let left = read_samples(mem, OUT_LEFT, FRAME);
    assert_eq!(&left[..8], &[0; 8]);
    assert!(left[8..].iter().all(|&s| s == ((0x2000 * 0x7FFF) >> 15) as i16), "{left:?}");
    // The reverb buffer (the delayed signal plus this frame's sends) goes back to block 0, and
    // the next frame reads block 1.
    let written = read_samples(mem, DELAY_LINE, FRAME);
    assert_eq!(&written[..8], &[0; 8]);
    assert!(written[8..].iter().all(|&s| s == 0x2000));
    assert_eq!(r.reverb_frames[0], 1);
}

#[test]
fn mixing_saturates_instead_of_wrapping() {
    let mut dst = [0x7000i16; FRAME];
    let src = [0x7FFFi16; FRAME];
    add_with_ramp(&mut dst, &src, 0x7FFF << 16, 0);
    assert!(dst.iter().all(|&s| s == 0x7FFF));
    let mut dst = [-0x7000i16; FRAME];
    add_with_volume(&mut dst, &[-0x7FFF; FRAME], 0x7FFF);
    assert!(dst.iter().all(|&s| s == -0x8000));
}

/// Two frames of a voice that sends into reverb block 0, whose delay line already holds sound; the second frame's left output.
fn reverb_scene(effects: bool, send: bool) -> Vec<i16> {
    let (mem, mut r) = setup();
    r.set_effects(effects);
    r.set_reverb_pb_base(REVERB_PBS);
    let mut pb = [0u16; 16];
    pb[0] = 4;
    pb[1] = 1;
    pb[2] = (DELAY_LINE >> 16) as u16;
    pb[3] = DELAY_LINE as u16;
    pb[4] = FRONT_LEFT;
    pb[5] = 0x7FFF;
    write_words(mem, REVERB_PBS, &pb);
    write_words(mem, REVERB_PBS + 0x20, &[0; 16 * 3]);
    write_words(mem, DELAY_LINE, &[0x2000; 0x50]);
    put_pcm16(mem, 0, &[0x4000; 0x100]);
    let mut fields = vec![(vpb::SOURCE, source::PCM16), (vpb::RESET, 1), (vpb::LOOP_START_POSITION + 1, 0x100)];
    fields.extend([(Vpb::channel(0, 0), FRONT_LEFT), (Vpb::channel(0, 1), 0x7FFF), (Vpb::channel(0, 2), 0x7FFF)]);
    if send {
        fields.extend([(Vpb::channel(1, 0), 0x0DC0), (Vpb::channel(1, 1), 0x7FFF), (Vpb::channel(1, 2), 0x7FFF)]);
    }
    put_voice(mem, 0, &voice(&fields));
    render_frame(mem, &mut r, &[0]);
    render_frame(mem, &mut r, &[0]);
    read_samples(mem, OUT_LEFT + 0xA0, FRAME)
}

#[test]
fn with_effects_off_a_reverb_send_changes_nothing_heard() {
    assert_eq!(reverb_scene(false, true), reverb_scene(false, false));
    assert_ne!(reverb_scene(true, true), reverb_scene(true, false));
}
