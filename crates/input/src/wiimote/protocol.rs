//! The Wii Remote's reports: what is sent to it and what it sends, as bytes and as values.
//!
//! Every report here starts with its number, as a HID handle gives and takes it (the `a1`/`a2`
//! byte of the Bluetooth link is not part of it). The layouts are WiiBrew's ("Wiimote",
//! "Wiimote/Extension Controllers/Nunchuck"), checked against Dolphin's `WiimoteReport.h` and
//! `DataReport.cpp` and Linux's `hid-wiimote-modules.c`. Nothing here touches a device: it is
//! all tested without one.

use crate::button;

/// Nintendo, and its two Wii Remotes: the first (RVL-CNT-01) and the later one, also the Wii
/// Remote Plus (RVL-CNT-01-TR).
pub const VENDOR: u16 = 0x057E;
pub const PRODUCTS: [u16; 2] = [0x0306, 0x0330];

/// The longest report either way, with its number.
pub const REPORT_SIZE: usize = 22;

/// The reports sent to the remote. Bit 0 of the byte after the number is the motor in every one
/// of them, so each takes whether it is to run.
pub mod out {
    pub const RUMBLE: u8 = 0x10;
    pub const LEDS: u8 = 0x11;
    pub const MODE: u8 = 0x12;
    pub const CAMERA: u8 = 0x13;
    pub const STATUS: u8 = 0x15;
    pub const WRITE: u8 = 0x16;
    pub const READ: u8 = 0x17;
    pub const CAMERA_2: u8 = 0x1A;
}

/// The reports it sends.
pub mod input {
    pub const STATUS: u8 = 0x20;
    pub const READ: u8 = 0x21;
    pub const ACK: u8 = 0x22;
    /// Buttons, the accelerometer, ten bytes of the camera's dots and six of the extension: all
    /// the game uses, in one report.
    pub const ALL: u8 = 0x37;
}

/// Where things are in the remote's memory. Registers (the camera, the extension) are another
/// space than its own memory.
pub const CALIBRATION: u32 = 0x0016;
pub const CALIBRATION_SIZE: u16 = 10;
pub const EXTENSION_START: u32 = 0xA400F0;
pub const EXTENSION_START_2: u32 = 0xA400FB;
pub const EXTENSION_KIND: u32 = 0xA400FA;
pub const EXTENSION_CALIBRATION: u32 = 0xA40020;
pub const CAMERA_STATE: u32 = 0xB00030;
pub const CAMERA_SENSITIVITY: u32 = 0xB00000;
pub const CAMERA_SENSITIVITY_2: u32 = 0xB0001A;
pub const CAMERA_FORMAT: u32 = 0xB00033;
/// The camera's sensitivity as the console sets it at its middle setting (WiiBrew's "level 3").
pub const SENSITIVITY: [u8; 9] = [0x02, 0x00, 0x00, 0x71, 0x01, 0x00, 0xAA, 0x00, 0x64];
pub const SENSITIVITY_2: [u8; 2] = [0x63, 0x03];
/// Two dots in five bytes, the format report 0x37 carries.
pub const FORMAT_BASIC: u8 = 1;
/// What a Nunchuk says it is, in the last four of its six bytes.
pub const NUNCHUK: [u8; 4] = [0xA4, 0x20, 0x00, 0x00];

pub fn rumble(on: bool) -> [u8; 2] {
    [out::RUMBLE, on as u8]
}

/// The light of player `player` (0 to 3) on, the others off.
pub fn leds(player: usize, motor: bool) -> [u8; 2] {
    [out::LEDS, (0x10 << player.min(3)) | motor as u8]
}

pub fn status_request(motor: bool) -> [u8; 2] {
    [out::STATUS, motor as u8]
}

/// Asks for report `report` at every turn, whether anything changed or not.
pub fn mode(report: u8, motor: bool) -> [u8; 3] {
    [out::MODE, 0x04 | motor as u8, report]
}

/// One of the camera's two switches (`out::CAMERA`, `out::CAMERA_2`): both are needed.
pub fn camera(which: u8, on: bool, motor: bool) -> [u8; 2] {
    [which, ((on as u8) << 2) | motor as u8]
}

/// Writes up to 16 bytes to a register.
pub fn write_register(address: u32, data: &[u8], motor: bool) -> [u8; REPORT_SIZE] {
    let mut report = [0u8; REPORT_SIZE];
    let length = data.len().min(16);
    report[0] = out::WRITE;
    report[1] = 0x04 | motor as u8;
    report[2..5].copy_from_slice(&address.to_be_bytes()[1..]);
    report[5] = length as u8;
    report[6..6 + length].copy_from_slice(&data[..length]);
    report
}

/// Asks for `size` bytes of the remote's own memory, or of a register.
pub fn read(register: bool, address: u32, size: u16, motor: bool) -> [u8; 7] {
    let a = address.to_be_bytes();
    let s = size.to_be_bytes();
    [out::READ, ((register as u8) << 2) | motor as u8, a[1], a[2], a[3], s[0], s[1]]
}

/// What the remote says of itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub battery_low: bool,
    pub extension: bool,
    /// 0 to about 200 for a full pair of cells.
    pub battery: u8,
}

/// One dot the camera sees, across (0 to 1023) and up (0 to 767).
pub type Dot = [f32; 2];

