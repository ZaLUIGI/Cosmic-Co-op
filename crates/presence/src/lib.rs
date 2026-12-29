//! Discord Rich Presence: what the player is playing, shown on their Discord, over Discord's own local connection (its named
//! pipe on Windows, its Unix socket elsewhere), written from Discord's documentation of its IPC with no outside crates.
//!
//! Everything happens on a thread of its own, and nothing the thread meets can slow or stop the game: [`Presence::set`] only
//! stores the newest activity and wakes the thread. Discord not running, started later, closed, restarted or slow to answer
//! are all quiet: the thread looks again every few seconds, gives every read and write a time limit, sends at most one update
//! in the time Discord allows (the newest wins) and clears the activity when the game ends; if the game is killed, the end of
//! the connection does that.
//!
//! A friend can join the player's room from there: Discord hands the room's code to the friend's game ([`Presence::take_join`]).
//!
//! Nothing but what [`Activity`] holds is sent, with the process number Discord asks for: no user name, no path. And nothing at all, not
//! even a connection, while there is nothing to show (the status switched off).
#![deny(unsafe_op_in_unsafe_fn)]

pub mod frame;
mod launch;
pub mod link;
pub mod standin;
pub mod text;

use link::Link;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The Discord application's id (from discord.com/developers): Cosmic Co-op's own. It is public, no secret. Were
/// it empty, the feature would be quiet. `SB4_DISCORD_APP_ID` gives another one, for tests.
pub const APPLICATION_ID: &str = "1578054287156715651";

/// The name of the key of the large picture that the application's Rich Presence art has to be uploaded under.
pub const LARGE_IMAGE_KEY: &str = "logo";

/// The application's name (what Discord shows as the title is the application's own, set in the developer portal): the picture's
/// caption, and what is said where a place has no words.
pub const GAME_NAME: &str = "Cosmic Co-op";

/// The environment variables that tests use: another application id, and the only place to connect to (a socket's path, a
/// pipe's name), so that a test never reaches a real Discord.
pub const ENV_APP_ID: &str = "SB4_DISCORD_APP_ID";
pub const ENV_ENDPOINT: &str = "SB4_DISCORD_IPC";

/// The two waits that tests shorten.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// The least between two updates: Discord allows five in twenty seconds; one in four is within that.
    pub gap: Duration,
    /// How long to wait before looking for Discord again.
    pub retry: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { gap: Duration::from_secs(4), retry: Duration::from_secs(5) }
    }
}

/// The longest any one read of a reply or write may take.
const IO_TIME: Duration = Duration::from_secs(2);
/// How often the thread looks for a ping or a close while nothing else happens.
const LISTEN: Duration = Duration::from_millis(250);
/// The longest the game waits for the activity to be cleared as it ends.
const END_TIME: Duration = Duration::from_millis(600);

/// The room the player is in, as Discord shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Party {
    pub players: u32,
    pub most: u32,
    /// The room's code: only who is let in from Discord gets it.
    pub code: Option<String>,
    /// Anyone who asks is let in, without the player's say.
    pub open: bool,
}

/// What is shown. The start time makes Discord count up how long the game has been played.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    pub details: String,
    pub state: String,
    /// Seconds since 1970 that playing began.
    pub started: u64,
    /// Seconds since 1970 that a round ends: Discord counts down to it in place of the time played.
    pub ends: Option<u64>,
    /// What the picture says under the pointer.
    pub hover: String,
    pub party: Option<Party>,
}

impl Activity {
    /// The `activity` object of SET_ACTIVITY. Discord refuses the whole activity when a text is under 2 or over 128 characters, so
    /// every text is made fit first (see [`fit`]); the application's own name is what Discord shows as the title.
    fn json(&self) -> String {
        let mut out = format!("{{\"type\":0,\"details\":{}", frame::quote(&fit(&self.details).unwrap_or_else(|| GAME_NAME.to_string())));
        if let Some(state) = fit(&self.state) {
            out.push_str(&format!(",\"state\":{}", frame::quote(&state)));
        }
        match self.ends {
            Some(ends) => out.push_str(&format!(",\"timestamps\":{{\"end\":{ends}}}")),
            None => out.push_str(&format!(",\"timestamps\":{{\"start\":{}}}", self.started)),
        }
        let hover = fit(&self.hover).unwrap_or_else(|| GAME_NAME.to_string());
        out.push_str(&format!(",\"assets\":{{\"large_image\":{},\"large_text\":{}}}", frame::quote(LARGE_IMAGE_KEY), frame::quote(&hover)));
        if let Some(party) = &self.party {
            out.push_str(&party.json());
        }
        out.push('}');
        out
    }
}

