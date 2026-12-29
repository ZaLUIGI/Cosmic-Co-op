//! Finding, reading and sending to a Wii Remote on macOS with the system's own Bluetooth calls
//! (IOBluetooth), as Dolphin's macOS build does (its `WiimoteReal/IOdarwin.mm`).
//!
//! A remote is not a HID device that SDL can list on macOS unless the system itself has
//! connected it as one. Dolphin does not wait for that: it searches for Bluetooth devices
//! named as remotes, opens a connection to one and opens the two channels of a HID device
//! itself, the control channel (PSM 0x11) and the interrupt channel (PSM 0x13). The reports
//! then go both ways on the interrupt channel with the byte of a Bluetooth HID transaction in
//! front, the byte a HID handle hides: 0xA2 (data, output) on each report sent to the remote,
//! 0xA1 (data, input) on each one from it. That is what is done here. A remote the system has
//! connected as a HID device of its own is left to SDL's list, which the reader thread asks as
//! well (`link.rs`).
//!
//! IOBluetooth tells of a search's end, of a connection's opening and of every packet that
//! comes on the run loop of the thread that started each, so one thread of this file's own
//! does all of it: it runs its run loop a few milliseconds at a time and, between, carries out
//! what the reader thread asked (look for remotes, send a report, let go of one), which comes
//! through a channel. What comes from a remote goes to the reader thread through a channel of
//! that remote's own, which [`Device::read`] waits on for as long as the reader thread says: so
//! the reader thread polls a remote here as it polls one anywhere else. A remote is listed for
//! the reader thread only once both its channels are open, so that its session starts with a
//! remote that can answer.
//!
//! While the reader thread wants a remote, the paired devices named as remotes are tried (one
//! that does not answer, as one switched off does not, is tried less and less often), and a
//! search of two seconds runs every few seconds, less often while a remote is connected (a
//! search takes the radio's time from it). A search finds a remote while its four lights blink
//! after 1 and 2 are pressed together, or the red button under its battery cover.
//!
//! macOS ends a program that uses Bluetooth without a reason for it in its app's `Info.plist`
//! (`NSBluetoothAlwaysUsageDescription`), so this way is tried only where the program's own
//! bundle has one (`FaceShip.app`, written by `tools/sb4/src/bundle.rs`), or where
//! `SB4_WII_BLUETOOTH=1` says to try anyway: a program run from a terminal is judged by the
//! terminal's app, which may have none.
//!
//! Nothing here has been tried with a real remote. The log (`[input] Bluetooth: ...` lines)
//! says how far each try gets: a search started and ended, a remote found, a connection opened
//! or the system's code for why not, each channel opened or not, the first report read.

#![cfg_attr(test, allow(dead_code))]

use super::link::say;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{ClassType, DeclaredClass, class, declare_class, msg_send, msg_send_id, mutability};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The names a remote gives itself: the first one and the later one, also the Wii Remote Plus.
/// (Dolphin's list, without the Balance Board's, which is not read.)
pub const NAMES: [&str; 2] = ["Nintendo RVL-CNT-01", "Nintendo RVL-CNT-01-TR"];

/// What a remote's path starts with, before its address: no path in SDL's list does.
const PREFIX: &str = "bluetooth ";

/// The byte in front of each report on the Bluetooth link: a HID transaction of the kind DATA
/// (0xA0) with the report's direction, output (2) or input (1).
const OUTPUT: u8 = 0xA2;
const INPUT: u8 = 0xA1;

/// The two channels of a Bluetooth HID device (`kBluetoothL2CAPPSMHIDControl`, `...Interrupt`).
const CONTROL: u16 = 0x11;
const INTERRUPT: u16 = 0x13;

/// How long the run loop is run at a time, in seconds: the longest a report the reader thread
/// sends waits before it goes.
const SLICE: f64 = 0.004;
/// How long the thread waits for an order while nothing of IOBluetooth's is under way.
const IDLE: Duration = Duration::from_millis(20);
/// For how long one call of the reader thread for remotes keeps them looked for: it calls
/// every two seconds while it wants one.
const LOOKING: Duration = Duration::from_secs(5);
/// A search's length, in seconds (Dolphin's), and the time between two searches, longer while
/// a remote is connected.
const SEARCH_SECONDS: u8 = 2;
const SEARCH_GAP: Duration = Duration::from_secs(3);
const SEARCH_GAP_CONNECTED: Duration = Duration::from_secs(10);
/// How often the paired devices are gone through.
const PAIRED_EVERY: Duration = Duration::from_secs(2);
/// A connection that has not opened by then is given up.
const CONNECT_WITHIN: Duration = Duration::from_secs(15);
/// How long a remote whose connection would not open is left alone: this long the first time,
/// twice as long each time after, up to the most.
const LEFT_ALONE: Duration = Duration::from_secs(2);
const LEFT_ALONE_MOST: Duration = Duration::from_secs(30);
/// How many failed connections in a row to one remote the log tells of: a paired remote that
/// is switched off is tried now and then for as long as remotes are looked for, without a line
/// each time.
const TOLD_FAILURES: u32 = 4;
/// How many reports wait for the reader thread at most: more are dropped.
const HEARD_ROOM: usize = 256;
/// The longest packet taken from a channel (a remote's longest report is 22 bytes and its 0xA1).
const LONGEST_PACKET: usize = 64;
/// How many reports sent are kept until the system says it has passed them on.
const MOST_WRITES_HELD: usize = 64;
/// The key of `Info.plist` that says why the app uses Bluetooth.
const WHY_KEY: &CStr = c"NSBluetoothAlwaysUsageDescription";
/// Set to 1, the Bluetooth way is tried without that key.
const ANYWAY: &str = "SB4_WII_BLUETOOTH";

// The classes are looked up by name when they are used, which needs the framework loaded.
#[link(name = "IOBluetooth", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source_handled: u8) -> i32;
}

/// `kCFRunLoopRunFinished`: the run loop has nothing to wait for.
const RUN_FINISHED: i32 = 1;

/// True for the name of a remote that is read.
pub fn is_remote_name(name: &str) -> bool {
    NAMES.contains(&name)
}

/// A report for the remote, its number first, as it goes on the interrupt channel.
pub fn framed(report: &[u8]) -> Box<[u8]> {
    std::iter::once(OUTPUT).chain(report.iter().copied()).collect()
}

/// The report in a packet from the remote, its number first; `None` for a packet that is not
/// an input report (as a handshake on the control channel is not).
pub fn unframed(packet: &[u8]) -> Option<&[u8]> {
    match packet {
        [INPUT, report @ ..] if !report.is_empty() => Some(report),
        _ => None,
    }
}

/// The path the reader thread knows a remote by.
fn path_of(address: &str) -> CString {
    // (An address has no zero byte in it; one that had would be cut there.)
    CString::new(format!("{PREFIX}{address}")).unwrap_or_else(|e| {
        let at = e.nul_position();
        CString::new(e.into_vec()[..at].to_vec()).unwrap_or_default()
    })
}

/// True for a path of this file's, as against one of SDL's list.
pub fn is_bluetooth(path: &CStr) -> bool {
    path.to_bytes().starts_with(PREFIX.as_bytes())
}