/// A report of buttons, movement, dots and the extension's bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Data {
    /// The remote's own buttons, as [`crate::button`] has them.
    pub buttons: u32,
    /// The accelerometer, ten bits an axis as the remote counts them: across, along, through.
    pub accel: [u16; 3],
    pub dots: [Option<Dot>; 4],
    pub extension: [u8; 6],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Status(Status),
    /// Bytes read: where they start (the low 16 bits) and the bytes, or the error.
    Read { address: u16, data: Result<Vec<u8>, u8> },
    /// What became of report `report`: 0 is done.
    Ack { report: u8, error: u8 },
    Data(Data),
}

/// The remote's buttons in its two bytes, as [`crate::button`] has them.
fn buttons(first: u8, second: u8) -> u32 {
    let mut held = 0;
    for (byte, bit, button) in [
        (first, 0x01, button::LEFT),
        (first, 0x02, button::RIGHT),
        (first, 0x04, button::DOWN),
        (first, 0x08, button::UP),
        (first, 0x10, button::PLUS),
        (second, 0x01, button::TWO),
        (second, 0x02, button::ONE),
        (second, 0x04, button::B),
        (second, 0x08, button::A),
        (second, 0x10, button::MINUS),
        (second, 0x80, button::HOME),
    ] {
        if byte & bit != 0 {
            held |= button;
        }
    }
    held
}

/// Two dots from five bytes: each ten bits across and up, the high bits together in the third
/// byte. A dot that is not there is all ones.
fn dots(bytes: &[u8]) -> [Option<Dot>; 2] {
    let high = bytes[2] as u16;
    let first = (bytes[0] as u16 | (high >> 4 & 3) << 8, bytes[1] as u16 | (high >> 6 & 3) << 8);
    let second = (bytes[3] as u16 | (high & 3) << 8, bytes[4] as u16 | (high >> 2 & 3) << 8);
    [first, second].map(|(x, y)| (y < 768).then_some([x as f32, y as f32]))
}

/// A report as the remote sent it, its number first. `None` for one that is not known or is
/// cut short.
pub fn parse(report: &[u8]) -> Option<Report> {
    let (&number, rest) = report.split_first()?;
    match number {
        input::STATUS if rest.len() >= 6 => Some(Report::Status(Status { battery_low: rest[2] & 0x01 != 0, extension: rest[2] & 0x02 != 0, battery: rest[5] })),
        input::READ if rest.len() >= 21 => {
            let (size, error) = ((rest[2] >> 4) as usize + 1, rest[2] & 0x0F);
            let address = u16::from_be_bytes([rest[3], rest[4]]);
            Some(Report::Read { address, data: if error == 0 { Ok(rest[5..5 + size].to_vec()) } else { Err(error) } })
        }
        input::ACK if rest.len() >= 4 => Some(Report::Ack { report: rest[2], error: rest[3] }),
        input::ALL if rest.len() >= 21 => {
            // Ten bits across; nine along and through, their lowest bit left at zero.
            let accel = [
                (rest[2] as u16) << 2 | (rest[0] >> 5 & 3) as u16,
                (rest[3] as u16) << 2 | (rest[1] >> 5 & 1) as u16 * 2,
                (rest[4] as u16) << 2 | (rest[1] >> 6 & 1) as u16 * 2,
            ];
            let (near, far) = (dots(&rest[5..10]), dots(&rest[10..15]));
            let mut extension = [0u8; 6];
            extension.copy_from_slice(&rest[15..21]);
            Some(Report::Data(Data { buttons: buttons(rest[0], rest[1]), accel, dots: [near[0], near[1], far[0], far[1]], extension }))
        }
        _ => None,
    }
}

/// The most the game's library lets an axis of the remote's acceleration say, and of the
/// Nunchuk's, in pulls: what is felt beyond is cut off there (its `read_kpad_acc`).
pub const MOST_PULLS: f32 = 3.4;
pub const MOST_NUNCHUK_PULLS: f32 = 2.1;

/// An accelerometer's counts at rest and under the Earth's pull, for each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub zero: [f32; 3],
    pub pull: [f32; 3],
}

impl Scale {
    /// What a remote reads where its own numbers cannot be had.
    pub const REMOTE: Scale = Scale { zero: [512.0; 3], pull: [616.0; 3] };
    pub const NUNCHUK: Scale = Scale { zero: [512.0; 3], pull: [716.0; 3] };

    /// From eight bytes of a calibration block: three high bytes and one of low bits (across in
    /// bits 5 and 4, along in 3 and 2, through in 1 and 0), for rest and then for the pull.
    /// `None` for numbers no accelerometer has (a block that was never written).
    pub fn from_block(block: &[u8]) -> Option<Scale> {
        if block.len() < 8 {
            return None;
        }
        let point = |at: usize| {
            let low = block[at + 3];
            [(block[at] as u16) << 2 | (low >> 4 & 3) as u16, (block[at + 1] as u16) << 2 | (low >> 2 & 3) as u16, (block[at + 2] as u16) << 2 | (low & 3) as u16].map(f32::from)
        };
        let (zero, pull) = (point(0), point(4));
        // The pull is some tens to a few hundred counts over rest on every axis.
        (0..3).all(|axis| (40.0..400.0).contains(&(pull[axis] - zero[axis])) && (300.0..724.0).contains(&zero[axis])).then_some(Scale { zero, pull })
    }