impl Party {
    fn json(&self) -> String {
        let code = self.code.as_deref().unwrap_or_default();
        // Everyone sees the party's id, so it only stands for the code.
        let mut id = std::hash::DefaultHasher::new();
        (std::process::id(), code).hash(&mut id);
        let mut out = format!(",\"party\":{{\"id\":\"{:016x}\",\"size\":[{},{}]}}", id.finish(), self.players, self.most);
        if !code.is_empty() && self.players < self.most {
            out.push_str(&format!(",\"secrets\":{{\"join\":{}}}", frame::quote(code)));
        }
        out
    }
}

/// The most characters of a text Discord takes.
const MOST_TEXT: usize = 128;

/// `text` as Discord takes it: control characters (and the game's own, which message files may hold) become spaces, runs of
/// white space one space, the ends trimmed, the length cut to [`MOST_TEXT`] characters with an ellipsis, and `None` when under two
/// characters are left.
pub fn fit(text: &str) -> Option<String> {
    let mut clean = String::with_capacity(text.len());
    for word in text.split(|c: char| c.is_control() || c.is_whitespace()).filter(|w| !w.is_empty()) {
        if !clean.is_empty() {
            clean.push(' ');
        }
        clean.push_str(word);
    }
    if clean.chars().count() > MOST_TEXT {
        let cut: String = clean.chars().take(MOST_TEXT - 1).collect();
        clean = format!("{}\u{2026}", cut.trim_end());
    }
    (clean.chars().count() >= 2).then_some(clean)
}

/// What the thread is asked to do.
struct Shared {
    /// What should be shown now (`None`: nothing).
    wanted: Option<Activity>,
    /// Set whenever `wanted` is set to something that may differ from what Discord has.
    changed: bool,
    /// The code of a room joined from Discord, until it is taken.
    join: Option<String>,
    stop: bool,
    /// The thread has cleared the activity and is leaving.
    done: bool,
}

struct Inner {
    shared: Mutex<Shared>,
    wake: Condvar,
}

/// The handle the game keeps. Dropping it ends the thread (and clears the activity) within a fraction of a second.
pub struct Presence {
    inner: Arc<Inner>,
}

impl Presence {
    /// Starts the thread. `application` is the Discord application's id, `endpoint` the only place to connect to (tests).
    /// With no application id nothing is started and everything here does nothing.
    pub fn start(application: &str, endpoint: Option<String>) -> Option<Presence> {
        Presence::start_with(application, endpoint, Timing::default())
    }

    pub fn start_with(application: &str, endpoint: Option<String>, timing: Timing) -> Option<Presence> {
        if application.is_empty() {
            return None;
        }
        let inner = Arc::new(Inner { shared: Mutex::new(Shared { wanted: None, changed: false, join: None, stop: false, done: false }), wake: Condvar::new() });
        let thread = Worker { inner: inner.clone(), application: application.to_string(), endpoints: link::endpoints(endpoint.as_deref()), timing };
        std::thread::Builder::new().name("discord".into()).spawn(move || thread.run()).ok()?;
        Some(Presence { inner })
    }

    /// Starts it with the application id built in or given in `SB4_DISCORD_APP_ID`, and the endpoint `SB4_DISCORD_IPC` if
    /// given.
    pub fn start_from_environment() -> Option<Presence> {
        let application = std::env::var(ENV_APP_ID).ok().filter(|id| !id.is_empty()).unwrap_or_else(|| APPLICATION_ID.to_string());
        Presence::start(&application, std::env::var(ENV_ENDPOINT).ok().filter(|e| !e.is_empty()))
    }

    /// Whether an application id is known, so that [`Presence::start_from_environment`] would start anything.
    pub fn available() -> bool {
        !APPLICATION_ID.is_empty() || std::env::var(ENV_APP_ID).is_ok_and(|id| !id.is_empty())
    }

    /// Asks for this to be shown (`None`: nothing). Returns at once.
    pub fn set(&self, activity: Option<Activity>) {
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        if shared.wanted != activity {
            shared.wanted = activity;
            shared.changed = true;
            self.inner.wake.notify_all();
        }
    }

    /// The room code of a game joined from Discord, once. It comes from outside: it may be any text.
    pub fn take_join(&self) -> Option<String> {
        self.inner.shared.lock().unwrap_or_else(|e| e.into_inner()).join.take()
    }

    /// Has Discord open `program` when a friend's game is joined while this one is not running.
    pub fn open_with(program: &std::path::Path) {
        if std::env::var_os(ENV_ENDPOINT).is_none() && !APPLICATION_ID.is_empty() {
            launch::register(APPLICATION_ID, program);
        }
    }

