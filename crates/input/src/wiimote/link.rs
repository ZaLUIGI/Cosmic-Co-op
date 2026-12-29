//! The thread that finds the remotes, sends them what their [`Session`]s ask and hands the
//! sessions what the remotes report.
//!
//! One thread serves every remote: it waits a few milliseconds for a report from each in
//! turn, which is as often as a remote reports. The sessions lie where the input host can
//! reach them too, so that the game's read of its controller takes what a remote has done
//! without waiting for the thread; the devices themselves are the thread's alone.
//!
//! On Windows the remotes are found, read and sent to with the system's own calls, as Dolphin
//! does it ([`super::own`]): the system's list of input devices names them without opening
//! anything, and each report is sent at its own length. Where that does not get a remote read,
//! the next try is through SDL's HID functions (`crate::sdl::Hid`), which send every report
//! filled up to the remote's longest; the two are tried in turn. On macOS the remotes are
//! found, connected and talked to with the system's own Bluetooth calls, as Dolphin's macOS
//! build does it ([`super::darwin`], on a thread of its own whose reports come here through
//! channels); a remote the system has connected as a HID device itself is not open to those
//! calls, and SDL's list, which is asked as well, has it. Elsewhere SDL's HID functions find,
//! read and send, at each report's own length.
//!
//! The log says what is found and how far each try gets (a device that could not be opened, a
//! report that could not be sent and the system's number for why, a remote that does not
//! answer, one that is read), so that a report from someone with a remote says where it
//! stopped.

// (The thread itself is not run by the tests, which have no remote: they try what it decides.)
#![cfg_attr(test, allow(dead_code))]

use super::protocol::{self as p, PRODUCTS, VENDOR};
use super::session::{Config, Session};
use super::{Info, REMOTES, Reading, set_reading};
use crate::sdl::{Hid, HidOpen};
use std::ffi::CString;
use std::io::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often remotes are looked for while one is wanted.
const LOOK: Duration = Duration::from_secs(2);
/// How long the thread sleeps while there is no remote.
const IDLE: Duration = Duration::from_millis(200);
/// How long a report is waited for in all, each time round.
const WAIT_MS: i32 = 8;
/// The most reports taken from one remote each time round (those that piled up while another
/// was waited for).
const MOST_REPORTS: usize = 16;
/// The motors stop when the input host has not read the remotes for this long (the game has
/// stopped reading its controller): a stuck game does not leave a remote shaking.
const STALE: Duration = Duration::from_millis(500);
/// How long a device that would not open or did not answer is left alone before it is tried
/// again: this long the first time, twice as long each time after, up to the most. One that is
/// listed and not there (switched off, an empty place on an adapter) is tried again after the
/// first of these each time: finding that out costs one send.
const LEFT_ALONE: Duration = Duration::from_secs(2);
const LEFT_ALONE_MOST: Duration = Duration::from_secs(30);
/// How long one that turned out not to be a remote is left alone.
const NOT_A_REMOTE: Duration = Duration::from_secs(600);
/// How many failed tries in a row the log tells of: a device that never answers is tried
/// again now and then for as long as it is listed, without a line each time.
const TOLD_FAILURES: u32 = 4;
/// After this many tries in a row that found a device listed and not there, the other way is
/// tried once: should a system say "not there" of a remote it was only sent to the wrong way,
/// the remote is still found.
const ABSENT_BEFORE_OTHER_WAY: u32 = 5;
/// How often SDL's list is asked on Windows while the system's own names no remote: should
/// the system's list of input devices leave a remote out, SDL's finds it.
#[cfg(windows)]
const ASK_SDL: Duration = Duration::from_secs(60);

/// Held by the thread for as long as it runs: one that is started while another is still
/// letting go of its remotes (the setting switched off and on again) waits for it.
static ONE: Mutex<()> = Mutex::new(());