/// The system's code for why a call failed, in words for the log: an IOReturn (0xE00002..) by
/// its name, or a Bluetooth controller's error number, which a connection's end comes with.
pub fn words(code: i32) -> String {
    let name = match code as u32 {
        0xE000_02BC => "a general error",
        0xE000_02BE => "the system has run out of what it needs",
        0xE000_02C0 => "no such device",
        0xE000_02C1 => "not privileged",
        0xE000_02C2 => "a bad argument",
        0xE000_02C5 => "someone else has it (exclusive access)",
        0xE000_02C7 => "not supported",
        0xE000_02CD => "not open",
        0xE000_02D5 => "busy",
        0xE000_02D6 => "timed out",
        0xE000_02D7 => "offline",
        0xE000_02D8 => "not ready",
        0xE000_02D9 => "not attached",
        0xE000_02E2 => "not permitted",
        0xE000_02E3 => "no power (is Bluetooth switched off?)",
        0xE000_02EB => "aborted",
        0xE000_02ED => "not responding",
        0x03 => "the Bluetooth controller failed",
        0x04 => "page timeout: the remote did not answer",
        0x05 => "authentication failed",
        0x08 => "the connection timed out",
        0x0B => "a connection to it exists already",
        0x0E => "refused for security reasons",
        0x10 => "the host timed out",
        0x13 => "the remote ended the connection",
        0x16 => "ended by this computer",
        0x18 => "pairing is not allowed",
        _ => "",
    };
    match (code as u32, name) {
        (0x0000_0001..=0x0000_00FF, "") => format!("Bluetooth error {code}"),
        (0x0000_0001..=0x0000_00FF, name) => format!("Bluetooth error {code} ({name})"),
        (code, "") => format!("IOReturn 0x{code:08x}"),
        (code, name) => format!("IOReturn 0x{code:08x} ({name})"),
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the reader thread asks of the Bluetooth thread.
enum Order {
    /// Look for remotes, while it wants this many more.
    Look { want: usize },
    /// Send the remote of this connection a report, already framed.
    Send { id: u64, packet: Box<[u8]> },
    /// Let go of the remote of this connection.
    Close { id: u64 },
    Quit,
}

/// What comes for the reader thread from one remote.
enum Heard {
    /// A report, its number first.
    Report(Vec<u8>),
    /// It cannot be read any more, and why; and whether that means it is not there.
    Lost { why: String, not_there: bool },
}

/// A remote whose channels are open, as the reader thread sees it: its path, which connection
/// it is, and what it reports until the reader thread takes it.
struct Listed {
    path: CString,
    id: u64,
    heard: Option<Receiver<Heard>>,
}

/// The Bluetooth thread, for the reader thread: from when it is made until it is dropped.
pub struct Bluetooth {
    orders: Sender<Order>,
    listed: Arc<Mutex<Vec<Listed>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Bluetooth {
    /// Starts the thread, unless macOS would end the program at its first call (see the top of
    /// this file); why not, if not.
    pub fn start() -> Result<Bluetooth, String> {
        let anyway = std::env::var(ANYWAY).is_ok_and(|value| value.trim() == "1");
        if !anyway && !app_says_why() {
            return Err(format!(
                "this program is not run from FaceShip.app, whose Info.plist says why it uses Bluetooth (macOS ends a program that uses it without saying why); {ANYWAY}=1 tries anyway"
            ));
        }
        let (orders, theirs) = mpsc::channel();
        let listed = Arc::new(Mutex::new(Vec::new()));
        let shared = listed.clone();
        let thread = std::thread::Builder::new().name("sb4-wii-bluetooth".into()).spawn(move || serve(&theirs, shared)).map_err(|e| format!("its thread would not start: {e}"))?;
        Ok(Bluetooth { orders, listed, thread: Some(thread) })
    }

    /// The paths of the remotes whose channels are open (read or not yet), and the thread is
    /// told to look for more while `want` more are wanted.
    pub fn paths(&self, want: usize) -> Vec<CString> {
        let _ = self.orders.send(Order::Look { want });
        lock(&self.listed).iter().map(|listed| listed.path.clone()).collect()
    }

    /// Takes the remote at `path` to be read.
    pub fn open(&self, path: &CStr) -> Result<Device, String> {
        let mut listed = lock(&self.listed);
        let Some(remote) = listed.iter_mut().find(|listed| listed.path.as_c_str() == path) else {
            return Err(String::from("its Bluetooth connection has closed"));
        };
        let heard = remote.heard.take().ok_or_else(|| String::from("it is read already"))?;
        // (None more is wanted until the reader says so at its next look: left as it was for the
        // seconds a look lasts, another paired remote was connected, or a search begun, for a
        // remote already taken.)
        let _ = self.orders.send(Order::Look { want: 0 });
        Ok(Device { id: remote.id, orders: self.orders.clone(), heard })
    }
}

impl Drop for Bluetooth {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A remote the reader thread reads: it is let go of when this is dropped.
pub struct Device {
    id: u64,
    orders: Sender<Order>,
    heard: Receiver<Heard>,
}

impl Device {
    /// Sends the remote one report, its number first. (It is sent a moment later, by the
    /// Bluetooth thread: should it fail, the next read says so.)
    pub fn write(&self, report: &[u8]) -> Result<(), String> {
        self.orders.send(Order::Send { id: self.id, packet: framed(report) }).map_err(|_| String::from("the Bluetooth thread has stopped"))
    }

    /// Waits up to `wait` milliseconds for a report from the remote: its length, 0 when none
    /// came. Why not, and whether that means the remote is not there, when it cannot be read.
    pub fn read(&mut self, report: &mut [u8], wait: i32) -> Result<usize, (String, bool)> {
        let heard = if wait <= 0 {
            self.heard.try_recv().map_err(|e| e == TryRecvError::Disconnected)
        } else {
            self.heard.recv_timeout(Duration::from_millis(wait as u64)).map_err(|e| e == RecvTimeoutError::Disconnected)
        };
        match heard {
            Ok(Heard::Report(bytes)) => {
                let length = bytes.len().min(report.len());
                report[..length].copy_from_slice(&bytes[..length]);
                Ok(length)
            }
            Ok(Heard::Lost { why, not_there }) => Err((why, not_there)),
            Err(false) => Ok(0),
            Err(true) => Err((String::from("its Bluetooth connection has closed"), true)),
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Close { id: self.id });
    }
}

/// True when the program's own bundle says why it uses Bluetooth.
fn app_says_why() -> bool {
    // SAFETY: class methods and a lookup of Foundation's, each returning an object or nil.
    unsafe {
        let bundle: Option<Retained<AnyObject>> = msg_send_id![class!(NSBundle), mainBundle];
        let key: Option<Retained<AnyObject>> = msg_send_id![class!(NSString), stringWithUTF8String: WHY_KEY.as_ptr()];
        let (Some(bundle), Some(key)) = (bundle, key) else { return false };
        let why: Option<Retained<AnyObject>> = msg_send_id![&*bundle, objectForInfoDictionaryKey: &*key];
        why.is_some()
    }
}

/// An `NSString`'s text.
fn text(string: Option<Retained<AnyObject>>) -> Option<String> {
    let string = string?;
    // SAFETY: `string` is an NSString; its UTF-8 lives as long as it does, and is copied here.
    let utf8: *const c_char = unsafe { msg_send![&*string, UTF8String] };
    (!utf8.is_null()).then(|| unsafe { CStr::from_ptr(utf8) }.to_string_lossy().into_owned())
}

/// What an `NSArray` holds.
fn objects(array: Option<Retained<AnyObject>>) -> Vec<Retained<AnyObject>> {
    let Some(array) = array else { return Vec::new() };
    // SAFETY: `array` is an NSArray; each index asked is below its count.
    unsafe {
        let count: usize = msg_send![&*array, count];
        (0..count).filter_map(|index| msg_send_id![&*array, objectAtIndex: index]).collect()
    }
}

/// A device's name and address.
fn name_and_address(device: &AnyObject) -> (Option<String>, String) {
    // SAFETY: `device` is an IOBluetoothDevice; both are property reads.
    unsafe {
        let name = text(msg_send_id![device, name]);
        let address = text(msg_send_id![device, addressString]).unwrap_or_else(|| String::from("an unknown address"));
        (name, address)
    }
}

/// What IOBluetooth told the delegate, taken in after the run loop has run.
enum Called {
    SearchDone { error: i32, aborted: bool },
    Connected { device: Retained<AnyObject>, status: i32 },
    Data { channel: Retained<AnyObject>, packet: Vec<u8> },
    Closed { channel: Retained<AnyObject> },
    Written { channel: Retained<AnyObject>, refcon: usize, status: i32 },
}

/// Retains an object IOBluetooth passed to the delegate, to be looked at after the call.
fn kept(object: *mut AnyObject) -> Option<Retained<AnyObject>> {
    // SAFETY: the object is alive for the length of the call it was passed to.
    unsafe { Retained::retain(object) }
}

declare_class!(
    /// The one object IOBluetooth tells what happened: the delegate of a search, the target of
    /// a connection's opening and the delegate of both channels of every remote. It only writes
    /// down what it was told (and nothing that is told it can unwind into IOBluetooth).
    struct Delegate;

    // SAFETY: NSObject has no rules for subclasses; the ivars are touched on one thread only;
    // there is no `Drop`.
    unsafe impl ClassType for Delegate {
        type Super = NSObject;
        type Mutability = mutability::InteriorMutable;
        const NAME: &'static str = "SB4WiiRemoteBluetoothDelegate";
    }

    impl DeclaredClass for Delegate {
        type Ivars = RefCell<Vec<Called>>;
    }

    // SAFETY: each method's arguments are as the IOBluetooth headers declare them (and as the
    // test `the_calls_are_the_systems_own` checks against the framework itself).
    unsafe impl Delegate {
        #[method(deviceInquiryComplete:error:aborted:)]
        fn search_done(&self, _search: *mut AnyObject, error: i32, aborted: Bool) {
            self.called(Called::SearchDone { error, aborted: aborted.as_bool() });
        }

        #[method(connectionComplete:status:)]
        fn connected(&self, device: *mut AnyObject, status: i32) {
            if let Some(device) = kept(device) {
                self.called(Called::Connected { device, status });
            }
        }

        #[method(l2capChannelData:data:length:)]
        fn data(&self, channel: *mut AnyObject, data: *mut c_void, length: usize) {
            let packet = if data.is_null() {
                Vec::new()
            } else {
                // SAFETY: IOBluetooth passes `length` bytes at `data`, alive for the call.
                unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length.min(LONGEST_PACKET)) }.to_vec()
            };
            if let Some(channel) = kept(channel) {
                self.called(Called::Data { channel, packet });
            }
        }

        #[method(l2capChannelClosed:)]
        fn closed(&self, channel: *mut AnyObject) {
            if let Some(channel) = kept(channel) {
                self.called(Called::Closed { channel });
            }
        }

        #[method(l2capChannelWriteComplete:refcon:status:)]
        fn written(&self, channel: *mut AnyObject, refcon: *mut c_void, status: i32) {
            if let Some(channel) = kept(channel) {
                self.called(Called::Written { channel, refcon: refcon as usize, status });
            }
        }
    }
);

impl Delegate {
    fn new() -> Retained<Delegate> {
        let this = Delegate::alloc().set_ivars(RefCell::new(Vec::new()));
        // SAFETY: NSObject's `init`.
        unsafe { msg_send_id![super(this), init] }
    }

    fn called(&self, call: Called) {
        // (The list is never held across a call to IOBluetooth, so it is free here.)
        if let Ok(mut calls) = self.ivars().try_borrow_mut() {
            calls.push(call);
        }
    }

    fn take(&self) -> Vec<Called> {
        std::mem::take(&mut *self.ivars().borrow_mut())
    }
}

/// One remote the Bluetooth thread is connecting or has connected.
struct Remote {
    /// Which connection this is: a remote let go of and connected again is another.
    id: u64,
    address: String,
    name: String,
    device: Retained<AnyObject>,
    /// When the connection was begun.
    since: Instant,
    control: Option<Retained<AnyObject>>,
    interrupt: Option<Retained<AnyObject>>,
    /// Where its reports go, once both channels are open.
    heard: Option<SyncSender<Heard>>,
    /// The log has said that its first report was read, or that a packet was passed over.
    told_read: bool,
    told_odd: bool,
    /// The reports sent that the system may still be reading, by their number.
    writes: VecDeque<(usize, Box<[u8]>)>,
    written: usize,
}

impl Remote {
    fn new(id: u64, address: String, name: String, device: Retained<AnyObject>, now: Instant) -> Remote {
        Remote { id, address, name, device, since: now, control: None, interrupt: None, heard: None, told_read: false, told_odd: false, writes: VecDeque::new(), written: 0 }
    }

    fn ready(&self) -> bool {
        self.heard.is_some()
    }

    /// Which of its channels `channel` is, if either.
    fn channel(&self, channel: &AnyObject) -> Option<&'static str> {
        let is = |own: &Option<Retained<AnyObject>>| own.as_deref().is_some_and(|own| std::ptr::eq(own, channel));
        if is(&self.interrupt) {
            Some("interrupt")
        } else if is(&self.control) {
            Some("control")
        } else {
            None
        }
    }

    /// Closes its channels and its connection.
    fn close(&self) {
        // SAFETY: IOBluetooth's own objects (or, in the tests, objects that answer the same).
        unsafe {
            for channel in [&self.interrupt, &self.control].into_iter().flatten() {
                let _: i32 = msg_send![&**channel, closeChannel];
            }
            let _: i32 = msg_send![&*self.device, closeConnection];
        }
    }
}

/// An address whose connection would not open, and until when it is left alone.
struct LeftAlone {
    address: String,
    until: Instant,
    wait: Duration,
    /// How many tries in a row have failed.
    failures: u32,
}

/// What the log has said already, so that a search every few seconds is not a line each time.
#[derive(Default)]
struct Told {
    searching: bool,
    searched: bool,
    search_codes: Vec<i32>,
    paired: Option<usize>,
    no_controller: bool,
    switched_off: bool,
    the_systems: Vec<String>,
}

/// The Bluetooth thread's own state: everything of IOBluetooth's is in here.
struct Hub {
    delegate: Retained<Delegate>,
    listed: Arc<Mutex<Vec<Listed>>>,
    remotes: Vec<Remote>,
    left: Vec<LeftAlone>,
    search: Option<Retained<AnyObject>>,
    /// When the last search ended (or would not start), and the paired devices were last gone
    /// through.
    searched: Option<Instant>,
    paired: Option<Instant>,
    /// Until when remotes are looked for, and how many more the reader thread wants.
    looking: Option<Instant>,
    want: usize,
    next_id: u64,
    told: Told,
}

/// The Bluetooth thread: runs the run loop in slices, and between them takes in what
/// IOBluetooth said and what the reader thread asked.
fn serve(orders: &Receiver<Order>, listed: Arc<Mutex<Vec<Listed>>>) {
    let mut hub = Hub::new(Delegate::new(), listed);
    say(format_args!("Bluetooth: Wii Remotes are looked for with macOS's own Bluetooth calls too (as Dolphin's macOS build does)"));
    loop {
        let quit = autoreleasepool(|_| {
            let now = Instant::now();
            loop {
                match orders.try_recv() {
                    Ok(order) => {
                        if !hub.order(order, now) {
                            return true;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return true,
                }
            }
            hub.tick(now);
            // While no remote is connected or connecting and no search runs, IOBluetooth has
            // nothing to tell, and the run loop is not run.
            let ran = if hub.remotes.is_empty() && hub.search.is_none() {
                RUN_FINISHED
            } else {
                // SAFETY: CoreFoundation's own mode, on this thread's run loop.
                unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, SLICE, 1) }
            };
            hub.calls(Instant::now());
            if ran == RUN_FINISHED {
                // Nothing of IOBluetooth's is under way: wait for the reader thread instead.
                // (An order ends the wait at once. With no look under way there is nothing to do
                // until one comes: a quarter of a second at a time, not fifty wakes a second for
                // as long as the game runs with no remote.)
                let wait = if hub.looking.is_some_and(|until| Instant::now() < until) { IDLE } else { Duration::from_millis(250) };
                match orders.recv_timeout(wait) {
                    Ok(order) => return !hub.order(order, Instant::now()),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return true,
                }
            }
            false
        });
        if quit {
            autoreleasepool(|_| hub.quit());
            // The delegate is kept for as long as the program runs: IOBluetooth holds it
            // without retaining it (as the target of a connection, as a search's delegate), and
            // should anything of it still be under way it is not to call a freed object.
            std::mem::forget(hub.delegate.clone());
            return;
        }
    }
}

impl Hub {
    fn new(delegate: Retained<Delegate>, listed: Arc<Mutex<Vec<Listed>>>) -> Hub {
        Hub { delegate, listed, remotes: Vec::new(), left: Vec::new(), search: None, searched: None, paired: None, looking: None, want: 0, next_id: 1, told: Told::default() }
    }

    /// Carries out an order of the reader thread's; false for the last.
    fn order(&mut self, order: Order, now: Instant) -> bool {
        match order {
            Order::Look { want } => (self.want, self.looking) = (want, Some(now + LOOKING)),
            Order::Send { id, packet } => self.send(id, packet),
            Order::Close { id } => {
                if let Some(index) = self.remotes.iter().position(|remote| remote.id == id) {
                    self.let_go(index, None);
                }
            }
            Order::Quit => return false,
        }
        true
    }

    /// Lets go of every remote and stops the search: the thread ends.
    fn quit(&mut self) {
        while !self.remotes.is_empty() {
            self.let_go(0, None);
        }
        if let Some(search) = self.search.take() {
            // SAFETY: an IOBluetoothDeviceInquiry.
            let _: i32 = unsafe { msg_send![&*search, stop] };
        }
    }

    /// How many remotes are connected and not yet taken by the reader thread, or connecting.
    fn waiting(&self) -> usize {
        let listed = lock(&self.listed).iter().filter(|listed| listed.heard.is_some()).count();
        listed + self.remotes.iter().filter(|remote| !remote.ready()).count()
    }

    /// Gives up connections that have not opened in time, and looks for remotes while the
    /// reader thread wants them.
    fn tick(&mut self, now: Instant) {
        if let Some(index) = self.remotes.iter().position(|remote| !remote.ready() && now.duration_since(remote.since) >= CONNECT_WITHIN) {
            self.failed(index, format!("the connection did not open within {} seconds", CONNECT_WITHIN.as_secs()), now);
        }
        if !self.looking.is_some_and(|until| now < until) || self.waiting() >= self.want {
            return;
        }
        let paired_due = self.paired.is_none_or(|at| now.duration_since(at) >= PAIRED_EVERY);
        let connecting = self.remotes.iter().any(|remote| !remote.ready());
        let gap = if self.remotes.iter().any(Remote::ready) { SEARCH_GAP_CONNECTED } else { SEARCH_GAP };
        let search_due = self.search.is_none() && !connecting && self.searched.is_none_or(|at| now.duration_since(at) >= gap);
        // (The controller is asked only when something is to be done: not at every slice.)
        if !(paired_due || search_due) || !self.powered() {
            if paired_due {
                self.paired = Some(now);
            }
            // (With Bluetooth off, the search is due again a gap on, like the paired remotes:
            // left due, the controller was asked whether it is on at every slice.)
            if search_due {
                self.searched = Some(now);
            }
            return;
        }
        if paired_due {
            self.paired = Some(now);
            self.try_paired(now);
        }
        if search_due && self.waiting() < self.want {
            self.start_search(now);
        }
    }

    /// True while the computer has Bluetooth and it is on; the log says so once when not.
    fn powered(&mut self) -> bool {
        // SAFETY: a class method returning the controller or nil, and a property read.
        let controller: Option<Retained<AnyObject>> = unsafe { msg_send_id![class!(IOBluetoothHostController), defaultController] };
        let Some(controller) = controller else {
            if !std::mem::replace(&mut self.told.no_controller, true) {
                say(format_args!("Bluetooth: this computer has no Bluetooth controller the system offers, so no remote is looked for this way"));
            }
            return false;
        };
        let power: i32 = unsafe { msg_send![&*controller, powerState] };
        if power == 0 {
            if !std::mem::replace(&mut self.told.switched_off, true) {
                say(format_args!("Bluetooth: Bluetooth is switched off: switch it on to have a remote found"));
            }
            return false;
        }
        self.told.switched_off = false;
        true
    }

    /// True while the remote at `address` is connected or connecting, or is left alone.
    fn busy_with(&self, address: &str, now: Instant) -> bool {
        self.remotes.iter().any(|remote| remote.address == address) || self.left.iter().any(|left| left.address == address && now < left.until)
    }

    /// Goes through the paired devices named as remotes, and connects to each not connected.
    fn try_paired(&mut self, now: Instant) {
        // SAFETY: a class method returning an NSArray of IOBluetoothDevices, or nil.
        let paired = objects(unsafe { msg_send_id![class!(IOBluetoothDevice), pairedDevices] });
        let remotes: Vec<(Retained<AnyObject>, String, String)> = paired
            .into_iter()
            .filter_map(|device| {
                let (name, address) = name_and_address(&device);
                name.filter(|name| is_remote_name(name)).map(|name| (device, name, address))
            })
            .collect();
        if self.told.paired != Some(remotes.len()) {
            self.told.paired = Some(remotes.len());
            say(format_args!("Bluetooth: {} paired device(s) named as Wii Remotes", remotes.len()));
        }
        for (device, name, address) in remotes {
            if self.waiting() >= self.want {
                break;
            }
            if self.busy_with(&address, now) {
                continue;
            }
            // SAFETY: a property read of an IOBluetoothDevice.
            let connected: Bool = unsafe { msg_send![&*device, isConnected] };
            if connected.as_bool() {
                // (Connected, and not by this thread: by the system, which then has its two
                // channels, as a HID device of its own.)
                if !self.told.the_systems.contains(&address) {
                    self.told.the_systems.push(address.clone());
                    say(format_args!("Bluetooth: the Wii Remote at {address} is connected by the system itself, as a HID device: it is read through SDL's list, not here"));
                }
                continue;
            }
            self.connect(device, address, name, "paired with this computer", now);
        }
    }

    fn start_search(&mut self, now: Instant) {
        // SAFETY: a class method returning a new search with the delegate, or nil; a property
        // set; and the search's start, which tells the delegate on this thread's run loop.
        unsafe {
            let search: Option<Retained<AnyObject>> = msg_send_id![class!(IOBluetoothDeviceInquiry), inquiryWithDelegate: &*self.delegate];
            let Some(search) = search else {
                self.searched = Some(now);
                return self.search_code(-1, "could not be made");
            };
            let _: () = msg_send![&*search, setInquiryLength: SEARCH_SECONDS];
            let started: i32 = msg_send![&*search, start];
            if started != 0 {
                self.searched = Some(now);
                return self.search_code(started, "could not be started");
            }
            self.search = Some(search);
        }
        if !std::mem::replace(&mut self.told.searching, true) {
            say(format_args!(
                "Bluetooth: a search for Wii Remotes has started ({SEARCH_SECONDS} s, again every few seconds while a remote is wanted): a remote is found while its lights blink after 1 and 2 are pressed together"
            ));
        }
    }

    /// The log says once of each code a search failed with.
    fn search_code(&mut self, code: i32, what: &str) {
        if !self.told.search_codes.contains(&code) {
            self.told.search_codes.push(code);
            let why = if code == -1 { String::from("the system gave no search") } else { words(code) };
            say(format_args!("Bluetooth: a search for Wii Remotes {what}: {why}"));
        }
    }

    /// The search has ended: each remote it found is connected to.
    fn search_done(&mut self, error: i32, aborted: bool, now: Instant) {
        let Some(search) = self.search.take() else { return };
        self.searched = Some(now);
        if error != 0 {
            self.search_code(error, "ended early");
        }
        // SAFETY: the search's list of what it found, an NSArray of IOBluetoothDevices.
        let found = objects(unsafe { msg_send_id![&*search, foundDevices] });
        let mut remotes = Vec::new();
        for device in &found {
            if let (Some(name), address) = name_and_address(device)
                && is_remote_name(&name)
            {
                remotes.push((device.clone(), name, address));
            }
        }
        if !std::mem::replace(&mut self.told.searched, true) || !remotes.is_empty() {
            let stopped = if aborted { ", stopped before its end" } else { "" };
            say(format_args!("Bluetooth: a search found {} device(s), {} of them named as Wii Remotes{stopped}", found.len(), remotes.len()));
        }
        for (device, name, address) in remotes {
            // (One left alone after connections that failed is not left alone now: it answers, for
            // the twenty seconds its lights blink.)
            if self.waiting() < self.want && !self.remotes.iter().any(|remote| remote.address == address) {
                if self.quiet(&address) {
                    say(format_args!("Bluetooth: {name} at {address} answers again: opening a connection"));
                }
                self.connect(device, address, name, "found by the search", now);
            }
        }
    }

    /// Begins a connection to a remote: it is opened by the system, which says when.
    fn connect(&mut self, device: Retained<AnyObject>, address: String, name: String, from: &str, now: Instant) {
        if !self.quiet(&address) {
            say(format_args!("Bluetooth: {name} at {address} ({from}): opening a connection"));
        }
        let id = self.next_id;
        self.next_id += 1;
        // SAFETY: a property read of an IOBluetoothDevice, and its connection's opening, which
        // tells the delegate on this thread's run loop.
        let (connected, opened) = unsafe {
            let connected: Bool = msg_send![&*device, isConnected];
            let opened: i32 = if connected.as_bool() { 0 } else { msg_send![&*device, openConnection: &*self.delegate] };
            (connected.as_bool(), opened)
        };
        self.remotes.push(Remote::new(id, address, name, device, now));
        let index = self.remotes.len() - 1;
        if opened != 0 {
            self.failed(index, format!("the connection could not be opened, {}", words(opened)), now);
        } else if connected {
            self.open_channels(index, now);
        }
    }

    /// The system says how the opening of a connection went.
    fn connected(&mut self, device: &AnyObject, status: i32, now: Instant) {
        // (The system's object for the device may not be the one it was asked with: they are
        // told apart as the system tells them apart.)
        // (Objective-C's own yes or no, which on an Intel Mac is not Rust's `bool`.)
        let same = |remote: &Remote| -> bool {
            // SAFETY: both are objects of IOBluetooth's, alive for this call.
            let equal: Bool = unsafe { msg_send![&*remote.device, isEqual: device] };
            equal.as_bool()
        };
        let Some(index) = self.remotes.iter().position(|remote| !remote.ready() && same(remote)) else { return };
        if status != 0 {
            return self.failed(index, format!("the connection could not be opened, {}", words(status)), now);
        }
        say(format_args!("Bluetooth: the connection to the Wii Remote at {} is open", self.remotes[index].address));
        self.open_channels(index, now);
    }

    /// Opens the remote's control and interrupt channels, as Dolphin does (each waited for),
    /// and hands it to the reader thread.
    fn open_channels(&mut self, index: usize, now: Instant) {
        for (psm, which) in [(CONTROL, "control"), (INTERRUPT, "interrupt")] {
            let mut channel: *mut AnyObject = std::ptr::null_mut();
            // SAFETY: the device's channel opening, which writes the channel where it is told
            // (Dolphin notes that it is to be retained, though the headers say it is already).
            let opened: i32 = unsafe { msg_send![&*self.remotes[index].device, openL2CAPChannelSync: &mut channel as *mut *mut AnyObject, withPSM: psm, delegate: &*self.delegate] };
            let channel = if opened == 0 { kept(channel) } else { None };
            let Some(channel) = channel else {
                let why = if opened == 0 { String::from("the system gave no channel") } else { words(opened) };
                return self.failed(index, format!("its {which} channel (PSM 0x{psm:02x}) could not be opened, {why}"), now);
            };
            say(format_args!("Bluetooth: the Wii Remote at {}: its {which} channel (PSM 0x{psm:02x}) is open", self.remotes[index].address));
            let remote = &mut self.remotes[index];
            if psm == CONTROL { remote.control = Some(channel) } else { remote.interrupt = Some(channel) };
        }
        self.hand_over(index);
    }

    /// Lists a remote with both channels open for the reader thread.
    fn hand_over(&mut self, index: usize) {
        let (sender, receiver) = mpsc::sync_channel(HEARD_ROOM);
        let remote = &mut self.remotes[index];
        remote.heard = Some(sender);
        self.left.retain(|left| left.address != remote.address);
        lock(&self.listed).push(Listed { path: path_of(&remote.address), id: remote.id, heard: Some(receiver) });
        say(format_args!("Bluetooth: the Wii Remote at {} ({}) is connected and handed to the reader", remote.address, remote.name));
    }

    /// A connection that would not open: it is closed, the log says why, and the remote is left
    /// alone for a while, longer each time.
    fn failed(&mut self, index: usize, why: String, now: Instant) {
        let remote = self.remotes.remove(index);
        remote.close();
        let failures = match self.left.iter_mut().find(|left| left.address == remote.address) {
            Some(left) => {
                left.wait = (left.wait * 2).min(LEFT_ALONE_MOST);
                left.until = now + left.wait;
                left.failures += 1;
                left.failures
            }
            None => {
                self.left.push(LeftAlone { address: remote.address.clone(), until: now + LEFT_ALONE, wait: LEFT_ALONE, failures: 1 });
                1
            }
        };
        if failures <= TOLD_FAILURES {
            let last = if failures == TOLD_FAILURES { "; it is tried again now and then, without a line each time" } else { "" };
            say(format_args!("Bluetooth: the Wii Remote at {}: {why}{last}", remote.address));
        }
    }

    /// True once the log has told of the remote at `address` failing as often as it tells.
    fn quiet(&self, address: &str) -> bool {
        self.left.iter().any(|left| left.address == address && left.failures >= TOLD_FAILURES)
    }

    /// Lets go of a remote: its reader is told why when there is a reason, and learns that it
    /// has gone in any case when what it was sent ends.
    fn let_go(&mut self, index: usize, lost: Option<(String, bool)>) {
        let remote = self.remotes.remove(index);
        if let (Some(heard), Some((why, not_there))) = (&remote.heard, lost) {
            let _ = heard.try_send(Heard::Lost { why, not_there });
        }
        lock(&self.listed).retain(|listed| listed.id != remote.id);
        remote.close();
    }

    /// Sends a framed report on the remote's interrupt channel.
    fn send(&mut self, id: u64, packet: Box<[u8]>) {
        // (One that has gone is not sent to: its reader learns that from its channel.)
        let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id && remote.ready()) else { return };
        let Some(channel) = remote.interrupt.as_ref() else { return };
        remote.written = remote.written.wrapping_add(1);
        let number = remote.written;
        // SAFETY: an IOBluetoothL2CAPChannel's write of `packet`, which is kept unchanged until
        // the system says it has passed it on (or many reports later).
        let status: i32 = unsafe { msg_send![&**channel, writeAsync: packet.as_ptr().cast_mut().cast::<c_void>(), length: packet.len() as u16, refcon: number as *mut c_void] };
        if status != 0 {
            if let Some(heard) = &remote.heard {
                let _ = heard.try_send(Heard::Lost { why: format!("a report could not be sent to it, {}", words(status)), not_there: false });
            }
            return;
        }
        remote.writes.push_back((number, packet));
        if remote.writes.len() > MOST_WRITES_HELD {
            remote.writes.pop_front();
        }
    }

    /// Takes in what IOBluetooth told the delegate.
    fn calls(&mut self, now: Instant) {
        for call in self.delegate.take() {
            match call {
                Called::SearchDone { error, aborted } => self.search_done(error, aborted, now),
                Called::Connected { device, status } => self.connected(&device, status, now),
                Called::Data { channel, packet } => self.data(&channel, &packet),
                Called::Closed { channel } => {
                    let Some((index, which)) = self.remotes.iter().enumerate().find_map(|(index, remote)| remote.channel(&channel).map(|which| (index, which))) else { continue };
                    say(format_args!("Bluetooth: the Wii Remote at {} closed its {which} channel (switched off, or out of reach)", self.remotes[index].address));
                    self.let_go(index, Some((format!("its Bluetooth {which} channel has closed"), true)));
                }
                Called::Written { channel, refcon, status } => {
                    let Some(remote) = self.remotes.iter_mut().find(|remote| remote.channel(&channel).is_some()) else { continue };
                    remote.writes.retain(|(number, _)| *number != refcon);
                    if status != 0
                        && let Some(heard) = &remote.heard
                    {
                        let _ = heard.try_send(Heard::Lost { why: format!("a report could not be sent to it, {}", words(status)), not_there: false });
                    }
                }
            }
        }
    }

    /// A packet from a remote: its report goes to the reader thread.
    fn data(&mut self, channel: &AnyObject, packet: &[u8]) {
        let Some(remote) = self.remotes.iter_mut().find(|remote| remote.channel(channel).is_some()) else { return };
        let Some(report) = unframed(packet) else {
            if !std::mem::replace(&mut remote.told_odd, true) {
                let first = packet.first().map_or(String::from("nothing"), |byte| format!("0x{byte:02x}"));
                say(format_args!("Bluetooth: the Wii Remote at {} sent a packet that is not an input report ({} byte(s), starting {first}): such packets are passed over", remote.address, packet.len()));
            }
            return;
        };
        let Some(heard) = &remote.heard else { return };
        if !std::mem::replace(&mut remote.told_read, true) {
            say(format_args!("Bluetooth: the first report from the Wii Remote at {} is read (report 0x{:02x}, {} bytes)", remote.address, report[0], report.len()));
        }
        // (Full when the reader thread has stopped reading it: what is newer is dropped.)
        let _ = heard.try_send(Heard::Report(report.to_vec()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiimote::session::{Config, Session};
    use objc2::runtime::{AnyClass, AnyProtocol, Sel};
    use objc2::sel;

    #[test]
    fn reports_go_out_after_a2_and_come_in_after_a1() {
        assert_eq!(&*framed(&[0x11, 0x10]), [0xA2, 0x11, 0x10]);
        assert_eq!(&*framed(&[0x12, 0x04, 0x37]), [0xA2, 0x12, 0x04, 0x37]);
        assert_eq!(unframed(&[0xA1, 0x30, 0x00, 0x08]), Some(&[0x30, 0x00, 0x08][..]));
        // Sent the other way, a handshake, the byte alone, nothing: no report.
        assert_eq!(unframed(&[0xA2, 0x11, 0x10]), None);
        assert_eq!(unframed(&[0x00]), None);
        assert_eq!(unframed(&[0xA1]), None);
        assert_eq!(unframed(&[]), None);
    }

    #[test]
    fn only_a_wii_remotes_own_names_are_taken() {
        assert!(is_remote_name("Nintendo RVL-CNT-01") && is_remote_name("Nintendo RVL-CNT-01-TR"));
        // The Balance Board, the Wii U Pro Controller, and near misses.
        for name in ["Nintendo RVL-WBC-01", "Nintendo RVL-CNT-01-UC", "nintendo rvl-cnt-01", "Nintendo RVL-CNT-01 ", "Nintendo", ""] {
            assert!(!is_remote_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_remotes_path_is_its_address_and_is_told_from_sdls() {
        let path = path_of("00-1f-32-aa-bb-cc");
        assert_eq!(path.to_str(), Ok("bluetooth 00-1f-32-aa-bb-cc"));
        assert!(is_bluetooth(&path));
        // SDL's paths on macOS.
        assert!(!is_bluetooth(c"DevSrvsID:4294968838") && !is_bluetooth(c""));
    }

    #[test]
    fn the_systems_codes_are_put_in_words() {
        assert_eq!(words(0xE000_02E2_u32 as i32), "IOReturn 0xe00002e2 (not permitted)");
        assert_eq!(words(0xE000_02C5_u32 as i32), "IOReturn 0xe00002c5 (someone else has it (exclusive access))");
        assert_eq!(words(0xE000_0F00_u32 as i32), "IOReturn 0xe0000f00");
        assert_eq!(words(4), "Bluetooth error 4 (page timeout: the remote did not answer)");
        assert_eq!(words(0x2A), "Bluetooth error 42");
    }

    #[test]
    fn outside_the_app_bluetooth_is_not_tried_unless_asked() {
        // The tests are no app: no Info.plist says why they would use Bluetooth.
        assert!(!app_says_why());
        if std::env::var(ANYWAY).is_err() {
            let why = Bluetooth::start().err().expect("not started");
            assert!(why.contains("Info.plist") && why.contains(ANYWAY), "{why}");
        }
    }

    /// What a channel or a device is sent, in place of IOBluetooth's own.
    #[derive(Default)]
    struct Sent {
        written: Vec<Vec<u8>>,
        closed: u32,
    }

    declare_class!(
        /// Stands in for IOBluetooth's device and channels: takes what they are sent.
        struct Fake;

        // SAFETY: as `Delegate`.
        unsafe impl ClassType for Fake {
            type Super = NSObject;
            type Mutability = mutability::InteriorMutable;
            const NAME: &'static str = "SB4FakeBluetoothObject";
        }

        impl DeclaredClass for Fake {
            type Ivars = RefCell<Sent>;
        }

        // SAFETY: the same arguments as IOBluetooth's own.
        unsafe impl Fake {
            #[method(writeAsync:length:refcon:)]
            fn write_async(&self, data: *mut c_void, length: u16, _refcon: *mut c_void) -> i32 {
                let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length as usize) };
                self.ivars().borrow_mut().written.push(bytes.to_vec());
                0
            }

            #[method(closeChannel)]
            fn close_channel(&self) -> i32 {
                self.ivars().borrow_mut().closed += 1;
                0
            }

            #[method(closeConnection)]
            fn close_connection(&self) -> i32 {
                self.ivars().borrow_mut().closed += 1;
                0
            }
        }
    );

    fn fake() -> Retained<Fake> {
        let this = Fake::alloc().set_ivars(RefCell::new(Sent::default()));
        unsafe { msg_send_id![super(this), init] }
    }

    fn any(fake: &Retained<Fake>) -> Retained<AnyObject> {
        unsafe { Retained::cast::<AnyObject>(Retained::into_super(fake.clone())) }
    }

    /// The delegate is told of a packet as IOBluetooth tells it.
    fn arrives(delegate: &Delegate, channel: &Retained<Fake>, packet: &[u8]) {
        let channel: &AnyObject = &any(channel);
        unsafe { msg_send![delegate, l2capChannelData: channel, data: packet.as_ptr().cast_mut().cast::<c_void>(), length: packet.len()] }
    }

    /// A remote with both channels open, from the delegate's being told of a packet to the
    /// session that reads it, and from the session to what goes on the channel; then its
    /// channel closes, and its reader is told.
    #[test]
    fn reports_are_handed_between_the_channels_and_the_session() {
        let start = Instant::now();
        let listed = Arc::new(Mutex::new(Vec::new()));
        let mut hub = Hub::new(Delegate::new(), listed.clone());
        let (device, control, interrupt) = (fake(), fake(), fake());
        let mut remote = Remote::new(7, String::from("00-1f-32-aa-bb-cc"), String::from(NAMES[0]), any(&device), start);
        (remote.control, remote.interrupt) = (Some(any(&control)), Some(any(&interrupt)));
        hub.remotes.push(remote);
        hub.hand_over(0);
        // The reader thread's side, with its orders carried by hand.
        let (orders, ours) = mpsc::channel();
        let bluetooth = Bluetooth { orders, listed: listed.clone(), thread: None };
        let path = path_of("00-1f-32-aa-bb-cc");
        assert_eq!(bluetooth.paths(1), std::slice::from_ref(&path));
        assert!(matches!(ours.try_recv(), Ok(Order::Look { want: 1 })));
        let mut reader = bluetooth.open(&path).unwrap();
        assert!(bluetooth.open(&path).is_err(), "it is read once");
        assert!(bluetooth.open(c"bluetooth 00-00-00-00-00-00").is_err());
        // The session's first question goes on the interrupt channel after 0xA2.
        let mut session = Session::new(0, start);
        let asked = session.poll(start, false);
        assert_eq!(asked, [vec![0x15, 0x00]]);
        reader.write(&asked[0]).unwrap();
        while let Ok(order) = ours.try_recv() {
            hub.order(order, start);
        }
        assert_eq!(interrupt.ivars().borrow().written, [vec![0xA2, 0x15, 0x00]]);
        assert!(control.ivars().borrow().written.is_empty());
        // The remote's answer, its state, comes after 0xA1 and reaches the session without it.
        let mut report = [0u8; 64];
        assert_eq!(reader.read(&mut report, 0), Ok(0));
        arrives(&hub.delegate, &interrupt, &[0xA1, 0x20, 0x00, 0x00, 0x10, 0x00, 0x00, 0xA0]);
        // A handshake on the control channel is passed over.
        arrives(&hub.delegate, &control, &[0x00]);
        hub.calls(start);
        assert_eq!(reader.read(&mut report, 5), Ok(7));
        assert_eq!(report[..7], [0x20, 0x00, 0x00, 0x10, 0x00, 0x00, 0xA0]);
        assert_eq!(reader.read(&mut report, 0), Ok(0));
        session.heard(&report[..7], start, &Config::default());
        // Answered: after the gap between two steps, the session goes on to the player's light.
        let later = start + Duration::from_millis(60);
        assert_eq!(session.poll(later, false), [vec![0x11, 0x10]]);
        // The interrupt channel closes (the remote is switched off): both channels and the
        // connection are closed, it is no longer listed, and its reader is told it is not there.
        let closing: &AnyObject = &any(&interrupt);
        let _: () = unsafe { msg_send![&*hub.delegate, l2capChannelClosed: closing] };
        hub.calls(later);
        assert!(hub.remotes.is_empty() && bluetooth.paths(1).is_empty());
        assert_eq!([interrupt.ivars().borrow().closed, control.ivars().borrow().closed, device.ivars().borrow().closed], [1, 1, 1]);
        let (why, not_there) = reader.read(&mut report, 0).unwrap_err();
        assert!(not_there && why.contains("interrupt channel"), "{why}");
        assert_eq!(reader.read(&mut report, 0), Err((String::from("its Bluetooth connection has closed"), true)));
        // Letting go of it as well tells the Bluetooth thread, which has nothing left to close.
        drop(reader);
        let orders: Vec<Order> = ours.try_iter().collect();
        assert!(matches!(orders[..], [Order::Look { .. }, Order::Close { id: 7 }]));
        for order in orders {
            hub.order(order, later);
        }
        assert_eq!(device.ivars().borrow().closed, 1);
    }

    #[test]
    fn a_connection_that_does_not_open_is_left_alone_longer_each_time() {
        let now = Instant::now();
        let mut hub = Hub::new(Delegate::new(), Arc::new(Mutex::new(Vec::new())));
        let address = String::from("00-1f-32-aa-bb-cc");
        let mut waits = Vec::new();
        for _ in 0..6 {
            let device = fake();
            hub.remotes.push(Remote::new(1, address.clone(), String::from(NAMES[1]), any(&device), now));
            assert!(hub.busy_with(&address, now));
            hub.failed(0, String::from("the connection could not be opened, Bluetooth error 4"), now);
            assert_eq!(device.ivars().borrow().closed, 1);
            waits.push(hub.left[0].wait.as_secs());
        }
        assert_eq!(waits, [2, 4, 8, 16, 30, 30]);
        // The log told of the first four, and is quiet now.
        assert!(hub.quiet(&address) && hub.left[0].failures == 6);
        assert!(hub.busy_with(&address, now + Duration::from_secs(29)) && !hub.busy_with(&address, now + Duration::from_secs(30)));
        // Connected at last: it starts again from the shortest wait.
        let device = fake();
        hub.remotes.push(Remote::new(2, address.clone(), String::from(NAMES[1]), any(&device), now));
        hub.hand_over(0);
        assert!(hub.left.is_empty());
    }

    #[repr(C)]
    struct MethodDescription {
        name: Option<Sel>,
        types: *const c_char,
    }

    unsafe extern "C" {
        fn protocol_getMethodDescription(protocol: *const AnyProtocol, name: Sel, required: Bool, instance: Bool) -> MethodDescription;
    }

    /// The types of a method, as the runtime writes them, without the offsets.
    fn types(method: &objc2::runtime::Method) -> String {
        let mut types = method.return_type().to_string();
        for index in 0..method.arguments_count() {
            types.push_str(&method.argument_type(index).unwrap());
        }
        types
    }

    /// Every IOBluetooth call made here exists in the framework itself with the types it is
    /// made with, and the delegate's methods have the types of the framework's own protocols
    /// (where the runtime has them). Nothing is asked of Bluetooth: only the classes are read.
    #[test]
    fn the_calls_are_the_systems_own() {
        let get = |name: &str| AnyClass::get(name).unwrap_or_else(|| panic!("{name} is not in IOBluetooth"));
        let device = get("IOBluetoothDevice");
        device.verify_sel::<(), Bool>(sel!(isConnected)).unwrap();
        device.verify_sel::<(&AnyObject,), i32>(sel!(openConnection:)).unwrap();
        device.verify_sel::<(), i32>(sel!(closeConnection)).unwrap();
        device.verify_sel::<(*mut *mut AnyObject, u16, &AnyObject), i32>(sel!(openL2CAPChannelSync:withPSM:delegate:)).unwrap();
        device.verify_sel::<(&AnyObject,), Bool>(sel!(isEqual:)).unwrap();
        device.verify_sel::<(), *mut AnyObject>(sel!(name)).unwrap();
        device.verify_sel::<(), *mut AnyObject>(sel!(addressString)).unwrap();
        device.metaclass().verify_sel::<(), *mut AnyObject>(sel!(pairedDevices)).unwrap();
        let channel = get("IOBluetoothL2CAPChannel");
        channel.verify_sel::<(*mut c_void, u16, *mut c_void), i32>(sel!(writeAsync:length:refcon:)).unwrap();
        channel.verify_sel::<(), i32>(sel!(closeChannel)).unwrap();
        let search = get("IOBluetoothDeviceInquiry");
        search.metaclass().verify_sel::<(&AnyObject,), *mut AnyObject>(sel!(inquiryWithDelegate:)).unwrap();
        search.verify_sel::<(u8,), ()>(sel!(setInquiryLength:)).unwrap();
        search.verify_sel::<(), i32>(sel!(start)).unwrap();
        search.verify_sel::<(), i32>(sel!(stop)).unwrap();
        search.verify_sel::<(), *mut AnyObject>(sel!(foundDevices)).unwrap();
        let controller = get("IOBluetoothHostController");
        controller.metaclass().verify_sel::<(), *mut AnyObject>(sel!(defaultController)).unwrap();
        controller.verify_sel::<(), i32>(sel!(powerState)).unwrap();
        // The delegate's methods against the protocols they answer.
        let ours = Delegate::class();
        let mut compared = 0;
        // (Each with its types as the headers declare them: an object, an IOReturn (int), a BOOL
        // (bool on this processor, `B`, or a signed char, `c`), a pointer, a size_t.)
        let bool = if cfg!(target_arch = "aarch64") { "B" } else { "c" };
        for (protocol, selector, header) in [
            ("IOBluetoothDeviceInquiryDelegate", sel!(deviceInquiryComplete:error:aborted:), format!("v@:@i{bool}")),
            ("IOBluetoothDeviceAsyncCallbacks", sel!(connectionComplete:status:), String::from("v@:@i")),
            ("IOBluetoothL2CAPChannelDelegate", sel!(l2capChannelData:data:length:), String::from("v@:@^vQ")),
            ("IOBluetoothL2CAPChannelDelegate", sel!(l2capChannelClosed:), String::from("v@:@")),
            ("IOBluetoothL2CAPChannelDelegate", sel!(l2capChannelWriteComplete:refcon:status:), String::from("v@:@^vi")),
        ] {
            let method = ours.instance_method(selector).unwrap_or_else(|| panic!("the delegate has no {selector:?}"));
            assert_eq!(types(method), header, "{selector:?}");
            let Some(protocol) = AnyProtocol::get(protocol) else {
                println!("the runtime has no {protocol}: {selector:?} is not compared");
                continue;
            };
            let described = [Bool::NO, Bool::YES].into_iter().map(|required| unsafe { protocol_getMethodDescription(protocol, selector, required, Bool::YES) }).find(|description| description.name.is_some());
            let Some(described) = described else { panic!("{} has no {selector:?}", protocol.name()) };
            let theirs: String = unsafe { CStr::from_ptr(described.types) }.to_string_lossy().chars().filter(|c| !c.is_ascii_digit()).collect();
            assert_eq!(types(method), theirs, "{selector:?}");
            compared += 1;
        }
        println!("{compared} of the delegate's methods compared with IOBluetooth's protocols");
    }
}
