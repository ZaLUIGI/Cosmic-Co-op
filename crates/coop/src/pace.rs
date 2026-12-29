//! How often poses go to each player: less often while the way there is full, so that what waits on a slow line never
//! grows into seconds of delay and a lost connection.
//!
//! Small probes go beside ENet's datagrams and come straight back. A game without them hands them to ENet, which drops
//! them: no answer then means full speed.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

/// As an ENet header this names a peer far past the most a session has.
const MAGIC: &[u8; 4] = b"CCRP";
const ASK: u8 = 1;
const ANSWER: u8 = 2;
const PROBE_LEN: usize = 9;

const ASK_EVERY: Duration = Duration::from_millis(100);
const JUDGE_EVERY: Duration = Duration::from_millis(200);
/// This much later than the fastest answer, the line is filling up.
const LATE: Duration = Duration::from_millis(120);
/// And this much later nothing more is put on it.
const FULL: Duration = Duration::from_millis(400);
/// A game that has not answered by now has no probes.
const SILENT_AFTER: Duration = Duration::from_secs(5);
/// A way nothing went for this long belongs to a player who has left.
const LEFT_AFTER: Duration = Duration::from_secs(30);
/// The fastest answer is forgotten this slowly, for a way that has become longer.
const FORGET: Duration = Duration::from_micros(400);

/// Shares of the poses that are sent: until the first answer, from then on, and the least on a slow line.
const UNKNOWN_SHARE: f32 = 0.05;
const FIRST_SHARE: f32 = 0.3;
const LEAST_SHARE: f32 = 1.0 / 30.0;
const MORE: f32 = 0.03;
const LESS: f32 = 0.7;

struct Pace {
    since: Instant,
    last_pose: Instant,
    next_ask: Instant,
    next_judge: Instant,
    /// When the newest probe that was answered went out.
    answered: Option<Instant>,
    fastest: Duration,
    share: f32,
    /// What each player's poses have saved up towards the next one sent.
    saved: HashMap<u8, f32>,
}

impl Pace {
    fn new(now: Instant) -> Pace {
        Pace {
            since: now,
            last_pose: now,
            next_ask: now,
            next_judge: now,
            answered: None,
            fastest: Duration::MAX,
            share: UNKNOWN_SHARE,
            saved: HashMap::new(),
        }
    }

    /// How much later than the fastest the answers are, counting the one still waited for.
    fn lateness(&self, now: Instant) -> Option<Duration> {
        Some((now - self.answered?).saturating_sub(self.fastest + ASK_EVERY))
    }

    fn judge(&mut self, now: Instant) {
        if now < self.next_judge {
            return;
        }
        self.next_judge = now + JUDGE_EVERY;
        match self.lateness(now) {
            Some(late) if late > LATE => self.share = (self.share * LESS).max(LEAST_SHARE),
            Some(_) => self.share = (self.share + MORE).min(1.0),
            None if now - self.since > SILENT_AFTER => self.share = 1.0,
            None => {}
        }
    }

    fn heard(&mut self, sent: Instant, now: Instant) {
        if self.answered.is_none() && now - sent < LATE * 2 {
            self.share = self.share.max(FIRST_SHARE);
        }
        self.answered = Some(self.answered.map_or(sent, |newest| newest.max(sent)));
        self.fastest = (now - sent).min(self.fastest.saturating_add(FORGET));
    }

    fn is_full(&self, now: Instant) -> bool {
        self.lateness(now).is_some_and(|late| late > FULL)
    }

    fn lets(&mut self, player: u8, now: Instant) -> bool {
        self.last_pose = now;
        if self.is_full(now) {
            return false;
        }
        let saved = self.saved.entry(player).or_insert(1.0);
        *saved += self.share;
        if *saved < 1.0 {
            return false;
        }
        *saved = (*saved - 1.0).min(1.0);
        true
    }
}

/// The pace to each address.
pub struct Paces {
    started: Instant,
    ways: HashMap<SocketAddr, Pace>,
}

impl Paces {
    pub fn new(now: Instant) -> Paces {
        Paces { started: now, ways: HashMap::new() }
    }

    /// Whether this pose of `player` goes to `address`. A newer one follows, so one that does not go is not missed.
    pub fn lets(&mut self, address: SocketAddr, player: u8, now: Instant) -> bool {
        self.ways.entry(address).or_insert_with(|| Pace::new(now)).lets(player, now)
    }

    /// Whether so much is on its way to `address` that more would only wait.
    pub fn is_full(&self, address: SocketAddr, now: Instant) -> bool {
        self.ways.get(&address).is_some_and(|pace| pace.is_full(now))
    }

    /// The probes that are due.
    pub fn due(&mut self, now: Instant) -> Vec<(SocketAddr, [u8; PROBE_LEN])> {
        let clock = (now - self.started).as_millis() as u32;
        let mut probes = Vec::new();
        self.ways.retain(|_, pace| now - pace.last_pose < LEFT_AFTER);
        for (&address, pace) in &mut self.ways {
            pace.judge(now);
            if now >= pace.next_ask {
                pace.next_ask = now + ASK_EVERY;
                probes.push((address, probe(ASK, clock)));
            }
        }
        probes
    }