/// What the thread and the input host share.
struct Shared {
    config: Config,
    /// The second player has a remote too.
    second: bool,
    speakers: bool,
    sessions: [Option<Session>; REMOTES],
    motors: [bool; REMOTES],
    /// When the input host last read a remote.
    taken: Instant,
    /// How many times the thread has given the remotes what was to be sent.
    orders: u64,
    /// The remotes cannot be read at all, and why.
    problem: Option<String>,
    stop: bool,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn say(text: std::fmt::Arguments) {
    // (Lost where the log cannot be written, which is not to end the game.)
    let _ = writeln!(std::io::stderr(), "[input] {text}");
}

/// The remotes, read on a thread of their own from when this is made until it is dropped.
pub struct Remotes {
    shared: Arc<Mutex<Shared>>,
}

impl Remotes {
    pub fn start() -> Remotes {
        let shared = Arc::new(Mutex::new(Shared {
            config: Config::default(),
            second: false,
            speakers: false,
            sessions: [const { None }; REMOTES],
            motors: [false; REMOTES],
            taken: Instant::now(),
            orders: 0,
            problem: None,
            stop: false,
        }));
        let theirs = shared.clone();
        let started = std::thread::Builder::new().name("sb4-wii-remotes".into()).spawn(move || run(&theirs));
        if let Err(e) = started {
            lock(&shared).problem = Some(format!("the thread that reads them would not start: {e}"));
        }
        Remotes { shared }
    }

    /// What the player has chosen for the pointer, and whether the second player has a remote.
    pub fn configure(&self, config: Config, second: bool, speakers: bool) {
        let mut shared = lock(&self.shared);
        (shared.config, shared.second, shared.speakers) = (config, second, speakers);
    }

    /// What remote `slot` (0 the first player's) holds and has done since it was last read;
    /// `None` while there is none.
    pub fn take(&self, slot: usize) -> Option<Reading> {
        let mut shared = lock(&self.shared);
        let now = Instant::now();
        shared.taken = now;
        shared.sessions.get_mut(slot)?.as_mut()?.take(now)
    }

    /// The buttons and the Nunchuk's stick remote `slot` holds now, taking nothing from it.
    pub fn held(&self, slot: usize) -> Option<(u32, Option<[f32; 2]>)> {
        lock(&self.shared).sessions.get(slot)?.as_ref()?.held(Instant::now())
    }

    /// Runs or stops a remote's motor.
    pub fn motor(&self, slot: usize, on: bool) {
        if let Some(motor) = lock(&self.shared).motors.get_mut(slot) {
            *motor = on;
        }
    }

    pub fn info(&self, slot: usize) -> Option<Info> {
        lock(&self.shared).sessions.get(slot)?.as_ref()?.info(Instant::now())
    }

    /// Why no remote can be read, if none can.
    pub fn problem(&self) -> Option<String> {
        lock(&self.shared).problem.clone()
    }

    /// Stops the motors and waits (a few milliseconds, at most a twentieth of a second) until
    /// the remotes have been told: before the program exits, as a remote goes on shaking when
    /// the order to stop never comes.
    pub fn stop_motors(&self) {
        let asked = {
            let mut shared = lock(&self.shared);
            shared.motors = [false; REMOTES];
            if shared.sessions.iter().all(Option::is_none) {
                return;
            }
            shared.orders
        };
        let until = Instant::now() + Duration::from_millis(50);
        // The round under way may have read the motors before they were stopped: the next has not.
        while lock(&self.shared).orders < asked + 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Remotes {
    fn drop(&mut self) {
        lock(&self.shared).stop = true;
        set_reading(false);
    }
}

/// How a remote is read and sent to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// With the system's own calls, each report at its own length ([`super::own`]).
    #[cfg(windows)]
    Own,
    /// With macOS's own Bluetooth calls ([`super::darwin`]): the one way for a remote found
    /// there, as SDL's is the one way for a remote in SDL's list.
    #[cfg(target_os = "macos")]
    Bluetooth,
    /// Through SDL: at each report's own length everywhere but on Windows, where SDL fills
    /// each up to the remote's longest.
    Sdl,
}

impl Way {
    #[cfg(windows)]
    const FIRST: Way = Way::Own;
    #[cfg(not(windows))]
    const FIRST: Way = Way::Sdl;

