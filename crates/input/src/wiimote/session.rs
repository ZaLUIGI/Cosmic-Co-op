//! The conversation with one Wii Remote: what to send it and when, and what its answers mean.
//!
//! A remote that has just been found says nothing by itself but its buttons. It is asked for
//! its state, given its player's light, asked for its accelerometer's own numbers, its
//! extension is started and asked what it is, its camera is switched on and set up, and last
//! it is told to report everything at every turn. From then on its reports are taken in as
//! they come. It is told the report again when it falls silent (it stops by itself when
//! something is plugged in or pulled out), and asked for its battery now and then.
//!
//! Nothing here touches a device or a clock: the reports come in through [`Session::heard`],
//! what is to be sent comes out of [`Session::poll`], and both are told the time.

use super::protocol::{self as p, Aim, Bar, Pointer, Report, Scale, StickRange};
use super::{Info, MOST, Moment, Reading, Real};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// What the player has chosen for the pointer, and the shape of the picture it points at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub bar: Bar,
    /// How far a turn of the remote moves the pointer, as a multiplier.
    pub sensitivity: f32,
    /// The picture's width over its height.
    pub shape: f32,
}

impl Default for Config {
    fn default() -> Self {
        Config { bar: Bar::Below, sensitivity: 1.0, shape: 16.0 / 9.0 }
    }
}

/// The least time between two things sent while the remote is being set up: its camera wants
/// that long between its steps.
const GAP: Duration = Duration::from_millis(50);
/// How long an answer is waited for before the question is asked again, and how often it is
/// asked in all.
const ANSWER_WITHIN: Duration = Duration::from_millis(400);
const TRIES: u32 = 3;
/// A remote that has reported nothing for this long is told again what to report.
const QUIET: Duration = Duration::from_millis(300);
/// One that reported within this long is being read.
const READY: Duration = Duration::from_secs(1);
/// One that has said nothing at all for this long is gone.
const LOST: Duration = Duration::from_secs(3);
const BATTERY_EVERY: Duration = Duration::from_secs(60);
/// A read this long after the last does not get what was pressed and felt meanwhile: the game
/// was not reading its controller (held still, or not yet started).
const STALE: Duration = Duration::from_millis(500);
/// A change of this much of the Earth's pull on any axis is the remote being moved by a hand,
/// not its sensor's own unsteadiness or a table being knocked.
const MOVED: f32 = 0.1;
/// The pointer going this far (of half the picture) is the remote being pointed by a hand: one
/// lying where it sees the bar points steadily at one place.
const POINTED: f32 = 0.03;
/// An extension that would not start is tried again after this long, this many times: one
/// that was only just plugged in may not answer at once.
const EXTENSION_AGAIN: Duration = Duration::from_secs(2);
const EXTENSION_TRIES: u32 = 3;

/// One thing sent while setting the remote up or keeping it going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Status,
    Lights,
    Calibration,
    /// The two writes that start an extension, by number.
    Extension(u8),
    ExtensionKind,
    ExtensionCalibration,
    /// The camera's two switches, by number.
    Camera(u8),
    /// The camera's state, written before its numbers and again after.
    CameraState,
    Sensitivity(u8),
    Format,
    Mode,
    Speaker(u8),
}

/// What ends the wait after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Status,
    /// Bytes read from this address (its low 16 bits).
    Read(u16),
    /// The acknowledgement of this report.
    Ack(u8),
    /// Nothing: the next step follows after the gap.
    None,
}

#[derive(Clone, Copy, Debug)]
struct Waiting {
    step: Step,
    answer: Answer,
    sent: Instant,
    tries: u32,
    answered: bool,
}

/// What is plugged into the remote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extension {
    None,
    Nunchuk,
    /// Something that is not read (a Classic Controller, a guitar).
    Other,
    /// A Balance Board or a Wii U Pro Controller: they answer as a remote does with their
    /// part built in, and are not remotes.
    NotARemote,
}

/// One remote, from when it was found.
pub struct Session {
    /// 0 for the first player's, whose light it shows.
    player: usize,
    todo: VecDeque<Step>,
    waiting: Option<Waiting>,
    motor: bool,
    speaker_wanted: bool,
    pub(super) speaker_ready: bool,
    dead: bool,
    scale: Scale,
    nunchuk_scale: Scale,
    stick_range: StickRange,
    extension: Extension,
    /// What its last status said of its extension port.
    plugged: Option<bool>,
    /// When what is plugged in is started again after it would not start, and how often it has
    /// been.
    extension_again: Option<Instant>,
    extension_tries: u32,
    /// Where it pointed when its pointing last counted as use.
    aim_still: Option<[f32; 2]>,
    status: Option<p::Status>,
    pointer: Pointer,
    started: Instant,
    heard: Option<Instant>,
    data_at: Option<Instant>,
    mode_at: Option<Instant>,
    battery_at: Instant,
    taken: Option<Instant>,
    /// What it felt when it last counted as moved, and when it was last moved or used.
    still: Moment,
    active: Instant,
    buttons: u32,
    pressed: u32,
    stick: Option<[f32; 2]>,
    aim: Option<Aim>,
    moments: Vec<Moment>,
    last: Moment,
}