    /// Counts as multiples of the Earth's pull, on the accelerometer's own axes.
    pub fn pulls(&self, counts: [u16; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| (counts[axis] as f32 - self.zero[axis]) / (self.pull[axis] - self.zero[axis]))
    }
}

/// The remote's own calibration, from the ten bytes at [`CALIBRATION`]: eight bytes of numbers,
/// then one of other things and a sum. (The numbers are taken when they are an accelerometer's;
/// the sum is not asked for, so a remote whose sum is made another way keeps its numbers.)
pub fn remote_scale(block: &[u8]) -> Option<Scale> {
    Scale::from_block(block.get(..CALIBRATION_SIZE as usize)?)
}

/// An acceleration on the remote's (or the Nunchuk's) own axes, as the game's library gives it.
/// The remote's own axes are to its left, towards its plug end and up through its buttons, and
/// it reads the push that holds it up: lying flat, one pull up through itself, which the
/// library gives as (0, -1, 0); standing on its plug end, pointing at the ceiling, one pull
/// against its length, (0, 0, -1); rolled on to its right side, one pull to its left, (-1, 0, 0).
/// (The game's own reader of the vector turns it back: see `crate::tilt`, whose numbers for a
/// remote tilted each way are the game's.)
pub fn as_the_game_has_it(pulls: [f32; 3]) -> [f32; 3] {
    [-pulls[0], -pulls[2], pulls[1]]
}

/// An acceleration with no axis saying more than `most` either way.
pub fn at_most(acc: [f32; 3], most: f32) -> [f32; 3] {
    acc.map(|pulls| pulls.clamp(-most, most))
}

/// How a Nunchuk's stick reads at its ends and at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StickRange {
    pub most: [f32; 2],
    pub least: [f32; 2],
    pub centre: [f32; 2],
}

impl StickRange {
    pub const USUAL: StickRange = StickRange { most: [224.0; 2], least: [32.0; 2], centre: [128.0; 2] };

    /// From the six bytes after the accelerometer's eight in the Nunchuk's calibration block.
    pub fn from_block(block: &[u8]) -> Option<StickRange> {
        let b = block.get(8..14)?;
        let range = StickRange { most: [b[0] as f32, b[3] as f32], least: [b[1] as f32, b[4] as f32], centre: [b[2] as f32, b[5] as f32] };
        (0..2).all(|axis| range.most[axis] - range.centre[axis] > 30.0 && range.centre[axis] - range.least[axis] > 30.0).then_some(range)
    }
}

/// The part of the stick's travel around its rest that counts as rest.
const STICK_REST: f32 = 0.12;

/// What a Nunchuk's six bytes say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nunchuk {
    /// Right and up, inside the unit circle.
    pub stick: [f32; 2],
    pub accel: [u16; 3],
    /// C and Z, as [`crate::button`] has them.
    pub buttons: u32,
}

pub fn nunchuk(bytes: &[u8; 6], range: &StickRange) -> Nunchuk {
    let low = bytes[5] as u16;
    let accel = [(bytes[2] as u16) << 2 | (low >> 2 & 3), (bytes[3] as u16) << 2 | (low >> 4 & 3), (bytes[4] as u16) << 2 | (low >> 6 & 3)];
    // The two buttons read 0 while held.
    let buttons = if low & 1 == 0 { button::Z } else { 0 } | if low & 2 == 0 { button::C } else { 0 };
    let mut stick: [f32; 2] = std::array::from_fn(|axis| {
        let from_rest = bytes[axis] as f32 - range.centre[axis];
        let travel = if from_rest >= 0.0 { range.most[axis] - range.centre[axis] } else { range.centre[axis] - range.least[axis] };
        from_rest / travel
    });
    let length = (stick[0] * stick[0] + stick[1] * stick[1]).sqrt();
    if length <= STICK_REST {
        stick = [0.0, 0.0];
    } else {
        // From the edge of rest to the stick's end is none to all, and no further.
        let wanted = ((length - STICK_REST) / (1.0 - STICK_REST)).min(1.0);
        stick = [stick[0] / length * wanted, stick[1] / length * wanted];
    }
    Nunchuk { stick, accel, buttons }
}

/// The camera's picture: 1024 across and 768 up, its middle, and how many of its points one
/// radian is (it sees about 41 degrees across).
const CAMERA_MIDDLE: [f32; 2] = [511.5, 383.5];
const CAMERA_POINTS_A_RADIAN: f32 = 1370.0;
/// How far apart the sensor bar's two groups of lights are, in metres.
const BAR_SPAN: f32 = 0.20;
/// How many of the camera's points take the pointer from the picture's middle to its upper or
/// lower edge at the middle sensitivity: a turn of the wrist of under seven degrees, which keeps
/// the bar in the camera's sight while the remote points at the edge furthest from it. Across,
/// the same turn moves the pointer as far on the screen (so the picture's shape is asked for), up
/// to the widest picture whose side edges the camera can still follow the bar to.
const HALF_HEIGHT: f32 = 160.0;
const WIDEST: f32 = 2.4;
/// How far up or down the bar is from the picture's middle, in half pictures.
const BAR_OFFSET: f32 = 1.0;
/// How many of the camera's points up or down from its middle the bar's lights are surely seen
/// (its picture is 768 high).
const SEEN_UP_OR_DOWN: f32 = 360.0;