    /// The way a device listed at `path` is tried first.
    fn first(path: &std::ffi::CStr) -> Way {
        #[cfg(target_os = "macos")]
        if super::darwin::is_bluetooth(path) {
            return Way::Bluetooth;
        }
        let _ = path;
        Way::FIRST
    }

    /// The way to try after this one did not get a remote read.
    fn other(self) -> Way {
        match self {
            #[cfg(windows)]
            Way::Own => Way::Sdl,
            #[cfg(target_os = "macos")]
            Way::Bluetooth => Way::Bluetooth,
            Way::Sdl => Way::FIRST,
        }
    }

    /// For the log.
    fn words(self) -> &'static str {
        match self {
            #[cfg(windows)]
            Way::Own => "with Windows' own calls, reports at their own length",
            #[cfg(windows)]
            Way::Sdl => "through SDL, reports filled to the longest",
            #[cfg(target_os = "macos")]
            Way::Bluetooth => "with macOS's own Bluetooth calls",
            #[cfg(not(windows))]
            Way::Sdl => "through SDL",
        }
    }
}

/// A remote's device, open one way or the other.
enum Line {
    #[cfg(windows)]
    Own(super::own::Device),
    #[cfg(target_os = "macos")]
    Bluetooth(super::darwin::Device),
    Sdl(HidOpen),
}

/// Why a report could not be sent or read: in words for the log, and whether it means that the
/// remote is not there (rather than that it was sent to the wrong way).
struct Failure {
    why: String,
    not_there: bool,
}

/// One remote the thread has open.
struct Open {
    path: CString,
    line: Line,
    way: Way,
    slot: usize,
    /// It has been set up and read: the log says so once, and says when it goes.
    read: bool,
    /// A report could not be sent to it.
    unsent: bool,
}

impl Open {
    /// Sends the remote these reports, each with its number first, up to the first that fails.
    fn send(&mut self, hid: Option<&Hid>, reports: &[impl AsRef<[u8]>]) -> Result<(), Failure> {
        // (What an earlier round's sends came to is heard of here.)
        #[cfg(windows)]
        if let Line::Own(device) = &mut self.line {
            device.send_on().map_err(windows_says).inspect_err(|_| self.unsent = true)?;
        }
        reports.iter().try_for_each(|report| self.send_one(hid, report.as_ref())).inspect_err(|_| self.unsent = true)
    }

    fn send_one(&mut self, hid: Option<&Hid>, report: &[u8]) -> Result<(), Failure> {
        match &mut self.line {
            #[cfg(windows)]
            Line::Own(device) => device.write(report).map_err(windows_says),
            #[cfg(target_os = "macos")]
            Line::Bluetooth(device) => device.write(report).map_err(|why| Failure { why, not_there: false }),
            Line::Sdl(device) => match hid {
                Some(hid) if hid.write(device, report) => Ok(()),
                Some(hid) => Err(Failure { why: sdl_says(hid), not_there: false }),
                None => Err(Failure { why: String::from("SDL is not there"), not_there: false }),
            },
        }
    }

    /// Waits up to `wait` milliseconds for a report from the remote: its length, 0 when none
    /// came.
    fn read(&mut self, hid: Option<&Hid>, report: &mut [u8], wait: i32) -> Result<usize, Failure> {
        match &mut self.line {
            #[cfg(windows)]
            Line::Own(device) => device.read(report, wait.max(0) as u32).map_err(windows_says),
            #[cfg(target_os = "macos")]
            Line::Bluetooth(device) => device.read(report, wait).map_err(|(why, not_there)| Failure { why, not_there }),
            Line::Sdl(device) => match hid {
                Some(hid) => hid.read(device, report, wait).ok_or_else(|| Failure { why: sdl_says(hid), not_there: false }),
                None => Err(Failure { why: String::from("SDL is not there"), not_there: false }),
            },
        }
    }