impl Session {
    pub fn new(player: usize, now: Instant) -> Session {
        let todo = [
            Step::Status,
            Step::Lights,
            Step::Calibration,
            Step::Camera(0),
            Step::Camera(1),
            Step::CameraState,
            Step::Sensitivity(0),
            Step::Sensitivity(1),
            Step::Format,
            Step::CameraState,
            Step::Mode,
        ];
        Session {
            player,
            todo: todo.into(),
            waiting: None,
            motor: false,
            speaker_wanted: false,
            speaker_ready: false,
            dead: false,
            scale: Scale::REMOTE,
            nunchuk_scale: Scale::NUNCHUK,
            stick_range: StickRange::USUAL,
            extension: Extension::None,
            plugged: None,
            extension_again: None,
            extension_tries: 0,
            aim_still: None,
            status: None,
            pointer: Pointer::default(),
            started: now,
            heard: None,
            data_at: None,
            mode_at: None,
            battery_at: now,
            taken: None,
            still: Moment::REST,
            active: now,
            buttons: 0,
            pressed: 0,
            stick: None,
            aim: None,
            moments: Vec::with_capacity(MOST),
            last: Moment::REST,
        }
    }

    /// The report that makes `step`, and what answers it.
    fn request(&self, step: Step) -> (Vec<u8>, Answer) {
        let motor = self.motor;
        let write = |address: u32, data: &[u8]| (p::write_register(address, data, motor).to_vec(), Answer::Ack(p::out::WRITE));
        let read = |register: bool, address: u32, size: u16| (p::read(register, address, size, motor).to_vec(), Answer::Read(address as u16));
        match step {
            Step::Status => (p::status_request(motor).to_vec(), Answer::Status),
            Step::Lights => (p::leds(self.player, motor).to_vec(), Answer::None),
            Step::Calibration => read(false, p::CALIBRATION, p::CALIBRATION_SIZE),
            Step::Extension(0) => write(p::EXTENSION_START, &[0x55]),
            Step::Extension(_) => write(p::EXTENSION_START_2, &[0x00]),
            Step::ExtensionKind => read(true, p::EXTENSION_KIND, 6),
            Step::ExtensionCalibration => read(true, p::EXTENSION_CALIBRATION, 16),
            Step::Camera(0) => (p::camera(p::out::CAMERA, true, motor).to_vec(), Answer::None),
            Step::Camera(_) => (p::camera(p::out::CAMERA_2, true, motor).to_vec(), Answer::None),
            Step::CameraState => write(p::CAMERA_STATE, &[0x08]),
            Step::Sensitivity(0) => write(p::CAMERA_SENSITIVITY, &p::SENSITIVITY),
            Step::Sensitivity(_) => write(p::CAMERA_SENSITIVITY_2, &p::SENSITIVITY_2),
            Step::Format => write(p::CAMERA_FORMAT, &[p::FORMAT_BASIC]),
            // These writes share the ordinary register acknowledgement queue.
            Step::Speaker(n) => match n {
                0 => (vec![0x14, 4 | u8::from(motor)], Answer::None),
                1 => (vec![0x19, 4 | u8::from(motor)], Answer::None),
                2 => write(0xa20009, &[1]),
                3 => write(0xa20001, &[8]),
                // 12 MHz / 6000, signed PCM, conservative hardware volume.
                4 => write(0xa20001, &[0, 0x40, 0x70, 0x17, 0x40, 0, 0]),
                5 => write(0xa20008, &[1]),
                6 => (vec![0x19, u8::from(motor)], Answer::None),
                _ => (vec![0x14, u8::from(motor)], Answer::None),
            },
            Step::Mode => (p::mode(p::input::ALL, motor).to_vec(), Answer::None),
        }
    }

    pub(super) fn speaker(&mut self, enabled: bool) {
        if enabled != self.speaker_wanted {
            self.speaker_wanted = enabled;
            self.stop_speaker();
            if enabled {
                self.todo.retain(|step| !matches!(step, Step::Speaker(_)));
                self.todo.extend((0..=6).map(Step::Speaker));
            }
        }
    }

    fn stop_speaker(&mut self) {
        self.speaker_ready = false;
        self.todo.retain(|step| !matches!(step, Step::Speaker(_)));
        self.todo.push_front(Step::Speaker(7));
    }