/// Where the sensor bar is: over the screen or under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Above,
    Below,
}

/// Where the remote points, as the game's library says it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aim {
    /// Right and down, -1 to 1 across the picture (and past it, off the screen).
    pub pos: [f32; 2],
    /// The bar's direction as the remote sees it: (1, 0) held level.
    pub horizon: [f32; 2],
    /// Metres from the bar.
    pub dist: f32,
}

/// Follows the sensor bar's two lights from one report to the next.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pointer {
    /// The two lights at the last report, left then right as the screen has them (one of them
    /// where it is taken to be, when the other alone was seen).
    pair: Option<([f32; 2], [f32; 2])>,
    /// Reports since both were seen.
    since_pair: u32,
    /// The pointer as last given, for smoothing.
    shown: Option<[f32; 2]>,
}

/// How many reports one light alone stands for two (a tenth of a second): past that the pointer
/// is off the screen, as with none.
const ONE_LIGHT_REPORTS: u32 = 10;

impl Pointer {
    /// The aim from the dots of one report. `roll` is how far the remote is rolled, in radians,
    /// from its accelerometer (none while it is being swung), which tells the two lights apart
    /// when the remote is held on its side or upside down. `shape` is the picture's width over
    /// its height.
    pub fn aim(&mut self, dots: &[Option<Dot>; 4], roll: Option<f32>, bar: Bar, sensitivity: f32, shape: f32) -> Option<Aim> {
        let seen: Vec<Dot> = dots.iter().flatten().copied().collect();
        let pair = match seen.len() {
            0 => None,
            1 => self.pair.filter(|_| self.since_pair < ONE_LIGHT_REPORTS).map(|(left, right)| {
                // The one light is whichever of the two it is nearer to; the other is where it
                // was from it.
                let near = |p: [f32; 2]| (p[0] - seen[0][0]).hypot(p[1] - seen[0][1]);
                let span = [right[0] - left[0], right[1] - left[1]];
                if near(left) <= near(right) { (seen[0], [seen[0][0] + span[0], seen[0][1] + span[1]]) } else { ([seen[0][0] - span[0], seen[0][1] - span[1]], seen[0]) }
            }),
            _ => {
                // The two furthest apart: the bar's two groups, whatever else glints between.
                let mut best = (seen[0], seen[1], -1.0f32);
                for (i, a) in seen.iter().enumerate() {
                    for b in &seen[i + 1..] {
                        let apart = (a[0] - b[0]).hypot(a[1] - b[1]);
                        if apart > best.2 {
                            best = (*a, *b, apart);
                        }
                    }
                }
                Some((best.0, best.1))
            }
        };
        if seen.len() >= 2 {
            self.since_pair = 0;
        } else {
            self.since_pair = self.since_pair.saturating_add(1);
        }
        let Some((a, b)) = pair else {
            self.shown = None;
            return None;
        };
        // Which is the left one: by the roll where it is known (a remote rolled to the right sees
        // the bar turned as far the other way, which in the camera's own count, up from its
        // lower edge, is the same angle), else as they were, else the one further left.
        let angle_of = |from: [f32; 2], to: [f32; 2]| (to[1] - from[1]).atan2(to[0] - from[0]);
        let turned = |angle: f32, other: f32| {
            let d = (angle - other).rem_euclid(std::f32::consts::TAU);
            d.min(std::f32::consts::TAU - d)
        };
        let expected = roll.or_else(|| self.pair.map(|(left, right)| angle_of(left, right)));
        let (left, right) = match expected {
            Some(expected) if turned(angle_of(b, a), expected) < turned(angle_of(a, b), expected) => (b, a),
            Some(_) => (a, b),
            None if b[0] < a[0] => (b, a),
            None => (a, b),
        };
        // (With one light in sight too: it is matched with where the two are by now. Matched with
        // where both were last seen, one that had moved half the way to the other's place since
        // was taken for the other, and the pointer jumped by the bar's whole width.)
        self.pair = Some((left, right));
        let angle = angle_of(left, right);
        let apart = (right[0] - left[0]).hypot(right[1] - left[1]).max(1.0);
        // The middle of the two from the picture's middle, turned so that the bar lies level.
        let middle = [(left[0] + right[0]) / 2.0 - CAMERA_MIDDLE[0], (left[1] + right[1]) / 2.0 - CAMERA_MIDDLE[1]];
        let (sin, cos) = (-angle).sin_cos();
        let level = [middle[0] * cos - middle[1] * sin, middle[0] * sin + middle[1] * cos];
        // The camera sees the bar go left as the remote turns right, and down as it turns up. At a
        // low sensitivity the turn from the bar to the picture's far edge would take the bar out
        // of the camera's sight: there the bar is taken to be nearer the picture's middle, as far
        // as it has to be, and the sides are no further than the camera follows the bar.
        let offset = BAR_OFFSET * (SEEN_UP_OR_DOWN / HALF_HEIGHT * sensitivity - 1.0).clamp(0.0, 1.0);
        let offset = match bar {
            Bar::Above => -offset,
            Bar::Below => offset,
        };
        let shape = if shape.is_finite() { shape.clamp(1.0, WIDEST) } else { 16.0 / 9.0 };
        let half_width = (HALF_HEIGHT * shape / sensitivity).min(HALF_HEIGHT * WIDEST);
        let target = [-level[0] / half_width, level[1] / HALF_HEIGHT * sensitivity + offset];
        // A hand is never still: the pointer follows fully when it moves far and by a part when
        // it moves little.
        let pos = match self.shown {
            Some(shown) => {
                let moved = (target[0] - shown[0]).hypot(target[1] - shown[1]);
                let part = (moved * 12.0).clamp(0.35, 1.0);
                [shown[0] + (target[0] - shown[0]) * part, shown[1] + (target[1] - shown[1]) * part]
            }
            None => target,
        };
        self.shown = Some(pos);
        // The horizon as the game's library gives it: (1, 0) held level, and for a remote rolled
        // to the right by an angle that angle's (cosine, sine). The library makes that vector
        // from the acceleration alone (`calc_acc_horizon`) and takes the camera's two lights
        // for the horizon only where the two agree: so the roll says it here too where it is
        // known, and the lights where it is not.
        let turn = roll.unwrap_or(angle);
        Some(Aim { pos, horizon: [turn.cos(), turn.sin()], dist: BAR_SPAN * CAMERA_POINTS_A_RADIAN / apart })
    }
}