    /// Stops its motor and lets go of it. (A remote read through Bluetooth is let go of as its
    /// device is dropped, which closes the connection, and the remote switches itself off. One
    /// that could not be sent to is sent nothing more, which could only be waited for.)
    fn close(mut self, hid: Option<&Hid>) {
        super::speaker::off(self.slot);
        if !self.unsent {
            let _ = self.send(hid, &[p::rumble(false)]);
            #[cfg(windows)]
            if let Line::Own(device) = &mut self.line {
                device.finish_sending(Duration::from_millis(50));
            }
        }
        if let (Line::Sdl(device), Some(hid)) = (self.line, hid) {
            hid.close(device);
        }
    }
}

/// What an error number of Windows' says of a remote.
#[cfg(windows)]
fn windows_says(code: u32) -> Failure {
    Failure { why: format!("Windows error {code}"), not_there: super::own::not_there(code) }
}

/// What SDL says went wrong, for the log.
fn sdl_says(hid: &Hid) -> String {
    let why = hid.error();
    if why.trim().is_empty() { String::from("SDL gave no reason") } else { format!("SDL: {why}") }
}

/// What is known of a device the system lists with a remote's numbers, by its path. (A Balance
/// Board, a Wii U Pro Controller and each place of an adapter for four remotes have those
/// numbers too: the log calls it a remote only once it has answered as one.)
struct Known {
    path: CString,
    /// How it is read and sent to at the next try, and whether a remote was read that way.
    way: Way,
    proven: bool,
    /// How many tries in a row ended without its being read; how many in a row found it listed
    /// and not there; and whether the log has said so, or that it is no remote.
    failures: u32,
    absences: u32,
    told_absent: bool,
    told_no_remote: bool,
    /// Until when it is left alone, and for how long it was left this time.
    until: Option<Instant>,
    wait: Duration,
}

impl Known {
    /// A device newly listed. `proven` is the way a remote at this path was read before, if
    /// one was: a remote that has been switched off leaves the system's list, and is back in
    /// it as a new device.
    fn new(path: CString, proven: Option<Way>) -> Known {
        Known { way: proven.unwrap_or_else(|| Way::first(&path)), path, proven: proven.is_some(), failures: 0, absences: 0, told_absent: false, told_no_remote: false, until: None, wait: LEFT_ALONE }
    }

    /// It answered, and is a Balance Board or a Wii U Pro Controller: the log says so once, and
    /// it is left alone for a long while (it is asked again in case a remote has its place).
    fn no_remote(&mut self, now: Instant) {
        if !self.told_no_remote {
            self.told_no_remote = true;
            say(format_args!("a device listed with a Wii Remote's numbers is a Balance Board or a Wii U Pro Controller, which are not read"));
        }
        self.until = Some(now + NOT_A_REMOTE);
    }

    /// A try ended without the remote being read, for the reason `why`: the log says so (the
    /// first few times), the other way is tried next, and the device is left alone, twice as
    /// long as the last time. One that has been read before is not there now: it is tried
    /// again soon, the way it was read.
    fn failed(&mut self, way: Way, why: &str, now: Instant) {
        if self.proven {
            return self.absent(why, now);
        }
        self.failures += 1;
        if self.failures <= TOLD_FAILURES {
            let last = if self.failures == TOLD_FAILURES { "; it is tried again now and then, without a line each time" } else { "" };
            say(format_args!("a device listed as a Wii Remote: {why} ({}){last}", way.words()));
        }
        // (Listed and not there just before: this was the other way's one try, and the waits
        // stay short.)
        self.wait = if self.failures == 1 || self.absences > 0 { LEFT_ALONE } else { (self.wait * 2).min(LEFT_ALONE_MOST) };
        self.until = Some(now + self.wait);
        self.absences = 0;
        self.way = way.other();
    }