    /// What is to be sent to the remote now, in order. `motor` is whether its motor is to run.
    pub fn poll(&mut self, now: Instant, motor: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.dead {
            return out;
        }
        if motor != self.motor {
            self.motor = motor;
            out.push(p::rumble(motor).to_vec());
        }
        if let Some(waiting) = self.waiting {
            let since = now.duration_since(waiting.sent);
            if waiting.answered || waiting.answer == Answer::None {
                if since >= GAP {
                    self.waiting = None;
                }
            } else if since >= ANSWER_WITHIN {
                if waiting.tries < TRIES {
                    out.push(self.request(waiting.step).0);
                    self.waiting = Some(Waiting { sent: now, tries: waiting.tries + 1, ..waiting });
                } else {
                    self.waiting = None;
                    self.gave_up(waiting.step, now);
                }
            }
        }
        if self.waiting.is_none() && !self.dead {
            // Set up, and nothing else to say: start again what would not start, keep it
            // reporting, and ask after its battery.
            if self.todo.is_empty() && self.plugged.is_some() {
                let quiet = |at: Option<Instant>| at.is_none_or(|at| now.duration_since(at) >= QUIET);
                if self.extension_again.is_some_and(|at| now >= at) {
                    self.extension_again = None;
                    self.extension_tries += 1;
                    self.todo.extend([Step::Extension(0), Step::Extension(1), Step::ExtensionKind, Step::Mode]);
                } else if quiet(self.data_at) && quiet(self.mode_at) {
                    self.todo.push_back(Step::Mode);
                } else if now.duration_since(self.battery_at) >= BATTERY_EVERY {
                    self.todo.push_back(Step::Status);
                }
            }
            if let Some(step) = self.todo.pop_front() {
                let (report, answer) = self.request(step);
                match step {
                    Step::Mode => self.mode_at = Some(now),
                    Step::Speaker(6) => self.speaker_ready = true,
                    Step::Status => self.battery_at = now,
                    _ => {}
                }
                out.push(report);
                self.waiting = Some(Waiting { step, answer, sent: now, tries: 1, answered: false });
            }
        }
        out
    }

    /// A step went unanswered every time it was tried.
    fn gave_up(&mut self, step: Step, now: Instant) {
        match step {
            // It never said what it is: not a remote that is there.
            Step::Status if self.plugged.is_none() => self.dead = true,
            Step::Extension(_) | Step::ExtensionKind => self.extension_failed(now),
            Step::Speaker(_) => self.stop_speaker(),
            // (Its own numbers, the Nunchuk's, the camera's set-up: the usual numbers serve, and
            // a camera that was not set up sees nothing.)
            _ => {}
        }
    }

    /// What is plugged in would not start or say what it is: it is not read, and is started
    /// again in a while, a few times.
    fn extension_failed(&mut self, now: Instant) {
        self.no_extension();
        if self.plugged == Some(true) && self.extension_tries < EXTENSION_TRIES {
            self.extension_again = Some(now + EXTENSION_AGAIN);
        }
    }

    /// Nothing that is read is plugged in, and nothing more is asked of it.
    fn no_extension(&mut self) {
        self.extension = Extension::None;
        self.nunchuk_scale = Scale::NUNCHUK;
        self.stick_range = StickRange::USUAL;
        self.stick = None;
        self.todo.retain(|step| !matches!(step, Step::Extension(_) | Step::ExtensionKind | Step::ExtensionCalibration));
    }

    /// The step that is waited for, if `answer` is what it waits for: it is answered.
    fn answered(&mut self, answer: Answer) -> Option<Step> {
        let waiting = self.waiting.as_mut().filter(|waiting| waiting.answer == answer && !waiting.answered)?;
        waiting.answered = true;
        Some(waiting.step)
    }

    /// Takes in one report from the remote, its number first.
    pub fn heard(&mut self, report: &[u8], now: Instant, config: &Config) {
        self.heard = Some(now);
        let Some(report) = p::parse(report) else { return };
        match report {
            Report::Status(status) => {
                self.answered(Answer::Status);
                self.status = Some(status);
                if self.plugged != Some(status.extension) {
                    self.plugged = Some(status.extension);
                    self.no_extension();
                    (self.extension_again, self.extension_tries) = (None, 0);
                    if status.extension {
                        // Before whatever else is still to do.
                        for step in [Step::ExtensionKind, Step::Extension(1), Step::Extension(0)] {
                            self.todo.push_front(step);
                        }
                    }
                }
                // A remote that says this by itself has stopped reporting.
                if !self.todo.contains(&Step::Mode) {
                    self.todo.push_back(Step::Mode);
                }
            }
            Report::Read { address, data } => match (self.answered(Answer::Read(address)), data) {
                (Some(Step::Calibration), Ok(block)) => self.scale = p::remote_scale(&block).unwrap_or(Scale::REMOTE),
                (Some(Step::ExtensionKind), Ok(kind)) if kind.len() >= 6 => {
                    self.extension = match &kind[2..6] {
                        nunchuk if *nunchuk == p::NUNCHUK => Extension::Nunchuk,
                        [_, _, 0x04, 0x02] | [_, _, 0x01, 0x20] => Extension::NotARemote,
                        _ => Extension::Other,
                    };
                    if self.extension == Extension::Nunchuk {
                        self.todo.push_front(Step::ExtensionCalibration);
                    }
                }
                (Some(Step::ExtensionKind), _) => self.extension_failed(now),
                (Some(Step::ExtensionCalibration), Ok(block)) => {
                    self.nunchuk_scale = Scale::from_block(&block).unwrap_or(Scale::NUNCHUK);
                    self.stick_range = StickRange::from_block(&block).unwrap_or(StickRange::USUAL);
                }
                _ => {}
            },
            Report::Ack { report, error } => {
                match self.answered(Answer::Ack(report)).filter(|_| error != 0) {
                    Some(Step::Extension(_)) => self.extension_failed(now),
                    Some(Step::Speaker(_)) => self.stop_speaker(),
                    _ => {}
                }
            }
            Report::Data(data) => self.data(&data, now, config),
        }
    }