/// How far the remote is rolled, from the Earth's pull on it (on its own axes): none while it
/// is not near enough to one pull, when it is being moved and the pull tells nothing.
pub fn roll(pulls: [f32; 3]) -> Option<f32> {
    let length = (pulls[0] * pulls[0] + pulls[1] * pulls[1] + pulls[2] * pulls[2]).sqrt();
    // Pointing straight up or down, the pull says nothing of the roll either.
    ((0.8..1.2).contains(&length) && pulls[0].hypot(pulls[2]) > 0.4).then(|| pulls[0].atan2(pulls[2]))
}

/// The battery's level as the game's library counts it, 0 (empty) to 4 (full).
pub fn battery_level(battery: u8) -> u8 {
    match battery {
        0..=24 => 0,
        25..=59 => 1,
        60..=99 => 2,
        100..=139 => 3,
        _ => 4,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A picture sixteen to nine.
    const WIDE: f32 = 16.0 / 9.0;

    /// A report 0x37 with these buttons, counts, dots and extension bytes, as the remote packs it.
    pub(crate) fn data_report(first: u8, second: u8, accel: [u16; 3], dots: [Option<(u16, u16)>; 4], extension: [u8; 6]) -> [u8; REPORT_SIZE] {
        let mut r = [0u8; REPORT_SIZE];
        r[0] = input::ALL;
        r[1] = first | ((accel[0] & 3) as u8) << 5;
        r[2] = second | ((accel[1] >> 1 & 1) as u8) << 5 | ((accel[2] >> 1 & 1) as u8) << 6;
        for axis in 0..3 {
            r[3 + axis] = (accel[axis] >> 2) as u8;
        }
        for pair in 0..2 {
            let (a, b) = (dots[pair * 2].unwrap_or((0x3FF, 0x3FF)), dots[pair * 2 + 1].unwrap_or((0x3FF, 0x3FF)));
            let at = 6 + pair * 5;
            r[at] = a.0 as u8;
            r[at + 1] = a.1 as u8;
            r[at + 2] = ((a.1 >> 8) as u8) << 6 | ((a.0 >> 8) as u8) << 4 | ((b.1 >> 8) as u8) << 2 | (b.0 >> 8) as u8;
            r[at + 3] = b.0 as u8;
            r[at + 4] = b.1 as u8;
        }
        r[16..22].copy_from_slice(&extension);
        r
    }

    #[test]
    fn what_is_sent_is_as_the_remote_takes_it() {
        assert_eq!(rumble(true), [0x10, 0x01]);
        assert_eq!(leds(0, false), [0x11, 0x10]);
        assert_eq!(leds(3, true), [0x11, 0x81]);
        assert_eq!(leds(9, false), [0x11, 0x80], "a player past the fourth has the fourth light");
        assert_eq!(status_request(false), [0x15, 0x00]);
        assert_eq!(mode(input::ALL, false), [0x12, 0x04, 0x37]);
        assert_eq!(camera(out::CAMERA, true, true), [0x13, 0x05]);
        assert_eq!(camera(out::CAMERA_2, false, false), [0x1A, 0x00]);
        // Dolphin's own first write to an extension: 16 04 A4 00 F0 01 55.
        let written = write_register(EXTENSION_START, &[0x55], false);
        assert_eq!(written[..7], [0x16, 0x04, 0xA4, 0x00, 0xF0, 0x01, 0x55]);
        assert!(written[7..].iter().all(|byte| *byte == 0) && written.len() == 22);
        assert_eq!(write_register(CAMERA_SENSITIVITY, &SENSITIVITY, true)[..15], [0x16, 0x05, 0xB0, 0x00, 0x00, 0x09, 0x02, 0x00, 0x00, 0x71, 0x01, 0x00, 0xAA, 0x00, 0x64]);
        assert_eq!(read(false, CALIBRATION, CALIBRATION_SIZE, false), [0x17, 0x00, 0x00, 0x00, 0x16, 0x00, 0x0A]);
        assert_eq!(read(true, EXTENSION_KIND, 6, true), [0x17, 0x05, 0xA4, 0x00, 0xFA, 0x00, 0x06]);
    }

    #[test]
    fn status_reads_acks_and_what_is_not_a_report() {
        assert_eq!(parse(&[0x20, 0, 0, 0x02 | 0x10, 0, 0, 0xC8]), Some(Report::Status(Status { battery_low: false, extension: true, battery: 0xC8 })));
        assert_eq!(parse(&[0x20, 0, 0, 0x01, 0, 0, 0x10]), Some(Report::Status(Status { battery_low: true, extension: false, battery: 0x10 })));
        // Ten bytes read at 0x0016: the size is one less, in the high half.
        let mut reply = [0u8; 22];
        reply[..6].copy_from_slice(&[0x21, 0, 0, 0x90, 0x00, 0x16]);
        reply[6..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(parse(&reply), Some(Report::Read { address: 0x16, data: Ok(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]) }));
        // Nothing is plugged in: error 7.
        reply[3] = 0xF7;
        assert_eq!(parse(&reply), Some(Report::Read { address: 0x16, data: Err(7) }));
        assert_eq!(parse(&[0x22, 0, 0, 0x16, 0x00]), Some(Report::Ack { report: 0x16, error: 0 }));
        assert_eq!(parse(&[0x22, 0, 0, 0x16, 0x07]), Some(Report::Ack { report: 0x16, error: 7 }));
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[0x37, 0, 0]), None, "cut short");
        assert_eq!(parse(&[0x99; 22]), None);
    }

    #[test]
    fn a_data_report_gives_buttons_counts_dots_and_the_extension() {
        // A and B, down, plus and Home; the unknown top bit of the first byte is not a button.
        let report = data_report(0x04 | 0x10 | 0x80, 0x08 | 0x04 | 0x80, [0x201, 0x1FE, 0x26A], [Some((1023, 767)), Some((0, 0)), None, Some((300, 500))], [1, 2, 3, 4, 5, 6]);
        let Some(Report::Data(data)) = parse(&report) else { panic!("not a data report") };
        assert_eq!(data.buttons, button::A | button::B | button::DOWN | button::PLUS | button::HOME);
        // Across has all ten bits; along and through lose their lowest.
        assert_eq!(data.accel, [0x201, 0x1FE, 0x26A]);
        assert_eq!(data.dots, [Some([1023.0, 767.0]), Some([0.0, 0.0]), None, Some([300.0, 500.0])]);
        assert_eq!(data.extension, [1, 2, 3, 4, 5, 6]);
        let odd = data_report(0, 0, [0x3FF, 0x3FF, 0x3FF], [None; 4], [0; 6]);
        let Some(Report::Data(data)) = parse(&odd) else { panic!("not a data report") };
        assert_eq!(data.accel, [0x3FF, 0x3FE, 0x3FE]);
        assert_eq!(data.dots, [None; 4]);
        // Each button alone.
        for (first, second, button) in [(1, 0, button::LEFT), (2, 0, button::RIGHT), (8, 0, button::UP), (0, 1, button::TWO), (0, 2, button::ONE), (0, 0x10, button::MINUS)] {
            let Some(Report::Data(data)) = parse(&data_report(first, second, [512; 3], [None; 4], [0; 6])) else { panic!() };
            assert_eq!(data.buttons, button, "{first:#x} {second:#x}");
        }
    }

    #[test]
    fn counts_become_pulls_by_the_remotes_own_numbers() {
        // Rest at 0x80 and a bit, the pull 0x9A and a bit, then a byte of other things and a sum.
        let block = [0x80, 0x81, 0x7F, 0b00_01_10_11, 0x9A, 0x9B, 0x99, 0b00_11_00_01, 0x40, 0x00];
        let scale = remote_scale(&block).expect("a good block");
        assert_eq!(scale.zero, [513.0, 518.0, 511.0]);
        assert_eq!(scale.pull, [619.0, 620.0, 613.0]);
        assert_eq!(scale.pulls([513, 518, 613]), [0.0, 0.0, 1.0]);
        // A block never written, one of noughts, and one too short: the usual numbers are used.
        assert_eq!(remote_scale(&[0xFF; 10]), None);
        assert_eq!(remote_scale(&[0; 10]), None);
        assert_eq!(Scale::from_block(&[0xFF; 8]), None);
        assert_eq!(remote_scale(&[0; 4]), None);
        // Lying flat, buttons up: one pull through the remote, which the game has as down.
        let flat = Scale::REMOTE.pulls([512, 512, 616]);
        assert_eq!(as_the_game_has_it(flat), [0.0, -1.0, 0.0]);
        // Pointing at the ceiling: one pull against its length.
        assert_eq!(as_the_game_has_it(Scale::REMOTE.pulls([512, 408, 512])), [0.0, 0.0, -1.0]);
        assert_eq!(roll(flat), Some(0.0));
        // On its right side: one pull to its left, a quarter turn to the right.
        assert!(roll([1.0, 0.0, 0.0]).is_some_and(|r| (r - std::f32::consts::FRAC_PI_2).abs() < 1e-6));
        assert_eq!(as_the_game_has_it([1.0, 0.0, 0.0]), [-1.0, 0.0, 0.0]);
        assert_eq!(roll([0.0, -1.0, 0.0]), None, "pointing up, the pull says nothing of the roll");
        assert_eq!(roll([0.0, 0.0, 2.5]), None, "being swung");
        // The library cuts off what is felt beyond what it lets an axis say.
        assert_eq!(at_most([4.0, -5.0, 1.0], MOST_PULLS), [3.4, -3.4, 1.0]);
        assert_eq!(at_most([-2.5, 0.5, 2.2], MOST_NUNCHUK_PULLS), [-2.1, 0.5, 2.1]);
    }

    #[test]
    fn a_nunchuk_gives_its_stick_its_two_buttons_and_its_counts() {
        let range = StickRange::USUAL;
        // At rest, neither button held (they read 1), the low bits of the three counts 1, 2, 3.
        let rest = nunchuk(&[128, 128, 0x80, 0x80, 0xB3, 0b11_10_01_11], &range);
        assert_eq!(rest.stick, [0.0, 0.0]);
        assert_eq!(rest.buttons, 0);
        assert_eq!(rest.accel, [0x201, 0x202, 0x2CF]);
        assert_eq!(as_the_game_has_it(Scale::NUNCHUK.pulls([512, 512, 716])), [0.0, -1.0, 0.0]);
        // Both held.
        assert_eq!(nunchuk(&[128, 128, 0, 0, 0, 0b00], &range).buttons, button::Z | button::C);
        assert_eq!(nunchuk(&[128, 128, 0, 0, 0, 0b10], &range).buttons, button::Z);
        assert_eq!(nunchuk(&[128, 128, 0, 0, 0, 0b01], &range).buttons, button::C);
        // All the way right, all the way down, and a corner that is no longer than one.
        assert_eq!(nunchuk(&[224, 128, 0, 0, 0, 3], &range).stick, [1.0, 0.0]);
        assert_eq!(nunchuk(&[128, 32, 0, 0, 0, 3], &range).stick, [0.0, -1.0]);
        let corner = nunchuk(&[224, 224, 0, 0, 0, 3], &range).stick;
        assert!((corner[0].hypot(corner[1]) - 1.0).abs() < 1e-5 && corner[0] > 0.7 && corner[1] > 0.7);
        // A stick that rests a little off its middle is at rest.
        assert_eq!(nunchuk(&[134, 123, 0, 0, 0, 3], &range).stick, [0.0, 0.0]);
        // The stick's own numbers, where the Nunchuk has good ones.
        let mut block = [0u8; 16];
        block[8..14].copy_from_slice(&[230, 30, 130, 220, 25, 125]);
        assert_eq!(StickRange::from_block(&block), Some(StickRange { most: [230.0, 220.0], least: [30.0, 25.0], centre: [130.0, 125.0] }));
        assert_eq!(StickRange::from_block(&[0xFF; 16]), None);
    }

    #[test]
    fn the_pointer_follows_the_bars_two_lights() {
        let both = |x: f32, y: f32| [Some([x - 70.0, y]), Some([x + 70.0, y]), None, None];
        // The bar in the middle of what the camera sees, under the screen: the pointer is at the
        // bottom edge's middle, the remote level, 1.96 m away.
        let mut pointer = Pointer::default();
        let aim = pointer.aim(&both(511.5, 383.5), Some(0.0), Bar::Below, 1.0, WIDE).unwrap();
        assert!(aim.pos[0].abs() < 1e-4 && (aim.pos[1] - 1.0).abs() < 1e-4, "{:?}", aim.pos);
        assert!((aim.horizon[0] - 1.0).abs() < 1e-5 && aim.horizon[1].abs() < 1e-5);
        assert!((aim.dist - 0.20 * 1370.0 / 140.0).abs() < 1e-4);
        // Over the screen, the same sight is the top edge's middle.
        assert!((Pointer::default().aim(&both(511.5, 383.5), Some(0.0), Bar::Above, 1.0, WIDE).unwrap().pos[1] + 1.0).abs() < 1e-4);
        // The remote turns right: the bar goes left in the camera, and the pointer right.
        let right = Pointer::default().aim(&both(311.5, 383.5), Some(0.0), Bar::Below, 1.0, WIDE).unwrap();
        assert!(right.pos[0] > 0.5, "{:?}", right.pos);
        // It tips up: the bar goes down in the camera (a smaller count up), and the pointer up.
        let up = Pointer::default().aim(&both(511.5, 183.5), Some(0.0), Bar::Below, 1.0, WIDE).unwrap();
        assert!(up.pos[1] < 0.0, "{:?}", up.pos);
        // More sensitivity, further for the same turn.
        let far = Pointer::default().aim(&both(311.5, 383.5), Some(0.0), Bar::Below, 2.0, WIDE).unwrap();
        assert!((far.pos[0] - right.pos[0] * 2.0).abs() < 1e-4);
        // The lights in the other order are the same sight.
        let swapped = [Some([381.5, 383.5]), Some([241.5, 383.5]), None, None];
        assert_eq!(Pointer::default().aim(&swapped, Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos, right.pos);
        // A glint between the two does not move the pointer.
        let glint = [Some([241.5, 383.5]), Some([300.0, 390.0]), Some([381.5, 383.5]), None];
        assert_eq!(Pointer::default().aim(&glint, Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos, right.pos);
        // No light: off the screen.
        assert_eq!(Pointer::default().aim(&[None; 4], Some(0.0), Bar::Below, 1.0, WIDE), None);
    }

    #[test]
    fn every_edge_can_be_pointed_at_whatever_the_sensitivity() {
        let both = |x: f32, y: f32| [Some([x - 70.0, y]), Some([x + 70.0, y]), None, None];
        for sensitivity in [0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.5, 2.0] {
            for bar in [Bar::Above, Bar::Below] {
                for shape in [4.0 / 3.0, WIDE, 2.4] {
                    // With every light inside what the camera sees, 0 to 1023 by 0 to 767.
                    let at = |x: f32, y: f32| Pointer::default().aim(&both(x, y), Some(0.0), bar, sensitivity, shape).unwrap().pos;
                    let what = format!("{sensitivity} {bar:?} {shape}");
                    assert!(at(511.5, 5.0)[1] <= -1.0 && at(511.5, 762.0)[1] >= 1.0, "{what}: up and down");
                    assert!(at(75.0, 383.5)[0] >= 1.0 && at(948.0, 383.5)[0] <= -1.0, "{what}: across");
                }
            }
        }
    }

    #[test]
    fn one_light_that_moves_far_stays_the_light_it_is() {
        // A metre from the bar, the lights 274 points apart: the remote is turned to the right, the
        // left light leaves the camera's sight, and the right one goes on over the left one's old place.
        let mut pointer = Pointer::default();
        let mut last = pointer.aim(&[Some([4.0, 383.5]), Some([278.0, 383.5]), None, None], Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos[0];
        for x in [240.0, 200.0, 160.0, 120.0, 80.0, 40.0] {
            let now = pointer.aim(&[Some([x, 383.5]), None, None, None], Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos[0];
            assert!(now > last, "{x}: {now} after {last}");
            last = now;
        }
    }

    #[test]
    fn one_light_stands_for_two_for_a_moment_and_a_rolled_remote_points_true() {
        let mut pointer = Pointer::default();
        let two = [Some([441.5, 383.5]), Some([581.5, 383.5]), None, None];
        let before = pointer.aim(&two, Some(0.0), Bar::Below, 1.0, WIDE).unwrap();
        // The right light leaves the camera's sight: the left one alone, where it was.
        let one = [Some([441.5, 383.5]), None, None, None];
        let after = pointer.aim(&one, Some(0.0), Bar::Below, 1.0, WIDE).unwrap();
        assert!((after.pos[0] - before.pos[0]).abs() < 1e-4 && (after.pos[1] - before.pos[1]).abs() < 1e-4);
        // It stays alone too long: the pointer is off.
        let mut last = Some(after);
        for _ in 0..ONE_LIGHT_REPORTS {
            last = pointer.aim(&one, Some(0.0), Bar::Below, 1.0, WIDE);
        }
        assert_eq!(last, None);
        // One light with no two before it says nothing.
        assert_eq!(Pointer::default().aim(&one, Some(0.0), Bar::Below, 1.0, WIDE), None);
        // The remote rolled a quarter turn to the right, pointing at the bar: the camera sees the
        // bar on end, and the pointer is still at the bar.
        let quarter = std::f32::consts::FRAC_PI_2;
        let on_end = [Some([511.5, 453.5]), Some([511.5, 313.5]), None, None];
        let rolled = Pointer::default().aim(&on_end, Some(quarter), Bar::Below, 1.0, WIDE).unwrap();
        assert!(rolled.pos[0].abs() < 1e-3 && (rolled.pos[1] - 1.0).abs() < 1e-3, "{:?}", rolled.pos);
        assert!(rolled.horizon[0].abs() < 1e-4 && (rolled.horizon[1] - 1.0).abs() < 1e-4, "{:?}", rolled.horizon);
        // Rolled so and turned to the right: the bar goes down in the camera's own picture, and
        // the pointer goes right, not up or down.
        let turned = [Some([511.5, 253.5]), Some([511.5, 113.5]), None, None];
        let turned = Pointer::default().aim(&turned, Some(quarter), Bar::Below, 1.0, WIDE).unwrap();
        assert!(turned.pos[0] > 0.5 && (turned.pos[1] - 1.0).abs() < 1e-3, "{:?}", turned.pos);
        // On a picture four to three, the same turn takes the pointer further across it.
        let narrow = Pointer::default().aim(&[Some([241.5, 383.5]), Some([381.5, 383.5]), None, None], Some(0.0), Bar::Below, 1.0, 4.0 / 3.0).unwrap();
        assert!((narrow.pos[0] - 200.0 / (160.0 * 4.0 / 3.0)).abs() < 1e-4, "{:?}", narrow.pos);
        // A small move is followed by a part, a large one fully.
        let mut steady = Pointer::default();
        let start = steady.aim(&two, Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos;
        let nudged = [Some([440.5, 383.5]), Some([580.5, 383.5]), None, None];
        let little = steady.aim(&nudged, Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos;
        let whole = Pointer::default().aim(&nudged, Some(0.0), Bar::Below, 1.0, WIDE).unwrap().pos;
        assert!(little[0] > start[0] && little[0] < whole[0], "{start:?} {little:?} {whole:?}");
    }

    #[test]
    fn the_battery_is_counted_as_the_game_counts_it() {
        assert_eq!([0u8, 24, 25, 60, 100, 140, 200, 255].map(battery_level), [0, 0, 1, 2, 3, 4, 4, 4]);
    }
}