    /// It is listed and not there (switched off, or an empty place on an adapter): the log says
    /// so once, and it is tried again soon. The same way, but for one try the other way now and
    /// then while no remote has been read here (see [`ABSENT_BEFORE_OTHER_WAY`]).
    fn absent(&mut self, why: &str, now: Instant) {
        if !self.told_absent {
            self.told_absent = true;
            say(format_args!("a device listed as a Wii Remote is not there now ({why}): it is tried again every {} seconds", LEFT_ALONE.as_secs()));
        }
        self.absences += 1;
        if !self.proven && self.absences % ABSENT_BEFORE_OTHER_WAY == 0 {
            self.way = self.way.other();
        }
        self.until = Some(now + LEFT_ALONE);
    }
}

/// Where the devices with a remote's numbers are listed.
struct Lists {
    /// SDL's list is the one to ask: always where the system's own cannot be asked without
    /// opening devices, and on Windows once SDL's has named a remote that the system's left out.
    sdl: bool,
    /// When SDL's was last asked while the system's own named none.
    #[cfg(windows)]
    asked_sdl: Option<Instant>,
    /// On macOS, the remotes the Bluetooth thread has connected, listed before SDL's.
    #[cfg(target_os = "macos")]
    bluetooth: Option<super::darwin::Bluetooth>,
}

impl Lists {
    fn new() -> Lists {
        Lists {
            sdl: !cfg!(windows),
            #[cfg(windows)]
            asked_sdl: None,
            #[cfg(target_os = "macos")]
            bluetooth: None,
        }
    }