    fn data(&mut self, data: &p::Data, now: Instant, config: &Config) {
        let pulls = self.scale.pulls(data.accel);
        let mut moment = Moment { acc: p::at_most(p::as_the_game_has_it(pulls), p::MOST_PULLS), nunchuk_acc: Moment::REST.nunchuk_acc };
        let mut buttons = data.buttons;
        if self.extension == Extension::Nunchuk {
            moment.nunchuk_acc = self.last.nunchuk_acc;
            // (All ones or all noughts: it has nothing to say yet.)
            if data.extension != [0xFF; 6] && data.extension != [0; 6] {
                let nunchuk = p::nunchuk(&data.extension, &self.stick_range);
                buttons |= nunchuk.buttons;
                moment.nunchuk_acc = p::at_most(p::as_the_game_has_it(self.nunchuk_scale.pulls(nunchuk.accel)), p::MOST_NUNCHUK_PULLS);
                self.stick = Some(nunchuk.stick);
            }
        }
        self.aim = self.pointer.aim(&data.dots, p::roll(pulls), config.bar, config.sensitivity, config.shape);
        let far = |a: [f32; 3], b: [f32; 3]| (0..3).any(|axis| (a[axis] - b[axis]).abs() > MOVED);
        let pushed = self.stick.is_some_and(|stick| stick != [0.0, 0.0]);
        // Pointing somewhere else is use too: a turn to the side changes nothing the
        // accelerometer feels. (Seeing the bar for the first time is not.)
        let pointed = match (self.aim, self.aim_still) {
            (Some(aim), Some(still)) => (0..2).any(|axis| (aim.pos[axis] - still[axis]).abs() > POINTED),
            (Some(aim), None) => {
                self.aim_still = Some(aim.pos);
                false
            }
            (None, _) => false,
        };
        if pointed {
            self.aim_still = self.aim.map(|aim| aim.pos);
        }
        if buttons != 0 || pushed || pointed || far(moment.acc, self.still.acc) || far(moment.nunchuk_acc, self.still.nunchuk_acc) {
            self.still = moment;
            self.active = now;
        }
        self.buttons = buttons;
        self.pressed |= buttons;
        if self.moments.len() == MOST {
            self.moments.remove(0);
        }
        self.moments.push(moment);
        self.last = moment;
        self.data_at = Some(now);
    }

    /// It reports what it does: it is set up and there.
    pub fn ready(&self, now: Instant) -> bool {
        !self.dead && self.extension != Extension::NotARemote && self.data_at.is_some_and(|at| now.duration_since(at) < READY)
    }

    /// It has gone (switched off, out of reach, or never a remote that answers).
    pub fn gone(&self, now: Instant) -> bool {
        self.dead || now.duration_since(self.heard.unwrap_or(self.started)) >= LOST
    }