    /// Takes in a datagram if it is a probe. Gives back whether it was one, and the answer to send.
    pub fn heard(&mut self, from: SocketAddr, datagram: &[u8], now: Instant) -> (bool, Option<[u8; PROBE_LEN]>) {
        if datagram.len() != PROBE_LEN || datagram[..4] != *MAGIC {
            return (false, None);
        }
        let clock = u32::from_be_bytes([datagram[5], datagram[6], datagram[7], datagram[8]]);
        if datagram[4] == ASK {
            return (true, Some(probe(ANSWER, clock)));
        }
        let sent = self.started + Duration::from_millis(clock.into());
        if let Some(pace) = self.ways.get_mut(&from).filter(|pace| sent <= now && sent + ASK_EVERY >= pace.since) {
            pace.heard(sent, now);
        }
        (true, None)
    }
}

fn probe(kind: u8, clock: u32) -> [u8; PROBE_LEN] {
    let mut bytes = [0; PROBE_LEN];
    bytes[..4].copy_from_slice(MAGIC);
    bytes[4] = kind;
    bytes[5..].copy_from_slice(&clock.to_be_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const FRIEND: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 9);
    const POSE_BYTES: f64 = 1400.0;

    /// Sixty poses a second over a line of `kbit` for `seconds`: how many went out in the last ten, and the longest wait
    /// after the first ten.
    fn line(kbit: f64, seconds: u32, answers: bool) -> (u32, Duration) {
        let start = Instant::now();
        let at = |ms: u32| start + Duration::from_millis(ms.into());
        let mut paces = Paces::new(start);
        let (mut free, mut longest, mut sent) = (start, Duration::ZERO, 0);
        let mut back: VecDeque<(Instant, [u8; PROBE_LEN])> = VecDeque::new();
        for ms in 0..seconds * 1000 {
            let now = at(ms);
            let mut put = |bytes: f64| {
                free = free.max(now) + Duration::from_secs_f64(bytes * 8.0 / (kbit * 1000.0));
                if ms > 10_000 {
                    longest = longest.max(free - now);
                }
                free
            };
            if ms % 16 == 0 && paces.lets(FRIEND, 1, now) {
                put(POSE_BYTES);
                sent += u32::from(ms >= (seconds - 10) * 1000);
            }
            for (_, asked) in paces.due(now) {
                let arrives = put(37.0);
                if let (true, Some(answer)) = paces.heard(FRIEND, &asked, now) {
                    back.push_back((arrives + Duration::from_millis(60), answer));
                }
            }
            while answers && back.front().is_some_and(|(when, _)| *when <= now) {
                let (_, answer) = back.pop_front().unwrap();
                assert_eq!(paces.heard(FRIEND, &answer, now), (true, None));
            }
        }
        (sent, longest)
    }

    #[test]
    fn a_good_line_gets_every_pose() {
        let (sent, _) = line(5000.0, 25, true);
        assert!(sent >= 620, "{sent} of 625");
    }

    #[test]
    fn a_slow_line_gets_what_it_can_carry_and_nothing_waits_long() {
        for kbit in [300.0, 100.0, 50.0] {
            let (sent, longest) = line(kbit, 40, true);
            let most = (kbit * 1000.0 * 10.0 / 8.0 / POSE_BYTES) as u32;
            assert!(sent * 2 >= most, "{kbit} kbit/s: {sent} of {most}");
            assert!(longest < Duration::from_millis(1200), "{kbit} kbit/s: {longest:?}");
        }
    }

    #[test]
    fn a_game_without_probes_gets_every_pose() {
        assert!(line(5000.0, 25, false).0 >= 620);
    }

    #[test]
    fn each_players_poses_get_their_turn() {
        let now = Instant::now();
        let mut paces = Paces::new(now);
        let mut sent = [0; 2];
        for i in 0..200 {
            sent[i % 2] += u32::from(paces.lets(FRIEND, (i % 2) as u8, now));
        }
        assert!(sent[0] == sent[1] && sent[0] >= 5, "{sent:?}");
    }

    #[test]
    fn a_player_who_left_is_asked_no_more() {
        let now = Instant::now();
        let mut paces = Paces::new(now);
        paces.lets(FRIEND, 1, now);
        assert_eq!(paces.due(now).len(), 1);
        assert!(paces.due(now + LEFT_AFTER).is_empty());
    }

    #[test]
    fn enets_datagrams_are_left_alone() {
        let mut paces = Paces::new(Instant::now());
        assert_eq!(paces.heard(FRIEND, b"\x80\x01\x00\x00\x05\xff\x00\x01\x00", Instant::now()), (false, None));
    }
}