    /// The paths of the devices listed with a remote's numbers. On Windows they are in the
    /// system's list of input devices, which opens nothing to be read (that list is this
    /// port's choice, not Dolphin's, and has not been seen to name a real remote: so SDL's,
    /// which opens every HID device for a moment, is asked now and then while the system's
    /// names none, and is the one asked from then on if it names one). On macOS the remotes
    /// the Bluetooth thread has connected come first, and it is told that `want` more are
    /// wanted; SDL's list follows, for a remote the system has connected as a HID device.
    fn paths(&mut self, hid: Option<&Hid>, now: Instant, #[cfg_attr(not(target_os = "macos"), expect(unused_variables))] want: usize) -> Vec<CString> {
        let from_sdl = || hid.map_or_else(Vec::new, |hid| hid.list(VENDOR).into_iter().filter(|(_, product)| PRODUCTS.contains(product)).map(|(path, _)| path).collect::<Vec<_>>());
        #[cfg(target_os = "macos")]
        if let Some(bluetooth) = &self.bluetooth {
            let mut paths = bluetooth.paths(want);
            paths.extend(from_sdl());
            return paths;
        }
        if self.sdl {
            return from_sdl();
        }
        #[cfg(windows)]
        {
            let own = super::own::hid_devices().map(|devices| devices.into_iter().filter(|(vendor, product, _)| *vendor == VENDOR && PRODUCTS.contains(product)).map(|(_, _, path)| path).collect::<Vec<_>>());
            if let Some(paths) = own.filter(|paths| !paths.is_empty()) {
                return paths;
            }
            if self.asked_sdl.is_none_or(|at| now.duration_since(at) >= ASK_SDL) {
                self.asked_sdl = Some(now);
                let paths = from_sdl();
                if !paths.is_empty() {
                    say(format_args!("SDL lists a device with a Wii Remote's numbers that Windows' list of input devices does not: SDL's list is used from now on"));
                    self.sdl = true;
                }
                return paths;
            }
        }
        // (Elsewhere SDL's list was returned above: `sdl` is always set there.)
        #[cfg(not(windows))]
        let _ = now;
        Vec::new()
    }
}

fn run(shared: &Mutex<Shared>) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut lists = Lists::new();
    #[cfg(target_os = "macos")]
    {
        lists.bluetooth = super::darwin::Bluetooth::start().map_err(|why| say(format_args!("real Wii Remotes are not looked for through Bluetooth: {why}"))).ok();
    }
    let hid = match Hid::load() {
        Ok(hid) => Some(hid),
        // (On Windows the remotes are read without SDL, which is only the second way there.)
        Err(why) if cfg!(windows) => {
            say(format_args!("real Wii Remotes are read with Windows' own calls only: {why}"));
            None
        }
        // (Nor is SDL the only way on macOS, where the Bluetooth thread runs.)
        #[cfg(target_os = "macos")]
        Err(why) if lists.bluetooth.is_some() => {
            say(format_args!("real Wii Remotes are read through Bluetooth only: {why}"));
            None
        }
        Err(why) => {
            say(format_args!("real Wii Remotes are not read: {why}"));
            lock(shared).problem = Some(why);
            return;
        }
    };
    let hid = hid.as_ref();
    say(format_args!("real Wii Remotes are looked for"));
    let mut open: Vec<Open> = Vec::new();
    // The devices last listed, and the way each remote that was read was read (kept when it
    // leaves the list, for when it is back).
    let mut known: Vec<Known> = Vec::new();
    let mut proven: Vec<(CString, Way)> = Vec::new();
    let mut told_listed = 0;
    let mut looked: Option<Instant> = None;
    loop {
        let now = Instant::now();
        // The gamepad readers leave a remote alone only while it is read here (one that this
        // thread cannot open, or that does not answer it, stays whatever else the system makes
        // of it).
        set_reading(open.iter().any(|remote| remote.read));
        let (stop, wanted) = {
            let shared = lock(shared);
            (shared.stop, 1 + shared.second as usize)
        };
        // Let go of every remote at the end, and of the second player's when that player has
        // none any more.
        let mut kept = Vec::new();
        for remote in open.drain(..) {
            if stop || remote.slot >= wanted {
                lock(shared).sessions[remote.slot] = None;
                remote.close(hid);
            } else {
                kept.push(remote);
            }
        }
        open = kept;
        if stop {
            set_reading(false);
            return;
        }
        if open.len() < wanted && looked.is_none_or(|at| now.duration_since(at) >= LOOK) {
            looked = Some(now);
            let paths = lists.paths(hid, now, wanted - open.len());
            if paths.len() != told_listed {
                told_listed = paths.len();
                say(format_args!("{} device(s) listed with a Wii Remote's numbers", paths.len()));
            }
            known.retain(|device| paths.contains(&device.path));
            for path in paths {
                if known.iter().all(|device| device.path != path) {
                    let before = proven.iter().find(|(known, _)| *known == path).map(|(_, way)| *way);
                    known.push(Known::new(path, before));
                }
            }
            for device in known.iter_mut() {
                if open.len() >= wanted {
                    break;
                }
                if open.iter().any(|remote| remote.path == device.path) || device.until.is_some_and(|until| now < until) {
                    continue;
                }
                let Some(slot) = (0..wanted).find(|slot| open.iter().all(|remote| remote.slot != *slot)) else { break };
                // (Without SDL, one listed for SDL is tried the first way: on Windows, the
                // system's own.)
                let way = if hid.is_none() && device.way == Way::Sdl { Way::FIRST } else { device.way };
                let line = match way {
                    #[cfg(windows)]
                    Way::Own => super::own::Device::open(&device.path).map(Line::Own).map_err(|code| format!("it could not be opened, Windows error {code}")),
                    #[cfg(target_os = "macos")]
                    Way::Bluetooth => match &lists.bluetooth {
                        Some(bluetooth) => bluetooth.open(&device.path).map(Line::Bluetooth).map_err(|why| format!("it could not be taken, {why}")),
                        None => Err(String::from("it could not be taken: the Bluetooth thread is not there")),
                    },
                    Way::Sdl => match hid {
                        Some(hid) => hid.open(&device.path).map(Line::Sdl).ok_or_else(|| format!("it could not be opened, SDL: {}", hid.error())),
                        None => Err(String::from("it could not be opened: SDL is not there")),
                    },
                };
                match line {
                    Ok(line) => {
                        lock(shared).sessions[slot] = Some(Session::new(slot, now));
                        open.push(Open { path: device.path.clone(), line, way, slot, read: false, unsent: false });
                    }
                    Err(why) => device.failed(way, &why, now),
                }
            }
        }
        if open.is_empty() {
            lock(shared).orders += 1;
            std::thread::sleep(IDLE);
            continue;
        }
        let wait = WAIT_MS / open.len() as i32;
        // The remotes that are let go of this time round, and why; no reason for one that
        // answered and is no remote.
        let mut gone: Vec<(usize, Option<Failure>)> = Vec::new();
        for (index, remote) in open.iter_mut().enumerate() {
            let (reports, config) = {
                let mut shared = lock(shared);
                let motor = shared.motors[remote.slot] && shared.taken.elapsed() < STALE;
                let config = shared.config;
                let speakers = shared.speakers;
                let reports = shared.sessions[remote.slot].as_mut().map_or_else(Vec::new, |session| {
                    session.speaker(speakers && remote.read);
                    let mut reports = session.poll(now, motor);
                    if let Some(packet) = super::speaker::poll(remote.slot, speakers && remote.read && session.speaker_ready && session.ready(now), motor, now) {
                        reports.push(packet);
                    }
                    reports
                });
                (reports, config)
            };
            let mut failed = remote.send(hid, &reports).err().map(|f| Failure { why: format!("a report could not be sent to it, {}", f.why), ..f });
            let mut report = [0u8; 64];
            let mut wait = wait;
            for _ in 0..MOST_REPORTS {
                match remote.read(hid, &mut report, wait) {
                    Ok(0) => break,
                    Ok(length) => {
                        if let Some(session) = lock(shared).sessions[remote.slot].as_mut() {
                            session.heard(&report[..length.min(report.len())], Instant::now(), &config);
                        }
                    }
                    Err(f) => {
                        failed.get_or_insert(Failure { why: format!("it could not be read, {}", f.why), ..f });
                        break;
                    }
                }
                wait = 0;
            }
            let after = Instant::now();
            let shared = lock(shared);
            let Some(session) = shared.sessions[remote.slot].as_ref() else { continue };
            if session.not_a_remote() {
                gone.push((index, None));
            } else if let Some(failure) = failed {
                gone.push((index, Some(failure)));
            } else if session.gone(after) {
                gone.push((index, Some(Failure { why: String::from(session.silence()), not_there: false })));
            } else if let Some(info) = session.info(after).filter(|_| !remote.read) {
                remote.read = true;
                // It answers: this is the way for it, and should it go, it is tried again soon.
                if let Some(device) = known.iter_mut().find(|device| device.path == remote.path) {
                    (device.way, device.proven, device.failures, device.absences, device.told_absent, device.until) = (remote.way, true, 0, 0, false, None);
                }
                proven.retain(|(path, _)| *path != remote.path);
                proven.push((remote.path.clone(), remote.way));
                say(format_args!("real Wii Remote {}{} is read ({})", remote.slot + 1, if info.nunchuk { " with a Nunchuk" } else { "" }, remote.way.words()));
            }
        }
        for (index, failure) in gone.into_iter().rev() {
            let remote = open.remove(index);
            let after = Instant::now();
            lock(shared).sessions[remote.slot] = None;
            if remote.read {
                say(format_args!("real Wii Remote {} is gone: {}", remote.slot + 1, failure.as_ref().map_or("it is no remote any more", |failure| failure.why.as_str())));
            }
            if let Some(device) = known.iter_mut().find(|device| device.path == remote.path) {
                match failure {
                    None => device.no_remote(after),
                    // (The log has said that it is gone: nothing more until it is read again.)
                    Some(_) if remote.read => (device.failures, device.absences, device.told_absent, device.wait, device.until) = (0, 0, true, LEFT_ALONE, Some(after + LEFT_ALONE)),
                    Some(failure) if failure.not_there => device.absent(&failure.why, after),
                    Some(failure) => device.failed(remote.way, &failure.why, after),
                }
            }
            remote.close(hid);
            // Look again soon: it may be back, or another may take its place.
            looked = None;
        }
        lock(shared).orders += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_that_does_not_answer_is_tried_the_other_way_and_less_and_less_often() {
        let now = Instant::now();
        let mut device = Known::new(c"a remote".to_owned(), None);
        assert_eq!((device.way, device.until), (Way::FIRST, None));
        // It does not answer: left alone a little, and asked the other way next.
        device.failed(device.way, "it did not answer", now);
        assert_eq!((device.way, device.until, device.failures), (Way::FIRST.other(), Some(now + LEFT_ALONE), 1));
        // And again and again: the ways in turn, each wait twice the last up to the most.
        let mut tried = vec![(device.way, device.wait)];
        for _ in 0..5 {
            device.failed(device.way, "it did not answer", now);
            tried.push((device.way, device.wait));
        }
        let (first, other) = (Way::FIRST, Way::FIRST.other());
        assert_eq!(tried.iter().map(|(way, _)| *way).collect::<Vec<_>>(), [other, first, other, first, other, first]);
        assert_eq!(tried.iter().map(|(_, wait)| wait.as_secs()).collect::<Vec<_>>(), [2, 4, 8, 16, 30, 30]);
        // One that answers and is no remote is left alone for long, and keeps its way.
        let way = device.way;
        device.no_remote(now);
        assert_eq!((device.until, device.way), (Some(now + NOT_A_REMOTE), way));
        // Read one way, that way is its way whatever happens later, and it is tried again soon
        // however often it does not answer: it is switched off, and may be switched on.
        (device.way, device.proven) = (other, true);
        for _ in 0..20 {
            device.failed(other, "it has stopped reporting", now);
        }
        assert_eq!((device.way, device.until), (other, Some(now + LEFT_ALONE)));
        // A remote that left the list and is back in it starts the way it was read before.
        let back = Known::new(c"a remote".to_owned(), Some(other));
        assert!(back.way == other && back.proven);
    }

    #[test]
    fn a_remote_that_is_listed_and_not_there_is_tried_again_soon_the_same_way() {
        let now = Instant::now();
        let mut device = Known::new(c"a remote".to_owned(), None);
        // Listed and not there: tried again soon, the same way, four times.
        for _ in 0..4 {
            device.absent("Windows error 995", now);
            assert_eq!((device.way, device.failures, device.until), (Way::FIRST, 0, Some(now + LEFT_ALONE)));
        }
        assert!(device.told_absent && !device.proven);
        // The fifth time the other way gets one try, in case "not there" was the system's word
        // for a remote sent to the wrong way; when that fails too it is the first way's turn
        // again, as soon as before.
        device.absent("Windows error 995", now);
        assert_eq!(device.way, Way::FIRST.other());
        device.failed(device.way, "a report could not be sent to it", now);
        assert_eq!((device.way, device.until, device.absences), (Way::FIRST, Some(now + LEFT_ALONE), 0));
        // For as long as that goes on the waits stay short: a remote switched on is found soon.
        for _ in 0..40 {
            device.absent("Windows error 995", now);
            if device.way != Way::FIRST {
                device.failed(device.way, "a report could not be sent to it", now);
            }
            assert_eq!(device.until, Some(now + LEFT_ALONE));
        }
        // One that was read before is tried its own way only.
        let mut read_before = Known::new(c"a remote".to_owned(), Some(Way::FIRST));
        for _ in 0..12 {
            read_before.absent("Windows error 995", now);
        }
        assert_eq!(read_before.way, Way::FIRST);
    }
}