    /// Clears the activity and ends the thread, waiting a little for Discord to take the clearing.
    pub fn stop(&self) {
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        shared.stop = true;
        self.inner.wake.notify_all();
        let end = Instant::now() + END_TIME;
        while !shared.done {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            shared = self.inner.wake.wait_timeout(shared, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    inner: Arc<Inner>,
    application: String,
    endpoints: Vec<String>,
    timing: Timing,
}

/// What ended a connection.
enum Ended {
    /// The game is ending.
    Stop,
    /// Discord is gone or answered nonsense: look for it again after a while.
    Lost,
}

impl Worker {
    fn run(self) {
        loop {
            // Nothing is said to Discord, not even who is here, until there is something to show.
            if self.idle() {
                break;
            }
            if let Some(mut link) = self.connect() {
                if let Ended::Stop = self.session(&mut *link) {
                    break;
                }
            }
            if self.sleep(self.timing.retry) {
                break;
            }
        }
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        shared.done = true;
        self.inner.wake.notify_all();
    }

    /// Waits until something is to be shown. True if asked to stop meanwhile.
    fn idle(&self) -> bool {
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        while !shared.stop && shared.wanted.is_none() {
            shared = self.inner.wake.wait(shared).unwrap_or_else(|e| e.into_inner());
        }
        shared.stop
    }

    /// Waits up to `time` (less if asked to stop). True if asked to stop.
    fn sleep(&self, time: Duration) -> bool {
        let end = Instant::now() + time;
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        while !shared.stop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            shared = self.inner.wake.wait_timeout(shared, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    /// Opens the first place that has Discord and shakes hands. Nothing is said anywhere if there is none.
    fn connect(&self) -> Option<Box<dyn Link>> {
        for endpoint in &self.endpoints {
            let Ok(mut link) = link::connect(endpoint) else { continue };
            let hello = format!("{{\"v\":1,\"client_id\":{}}}", frame::quote(&self.application));
            if link.send(&frame::encode(frame::HANDSHAKE, &hello), IO_TIME).is_err() {
                continue;
            }
            // The answer is READY, or an error that ends it.
            let end = Instant::now() + IO_TIME;
            while Instant::now() < end {
                match read_frame(&mut *link, end.saturating_duration_since(Instant::now())) {
                    Some((frame::FRAME, json)) => match frame::string_field(&json, "evt").as_deref() {
                        Some("READY") => return Some(link),
                        Some("ERROR") => break,
                        _ => {}
                    },
                    Some((frame::PING, json)) => {
                        let _ = link.send(&frame::encode(frame::PONG, &json), IO_TIME);
                    }
                    // (A connection closed, or nonsense in the place of a frame, comes back at once
                    // every time it is read: passed over, this loop turned without rest for its
                    // two seconds.)
                    Some((frame::CLOSE, _)) | Some((u32::MAX, _)) | None => break,
                    Some(_) => {}
                }
            }
        }
        None
    }

    fn session(&self, link: &mut dyn Link) -> Ended {
        let mut sent_at: Option<Instant> = None;
        // What Discord has been told, so that the same is not sent twice. (A new session has been
        // told nothing: Discord was restarted, or the connection lost, and what is wanted goes out
        // again.)
        let mut told: Option<Option<Activity>> = None;
        self.inner.shared.lock().unwrap_or_else(|e| e.into_inner()).changed = true;
        let mut nonce = 0u64;
        for event in ["ACTIVITY_JOIN", "ACTIVITY_JOIN_REQUEST"] {
            nonce += 1;
            let subscribe = format!("{{\"cmd\":\"SUBSCRIBE\",\"evt\":\"{event}\",\"args\":{{}},\"nonce\":\"{nonce}\"}}");
            if link.send(&frame::encode(frame::FRAME, &subscribe), IO_TIME).is_err() {
                return Ended::Lost;
            }
        }
        loop {
            // (While a change waits out the gap since the last, it waits here, not round the loop.)
            let not_due = sent_at.map(|at| self.timing.gap.saturating_sub(at.elapsed())).filter(|left| !left.is_zero());
            let (stop, wanted, changed) = {
                let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
                if !shared.stop && (!shared.changed || not_due.is_some()) {
                    let wait = not_due.map_or(LISTEN, |left| left.min(LISTEN));
                    shared = self.inner.wake.wait_timeout(shared, wait).unwrap_or_else(|e| e.into_inner()).0;
                }
                (shared.stop, shared.wanted.clone(), shared.changed)
            };
            if stop {
                // The clearing and the goodbye go out whatever the gap, if anything was ever shown.
                if matches!(told, Some(Some(_))) {
                    nonce += 1;
                    let _ = link.send(&frame::encode(frame::FRAME, &set_activity(None, nonce)), Duration::from_millis(300));
                }
                let _ = link.send(&frame::encode(frame::CLOSE, "{\"v\":1,\"client_id\":\"\"}"), Duration::from_millis(100));
                return Ended::Stop;
            }
            let due = sent_at.is_none_or(|at| at.elapsed() >= self.timing.gap);
            if changed && due && told.as_ref() != Some(&wanted) {
                nonce += 1;
                if link.send(&frame::encode(frame::FRAME, &set_activity(wanted.as_ref(), nonce)), IO_TIME).is_err() {
                    return Ended::Lost;
                }
                sent_at = Some(Instant::now());
                told = Some(wanted.clone());
                // Whoever asked for something else meanwhile is seen again at the next turn.
                let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
                shared.changed = shared.wanted != wanted;
            } else if changed && told.as_ref() == Some(&wanted) {
                // (Unless something else was asked for since it was looked at.)
                let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
                shared.changed = shared.wanted != wanted;
            }
            // Replies, pings and a close, until nothing more is waiting.
            loop {
                match read_frame(link, Duration::from_millis(1)) {
                    None => break,
                    Some((frame::PING, json)) => {
                        if link.send(&frame::encode(frame::PONG, &json), IO_TIME).is_err() {
                            return Ended::Lost;
                        }
                    }
                    Some((frame::CLOSE, _)) | Some((u32::MAX, _)) => return Ended::Lost,
                    Some((frame::FRAME, json)) => {
                        if let Some(answer) = self.event(&json, nonce + 1) {
                            nonce += 1;
                            if link.send(&frame::encode(frame::FRAME, &answer), IO_TIME).is_err() {
                                return Ended::Lost;
                            }
                        }
                    }
                    Some(_) => {}
                }
            }
        }
    }
}

impl Worker {
    /// Takes in what Discord says: a room was joined, or someone asks to. Returns the answer, when there is one.
    fn event(&self, json: &str, nonce: u64) -> Option<String> {
        let mut shared = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        match frame::string_field(json, "evt")?.as_str() {
            "ACTIVITY_JOIN" => {
                // Not while the status is off.
                if shared.wanted.is_some()
                    && let Some(code) = frame::string_field(json, "secret")
                {
                    shared.join = Some(code);
                }
                None
            }
            "ACTIVITY_JOIN_REQUEST" => {
                // A private room's player answers in Discord.
                if !shared.wanted.as_ref()?.party.as_ref()?.open {
                    return None;
                }
                let user = frame::string_field(&json[json.find("\"user\"")?..], "id")?;
                Some(format!("{{\"cmd\":\"SEND_ACTIVITY_JOIN_INVITE\",\"args\":{{\"user_id\":{}}},\"nonce\":\"{nonce}\"}}", frame::quote(&user)))
            }
            _ => None,
        }
    }
}

fn set_activity(activity: Option<&Activity>, nonce: u64) -> String {
    let pid = std::process::id();
    match activity {
        Some(a) => format!("{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid},\"activity\":{}}},\"nonce\":\"{nonce}\"}}", a.json()),
        None => format!("{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid}}},\"nonce\":\"{nonce}\"}}"),
    }
}

/// One frame within `timeout`: `None` if there is nothing (or it is cut short); a frame with the opcode `u32::MAX` if the
/// connection is closed or the frame is nonsense.
fn read_frame(link: &mut dyn Link, timeout: Duration) -> Option<(u32, String)> {
    let mut head = [0u8; 8];
    let mut got = 0;
    // The first byte may take the whole time; once a frame has started, the rest of it gets a little more.
    let mut limit = timeout;
    while got < 8 {
        match link.recv(&mut head[got..], limit) {
            Ok(Some(0)) | Err(_) => return Some((u32::MAX, String::new())),
            Ok(Some(n)) => {
                got += n;
                limit = IO_TIME;
            }
            Ok(None) => return if got == 0 { None } else { Some((u32::MAX, String::new())) },
        }
    }
    let (opcode, len) = frame::header(head);
    if len > frame::MOST {
        return Some((u32::MAX, String::new()));
    }
    let mut body = vec![0u8; len];
    let mut got = 0;
    while got < len {
        match link.recv(&mut body[got..], IO_TIME) {
            Ok(Some(n)) if n > 0 => got += n,
            _ => return Some((u32::MAX, String::new())),
        }
    }
    Some((opcode, String::from_utf8_lossy(&body).into_owned()))
}

#[cfg(test)]
mod tests;