    /// Why it is gone, for the log.
    pub fn silence(&self) -> &'static str {
        if self.plugged.is_none() { "it did not answer when it was asked for its state" } else { "it has stopped reporting" }
    }

    /// It answers as a remote and is none (see [`Extension::NotARemote`]): to be left alone.
    pub fn not_a_remote(&self) -> bool {
        self.extension == Extension::NotARemote
    }

    /// What the remote holds and points at now, and what it did since it was last read; `None`
    /// while it is not ready.
    pub fn take(&mut self, now: Instant) -> Option<Reading> {
        if !self.ready(now) {
            self.pressed = 0;
            self.moments.clear();
            self.taken = None;
            return None;
        }
        if self.taken.is_none_or(|at| now.duration_since(at) >= STALE) {
            self.pressed = 0;
            self.moments.clear();
        }
        self.taken = Some(now);
        let mut real = Real::of(&self.moments, self.last);
        real.horizon = self.aim.map(|aim| (aim.horizon, aim.dist));
        let reading = Reading {
            buttons: self.pressed | self.buttons,
            stick: self.stick.filter(|_| self.extension == Extension::Nunchuk),
            pointer: self.aim.map(|aim| aim.pos),
            real,
            idle: now.duration_since(self.active),
        };
        self.pressed = 0;
        self.moments.clear();
        Some(reading)
    }

    /// The buttons and the Nunchuk's stick it holds now, taking nothing: for a menu, which is
    /// polled between the game's reads.
    pub fn held(&self, now: Instant) -> Option<(u32, Option<[f32; 2]>)> {
        self.ready(now).then(|| (self.buttons, self.stick.filter(|_| self.extension == Extension::Nunchuk)))
    }

    /// What the settings page says of it, once it is ready.
    pub fn info(&self, now: Instant) -> Option<Info> {
        let status = self.status.filter(|_| self.ready(now))?;
        Some(Info { battery: p::battery_level(status.battery), battery_low: status.battery_low, nunchuk: self.extension == Extension::Nunchuk, sees_bar: self.aim.is_some() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::button;
    use crate::wiimote::protocol::{input, out};

    /// A remote that answers as a real one does, for a session to talk to.
    struct Fake {
        /// Every report it was sent.
        sent: Vec<Vec<u8>>,
        /// What it has to say, oldest first.
        says: VecDeque<Vec<u8>>,
        /// What is plugged in: the six bytes it says it is, if anything.
        plugged: Option<[u8; 6]>,
        battery: u8,
        /// It was told to report everything, and does.
        reporting: bool,
        /// It answers at all.
        deaf: bool,
        /// How many more times what is plugged in will not say what it is.
        kind_fails: u32,
        /// What its data reports say.
        buttons: (u8, u8),
        accel: [u16; 3],
        dots: [Option<(u16, u16)>; 4],
        extension: [u8; 6],
    }

    const NUNCHUK_KIND: [u8; 6] = [0x00, 0x00, 0xA4, 0x20, 0x00, 0x00];
    /// A Nunchuk at rest: stick in the middle, flat, neither button held.
    const NUNCHUK_REST: [u8; 6] = [128, 128, 0x80, 0x80, 0xB3, 0x03];

    impl Fake {
        fn new() -> Fake {
            Fake {
                sent: Vec::new(),
                says: VecDeque::new(),
                plugged: None,
                battery: 0xA0,
                reporting: false,
                deaf: false,
                kind_fails: 0,
                buttons: (0, 0),
                accel: [512, 512, 616],
                dots: [None; 4],
                extension: [0xFF; 6],
            }
        }

        fn status(&self) -> Vec<u8> {
            vec![input::STATUS, 0, 0, if self.plugged.is_some() { 0x02 } else { 0 } | 0x10, 0, 0, self.battery]
        }

        fn read_reply(address: u32, data: Result<&[u8], u8>) -> Vec<u8> {
            let mut reply = vec![0u8; 22];
            reply[0] = input::READ;
            reply[4..6].copy_from_slice(&(address as u16).to_be_bytes());
            match data {
                Ok(data) => {
                    reply[3] = ((data.len() - 1) as u8) << 4;
                    reply[6..6 + data.len()].copy_from_slice(data);
                }
                Err(error) => reply[3] = 0xF0 | error,
            }
            reply
        }

        /// Takes one report from the session and queues what a remote would say to it.
        fn hears(&mut self, report: Vec<u8>) {
            self.sent.push(report.clone());
            if self.deaf {
                return;
            }
            match report[0] {
                out::STATUS => self.says.push_back(self.status()),
                out::WRITE => {
                    let address = u32::from_be_bytes([0, report[2], report[3], report[4]]);
                    let error = if address >> 16 == 0xA4 && self.plugged.is_none() { 7 } else { 0 };
                    self.says.push_back(vec![input::ACK, 0, 0, out::WRITE, error]);
                }
                out::READ => {
                    let address = u32::from_be_bytes([0, report[2], report[3], report[4]]);
                    let reply = match (address, self.plugged) {
                        (p::CALIBRATION, _) => {
                            let mut block = [0x82, 0x82, 0x82, 0, 0x9C, 0x9C, 0x9C, 0, 0x40, 0];
                            block[9] = block[..9].iter().fold(0x55u8, |sum, byte| sum.wrapping_add(*byte));
                            Self::read_reply(address, Ok(&block))
                        }
                        (p::EXTENSION_KIND, Some(_)) if self.kind_fails > 0 => {
                            self.kind_fails -= 1;
                            Self::read_reply(address, Err(7))
                        }
                        (p::EXTENSION_KIND, Some(kind)) => Self::read_reply(address, Ok(&kind)),
                        (p::EXTENSION_CALIBRATION, Some(_)) => {
                            let block = [0x80, 0x80, 0x80, 0, 0xB3, 0xB3, 0xB3, 0, 228, 28, 128, 228, 28, 128, 0, 0];
                            Self::read_reply(address, Ok(&block))
                        }
                        _ => Self::read_reply(address, Err(7)),
                    };
                    self.says.push_back(reply);
                }
                out::MODE => self.reporting = report[2] == input::ALL,
                _ => {}
            }
        }

        fn data(&self) -> Vec<u8> {
            p::tests::data_report(self.buttons.0, self.buttons.1, self.accel, self.dots, self.extension).to_vec()
        }

        /// Plugs something in or pulls it out, which a remote says by itself and stops reporting.
        fn plug(&mut self, kind: Option<[u8; 6]>) {
            self.plugged = kind;
            self.extension = if kind == Some(NUNCHUK_KIND) { NUNCHUK_REST } else { [0xFF; 6] };
            self.reporting = false;
            self.says.push_back(self.status());
        }
    }

    /// Lets `time` pass in steps of five milliseconds: the session sends, the remote answers
    /// and reports. Returns the time after.
    fn run(session: &mut Session, fake: &mut Fake, mut now: Instant, time: Duration, motor: bool) -> Instant {
        let config = Config::default();
        let end = now + time;
        while now < end {
            for report in session.poll(now, motor) {
                fake.hears(report);
            }
            while let Some(report) = fake.says.pop_front() {
                session.heard(&report, now, &config);
            }
            if fake.reporting && !fake.deaf {
                session.heard(&fake.data(), now, &config);
            }
            now += Duration::from_millis(5);
        }
        now
    }

    fn numbers(sent: &[Vec<u8>]) -> Vec<u8> {
        sent.iter().map(|report| report[0]).collect()
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn remote_speaker_setup_uses_acknowledgements_and_can_be_switched_off() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        fake.sent.clear();
        session.speaker(true);
        let now = run(&mut session, &mut fake, now, SECOND, false);
        assert!(numbers(&fake.sent).windows(7).any(|r| r == [0x14, 0x19, 0x16, 0x16, 0x16, 0x16, 0x19]));
        assert!(session.speaker_ready);
        session.speaker(false);
        run(&mut session, &mut fake, now, SECOND, false);
        assert!(!session.speaker_ready);
        assert!(fake.sent.iter().any(|r| r == &[0x14, 0]));
    }

    #[test]
    fn a_remote_alone_is_set_up_and_then_read() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        assert!(!session.ready(start) && session.take(start).is_none());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        // Its state, its light, its own numbers, the camera's two switches and five writes, and
        // what to report. (Nothing is plugged in, so nothing is asked of an extension.)
        assert_eq!(numbers(&fake.sent), [0x15, 0x11, 0x17, 0x13, 0x1A, 0x16, 0x16, 0x16, 0x16, 0x16, 0x12]);
        assert_eq!(fake.sent[1], [0x11, 0x10], "the first player's light");
        assert_eq!(fake.sent[3], [0x13, 0x04]);
        assert_eq!(fake.sent[4], [0x1A, 0x04]);
        let written: Vec<(u32, Vec<u8>)> = fake.sent.iter().filter(|r| r[0] == 0x16).map(|r| (u32::from_be_bytes([0, r[2], r[3], r[4]]), r[6..6 + r[5] as usize].to_vec())).collect();
        assert_eq!(written[0], (0xB00030, vec![0x08]));
        assert_eq!(written[1], (0xB00000, p::SENSITIVITY.to_vec()));
        assert_eq!(written[2], (0xB0001A, p::SENSITIVITY_2.to_vec()));
        assert_eq!(written[3], (0xB00033, vec![1]));
        assert_eq!(written[4], (0xB00030, vec![0x08]));
        assert_eq!(fake.sent[10], [0x12, 0x04, 0x37]);
        // It reports, and is read: lying flat by its own numbers (0x82 and 0x9C, not the usual),
        // nothing held, pointing at nothing, no Nunchuk.
        assert!(session.ready(now));
        fake.accel = [0x82 << 2, 0x82 << 2, 0x9C << 2];
        let now = run(&mut session, &mut fake, now, Duration::from_millis(20), false);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.stick, reading.pointer), (0, None, None));
        assert_eq!(reading.real.last, Moment::REST);
        assert_eq!(session.info(now), Some(Info { battery: 4, battery_low: false, nunchuk: false, sees_bar: false }));
        // The second player's remote shows the second light.
        let (mut second, mut fake) = (Session::new(1, start), Fake::new());
        run(&mut second, &mut fake, start, SECOND, false);
        assert_eq!(fake.sent[1], [0x11, 0x20]);
    }

    #[test]
    fn buttons_movement_and_the_pointer_come_through() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        session.take(now);
        // A and B held, the remote tipped up on its end, the bar's two lights in the middle.
        fake.buttons = (0, 0x08 | 0x04);
        fake.accel = [0x82 << 2, (0x82 << 2) - 104, 0x82 << 2];
        fake.dots = [Some((442, 384)), Some((582, 384)), None, None];
        let now = run(&mut session, &mut fake, now, Duration::from_millis(20), false);
        let reading = session.take(now).unwrap();
        assert_eq!(reading.buttons, button::A | button::B);
        // Pointing at the ceiling pulls against the remote's length, which the game has as -z.
        assert_eq!(reading.real.count, 4);
        assert_eq!(reading.real.last.acc, [0.0, 0.0, -1.0]);
        let pointer = reading.pointer.unwrap();
        assert!(pointer[0].abs() < 0.01 && (pointer[1] - 1.0).abs() < 0.01, "{pointer:?}");
        let (horizon, dist) = reading.real.horizon.unwrap();
        assert!((horizon[0] - 1.0).abs() < 1e-4 && dist > 1.5 && dist < 2.5);
        assert_eq!(reading.idle, Duration::from_millis(5), "used at its last report");
        assert!(session.info(now).unwrap().sees_bar);
        // A press and release between two reads still counts, once.
        fake.buttons = (0x10, 0);
        let now = run(&mut session, &mut fake, now, Duration::from_millis(10), false);
        fake.buttons = (0, 0);
        fake.dots = [None; 4];
        let now = run(&mut session, &mut fake, now, Duration::from_millis(10), false);
        assert_eq!(session.take(now).unwrap().buttons, button::PLUS);
        let now = run(&mut session, &mut fake, now, Duration::from_millis(10), false);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.pointer), (0, None));
        // Left alone, it is idle for as long.
        let now = run(&mut session, &mut fake, now, SECOND, false);
        let idle = session.take(now).unwrap().idle;
        assert!(idle >= SECOND && idle < SECOND + Duration::from_millis(50), "{idle:?}");
        // What was pressed while the game read nothing is not pressed when it reads again.
        fake.buttons = (0, 0x08);
        let now = run(&mut session, &mut fake, now, Duration::from_millis(100), false);
        fake.buttons = (0, 0);
        let now = run(&mut session, &mut fake, now, SECOND, false);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.real.count), (0, 0));
    }

    #[test]
    fn a_nunchuk_is_started_asked_what_it_is_and_read() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        fake.plugged = Some(NUNCHUK_KIND);
        fake.extension = NUNCHUK_REST;
        let now = run(&mut session, &mut fake, start, SECOND * 2, false);
        // After its state says something is plugged in: the two writes, what it is, its numbers.
        assert_eq!(numbers(&fake.sent)[..6], [0x15, 0x16, 0x16, 0x17, 0x17, 0x11]);
        assert_eq!(fake.sent[1][..7], [0x16, 0x04, 0xA4, 0x00, 0xF0, 0x01, 0x55]);
        assert_eq!(fake.sent[2][..7], [0x16, 0x04, 0xA4, 0x00, 0xFB, 0x01, 0x00]);
        assert_eq!(fake.sent[3], [0x17, 0x04, 0xA4, 0x00, 0xFA, 0x00, 0x06]);
        assert_eq!(fake.sent[4], [0x17, 0x04, 0xA4, 0x00, 0x20, 0x00, 0x10]);
        assert_eq!(fake.sent.last().unwrap(), &[0x12, 0x04, 0x37]);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.stick), (0, Some([0.0, 0.0])));
        assert_eq!(reading.real.last.nunchuk_acc, [0.0, -1.0, 0.0]);
        assert!(session.info(now).unwrap().nunchuk);
        // Its stick all the way right by its own numbers (228, not the usual 224), Z held.
        fake.extension = [228, 128, 0x80, 0x80, 0xB3, 0x02];
        let now = run(&mut session, &mut fake, now, Duration::from_millis(20), false);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.stick), (button::Z, Some([1.0, 0.0])));
        // Pulled out: the remote says so by itself and stops; it is told to report again, and
        // has no stick. Plugged back in, it is started again.
        let before = fake.sent.len();
        fake.plug(None);
        let now = run(&mut session, &mut fake, now, SECOND, false);
        assert_eq!(numbers(&fake.sent[before..]), [0x12]);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.stick, reading.real.last.nunchuk_acc), (0, None, [0.0, -1.0, 0.0]));
        assert!(!session.info(now).unwrap().nunchuk);
        let before = fake.sent.len();
        fake.plug(Some(NUNCHUK_KIND));
        let now = run(&mut session, &mut fake, now, SECOND, false);
        assert_eq!(numbers(&fake.sent[before..]), [0x16, 0x16, 0x17, 0x17, 0x12]);
        assert_eq!(session.take(now).unwrap().stick, Some([0.0, 0.0]));
    }

    #[test]
    fn what_is_not_a_nunchuk_is_not_read_and_what_is_not_a_remote_is_left() {
        let start = Instant::now();
        // A Classic Controller: the remote is read, its extension is not.
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        fake.plugged = Some([0x00, 0x00, 0xA4, 0x20, 0x01, 0x01]);
        fake.extension = [0; 6];
        let now = run(&mut session, &mut fake, start, SECOND * 2, false);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.stick), (0, None));
        assert!(!session.not_a_remote());
        // A Balance Board and a Wii U Pro Controller are no remotes.
        for kind in [[0x00, 0x00, 0xA4, 0x20, 0x04, 0x02], [0x00, 0x00, 0xA4, 0x20, 0x01, 0x20]] {
            let (mut session, mut fake) = (Session::new(0, start), Fake::new());
            fake.plugged = Some(kind);
            let now = run(&mut session, &mut fake, start, SECOND * 2, false);
            assert!(session.not_a_remote() && !session.ready(now) && session.take(now).is_none(), "{kind:02x?}");
        }
        // A Nunchuk that has nothing to say yet (all ones) holds nothing.
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        fake.plugged = Some(NUNCHUK_KIND);
        let now = run(&mut session, &mut fake, start, SECOND * 2, false);
        let reading = session.take(now).unwrap();
        assert_eq!((reading.buttons, reading.stick), (0, None));
    }

    #[test]
    fn an_extension_that_does_not_answer_at_once_is_started_again_a_few_times() {
        let start = Instant::now();
        let asked = |fake: &Fake| fake.sent.iter().filter(|r| r[0] == 0x17 && r[2..5] == [0xA4, 0x00, 0xFA]).count();
        // A Nunchuk that does not say what it is the first two times: the remote is read
        // meanwhile, without it, and with it once it answers.
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        (fake.plugged, fake.extension, fake.kind_fails) = (Some(NUNCHUK_KIND), NUNCHUK_REST, 2);
        let now = run(&mut session, &mut fake, start, SECOND, false);
        assert_eq!(session.take(now).unwrap().stick, None);
        let now = run(&mut session, &mut fake, now, SECOND * 5, false);
        assert_eq!((asked(&fake), session.take(now).unwrap().stick), (3, Some([0.0, 0.0])));
        // One that never does is asked the first time and three times more, and then left.
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        (fake.plugged, fake.extension, fake.kind_fails) = (Some(NUNCHUK_KIND), NUNCHUK_REST, 99);
        let now = run(&mut session, &mut fake, start, SECOND * 20, false);
        assert_eq!((asked(&fake), session.take(now).unwrap().stick), (4, None));
        // Pulled out and put back, it is asked afresh.
        fake.kind_fails = 0;
        fake.plug(None);
        let now = run(&mut session, &mut fake, now, SECOND, false);
        fake.plug(Some(NUNCHUK_KIND));
        let now = run(&mut session, &mut fake, now, SECOND, false);
        assert_eq!(session.take(now).unwrap().stick, Some([0.0, 0.0]));
    }

    #[test]
    fn pointing_somewhere_else_is_use_and_coming_to_see_the_bar_is_not() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        session.take(now);
        // Lying still, it comes to see the bar (a lamp is lit, the bar is switched on): no use.
        fake.dots = [Some((442, 384)), Some((582, 384)), None, None];
        let now = run(&mut session, &mut fake, now, SECOND, false);
        let reading = session.take(now).unwrap();
        assert!(reading.pointer.is_some() && reading.idle >= SECOND, "{:?}", reading.idle);
        // Turned to the side, which its accelerometer does not feel: the lights cross its sight.
        fake.dots = [Some((342, 384)), Some((482, 384)), None, None];
        let now = run(&mut session, &mut fake, now, Duration::from_millis(20), false);
        assert!(session.take(now).unwrap().idle < Duration::from_millis(30));
    }

    #[test]
    fn a_silent_remote_is_told_again_and_one_that_never_answers_is_gone() {
        let start = Instant::now();
        // Nothing answers: asked three times, then given up, and nothing more is sent.
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        fake.deaf = true;
        let now = run(&mut session, &mut fake, start, SECOND * 2, false);
        assert_eq!(numbers(&fake.sent), [0x15, 0x15, 0x15]);
        assert!(session.gone(now) && !session.ready(now));
        // One that stops reporting (as after something was plugged in, unseen) is told again.
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        let before = fake.sent.len();
        fake.reporting = false;
        let now = run(&mut session, &mut fake, now, Duration::from_millis(400), false);
        assert_eq!(numbers(&fake.sent[before..]), [0x12]);
        assert!(session.ready(now) && !session.gone(now));
        // One that falls silent for good is no longer read, and then is gone.
        fake.deaf = true;
        let now = run(&mut session, &mut fake, now, Duration::from_millis(1500), false);
        assert!(!session.ready(now) && !session.gone(now) && session.take(now).is_none());
        let now = run(&mut session, &mut fake, now, SECOND * 2, false);
        assert!(session.gone(now));
    }

    #[test]
    fn the_motor_runs_when_asked_and_every_report_keeps_it_so() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        let before = fake.sent.len();
        let now = run(&mut session, &mut fake, now, Duration::from_millis(100), true);
        assert_eq!(fake.sent[before..], [vec![0x10, 0x01]]);
        // Told to report again while it runs: the motor's bit is in that report too.
        fake.reporting = false;
        let now = run(&mut session, &mut fake, now, Duration::from_millis(400), true);
        assert_eq!(fake.sent.last().unwrap(), &[0x12, 0x05, 0x37]);
        let before = fake.sent.len();
        run(&mut session, &mut fake, now, Duration::from_millis(100), false);
        assert_eq!(fake.sent[before..], [vec![0x10, 0x00]]);
    }

    #[test]
    fn the_battery_is_asked_after_now_and_then() {
        let start = Instant::now();
        let (mut session, mut fake) = (Session::new(0, start), Fake::new());
        let now = run(&mut session, &mut fake, start, SECOND, false);
        assert_eq!(session.info(now).unwrap().battery, 4);
        fake.battery = 0x30;
        let before = fake.sent.len();
        let now = run(&mut session, &mut fake, now, SECOND * 61, false);
        // Its state, and what to report again after it.
        assert_eq!(numbers(&fake.sent[before..]), [0x15, 0x12]);
        assert_eq!(session.info(now).unwrap().battery, 1);
    }
}
