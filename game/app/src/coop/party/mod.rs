//! Hide and Seek in the game. The host runs the rounds ([`sb4_coop::party::Party`]) and tells everyone how they stand; the others
//! ask the host for what only it decides (a catch, a death) and show what it says. This module carries the messages and keeps what
//! the rest of the game asks about a party; the game's side of a round (going to the map, holding the seekers, returning) is in
//! [`frame`], the hooks in [`hooks`].

mod effects;
mod frame;
mod hooks;
mod host;
mod seeing;
mod view;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use sb4_coop::party::{Message, Phase, Request, Role, Settings, State};
use sb4_render::coop_panel::{self, Player};

use super::{Coop, place};

pub use frame::{frame, note_flag, scene_made};
pub use view::discord_lines;
pub(super) use view::publish;

/// The most messages kept while no step takes them in.
const MOST_WAITING: usize = 256;

/// The host's say, asked for in the player list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    Mode(bool),
    Hide(u16),
    Seek(u16),
    Map(u8),
    Next(u8),
    Seeker(Option<u8>),
    Start,
}

/// How a party is begun from the command line: what it is played by, and whether the first round starts once two are there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Launch {
    pub settings: Settings,
    pub start: bool,
}

/// This player's middle as the host last had it, for judging a catch.
pub(super) struct Middle {
    at: Instant,
    stage: String,
    scenario: u8,
    point: [f32; 3],
}

#[derive(Default)]
pub(super) struct Shared {
    /// The newest state known, with when it came.
    view: State,
    got: Option<Instant>,
    host: Option<host::Hosted>,
    inbox: Vec<(u8, Message)>,
    outbox: Vec<Vec<u8>>,
    intents: Vec<Intent>,
    /// What the host chose last: a party that is switched on starts from it.
    chosen: Settings,
    start_when_two: bool,
    /// Each player's name and role, for the name tags.
    roles: Vec<(String, Role)>,
    middle: Option<Middle>,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
static PHASE: AtomicU8 = AtomicU8::new(0);
static ROLE: AtomicU8 = AtomicU8::new(0);
static ME: AtomicU8 = AtomicU8::new(0);
static HOSTING: AtomicBool = AtomicBool::new(false);

const PHASES: [Phase; 6] = [Phase::Off, Phase::Lobby, Phase::Loading, Phase::Hide, Phase::Seek, Phase::End];
const ROLES: [Role; 3] = [Role::None, Role::Hider, Role::Seeker];

pub(super) fn shared() -> MutexGuard<'static, Option<Shared>> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `f` on the party's shared state.
fn with<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    f(shared().get_or_insert_with(Shared::default))
}

pub(super) fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// A session begins. The host's party starts from `launch`, when there is one.
pub(super) fn begin(hosting: bool, launch: Option<Launch>) {
    end();
    HOSTING.store(hosting, Ordering::Release);
    let mut shared = Shared::default();
    if let Some(launch) = launch.filter(|_| hosting) {
        shared.chosen = launch.settings;
        shared.start_when_two = launch.start;
        shared.intents.push(Intent::Mode(true));
    }
    *self::shared() = Some(shared);
}

/// The session is over: no party.
pub(super) fn end() {
    *shared() = None;
    HOSTING.store(false, Ordering::Release);
    PHASE.store(0, Ordering::Release);
    ROLE.store(0, Ordering::Release);
    frame::forget();
}

pub fn phase() -> Phase {
    PHASES[usize::from(PHASE.load(Ordering::Acquire)).min(PHASES.len() - 1)]
}

/// A party is on, in any phase.
pub fn on() -> bool {
    phase() != Phase::Off
}

/// Loading, hiding or seeking: intros and cutscenes are skipped and nothing is said.
pub fn skipping() -> bool {
    matches!(phase(), Phase::Loading | Phase::Hide | Phase::Seek)
}

/// Hiders hide or seekers seek.
pub fn playing() -> bool {
    phase().playing()
}

/// The round's result is up.
pub fn ending() -> bool {
    phase() == Phase::End
}

/// A round is on, with its loading and its result.
pub fn in_round() -> bool {
    phase().in_round()
}

/// This player's role in the round now.
pub fn my_role() -> Role {
    ROLES[usize::from(ROLE.load(Ordering::Acquire)).min(ROLES.len() - 1)]
}

/// The player is in a round and not part of it: the camera is on the others, and they cannot be seen.
pub(super) fn unseen(id: u8) -> bool {
    in_round() && with(|s| s.view.role_of(id)) == Role::None && id != ME.load(Ordering::Acquire)
}

fn role_of(id: u8) -> Role {
    if playing() { with(|s| s.view.role_of(id)) } else { Role::None }
}

/// A seeker neither goes to nor watches a hider: where they stand would give them away.
pub(super) fn blocks(target: u8) -> bool {
    my_role() == Role::Seeker && playing() && role_of(target) == Role::Hider
}

pub(super) fn blocks_warp(target: u8) -> bool {
    blocks(target) || (my_role() == Role::Hider && playing() && role_of(target) == Role::Seeker)
}

/// The tag over a player named `name` is not shown to this player: a hider's, to a seeker.
pub(super) fn hides_tag(name: &str) -> bool {
    my_role() == Role::Seeker && playing() && tag_role(name) == Role::Hider
}

pub(super) fn tag_role(name: &str) -> Role {
    if !playing() {
        return Role::None;
    }
    with(|s| s.roles.iter().find(|(n, _)| n == name).map_or(Role::None, |r| r.1))
}

/// What the player list says of a row, and which of its buttons cannot be used.
pub(super) fn mark(row: &mut Player) {
    if !on() {
        return;
    }
    let standing = with(|s| s.view.member(row.id).map(|m| coop_panel::party_standing(view::panel_role(m.role), m.score, in_round())));
    row.standing = standing.unwrap_or_default();
    row.can_warp &= !blocks_warp(row.id);
    row.can_spectate &= !blocks(row.id);
}

/// What came in on the world messages that is for the party.
pub(super) fn received(from: u8, bytes: &[u8]) {
    let Some(message) = Message::decode(bytes) else { return };
    with(|s| {
        if s.inbox.len() < MOST_WAITING {
            s.inbox.push((from, message));
        }
    });
}

/// This player asks the host for something: through the network, or at once when this player hosts.
pub(super) fn ask(request: Request) {
    let me = ME.load(Ordering::Acquire);
    let hosting = HOSTING.load(Ordering::Acquire);
    with(|s| if hosting { s.inbox.push((me, Message::Request(request))) } else { s.outbox.push(request.encode()) });
}

/// The host's press in the player list.
pub(super) fn command(command: coop_panel::PartyCommand) {
    use coop_panel::PartyCommand as C;
    let intent = match command {
        C::Mode(on) => Intent::Mode(on),
        C::HideTime(secs) => Intent::Hide(secs),
        C::SeekTime(secs) => Intent::Seek(secs),
        C::Map(map) => Intent::Map(map),
        C::Next(rule) => Intent::Next(rule),
        C::Seeker(player) => Intent::Seeker(player),
        C::Start => Intent::Start,
        C::Return(to) => return frame::return_to(to),
    };
    if HOSTING.load(Ordering::Acquire) {
        with(|s| s.intents.push(intent));
    }
}

/// The player after `last` among those in the round who stand in this stage, for a watcher's key.
pub(super) fn next_to_watch(stage: &str, scenario: u8, last: Option<u8>) -> Option<u8> {
    let roles = with(|s| s.view.clone());
    let candidates: Vec<u8> = super::COOP.lock().unwrap().as_ref().map_or_else(Vec::new, |coop| {
        seeing::others(coop)
            .into_iter()
            .filter(|o| o.stage == stage && o.scenario == scenario && roles.role_of(o.id) != Role::None)
            .map(|o| o.id)
            .collect()
    });
    frame::next_to_watch(&candidates, last)
}

/// This player died.
pub(super) fn died() {
    frame::died();
}

/// Looked after on the session's thread, with the session's lock held.
pub(super) fn step(coop: &Coop) {
    let Some(me) = coop.session.my_id() else { return };
    ME.store(me, Ordering::Release);
    let mut present: Vec<u8> = coop.names.keys().copied().chain([me]).collect();
    present.sort_unstable();
    present.dedup();
    with(|s| {
        if coop.hosting {
            host::step(s, coop, me, &present);
        } else {
            guest_step(s, coop, me);
        }
        view::roles(s, coop, me);
    });
}

fn guest_step(s: &mut Shared, coop: &Coop, me: u8) {
    for (from, message) in std::mem::take(&mut s.inbox) {
        match message {
            Message::State(state) if from == place::HOST => set_view(s, state, me),
            Message::Event(event) if from == place::HOST => coop_panel::notice(&view::event_text(coop, me, event)),
            _ => {}
        }
    }
    for bytes in std::mem::take(&mut s.outbox) {
        coop.session.send_world(Some(place::HOST), &bytes);
    }
}

/// The state is now this, as of now.
fn set_view(s: &mut Shared, state: State, me: u8) {
    PHASE.store(state.phase as u8, Ordering::Release);
    ROLE.store(state.role_of(me) as u8, Ordering::Release);
    s.view = state;
    s.got = Some(Instant::now());
}

/// The time left in the phase, as of now.
fn left_ms(s: &Shared) -> u32 {
    let gone = s.got.map_or(0, |at| at.elapsed().as_millis().min(u128::from(u32::MAX)) as u32);
    s.view.left_ms.saturating_sub(gone)
}

/// The words of `--coop-rules` that are about a party: `party`, `go` (the first round starts once two players are in),
/// `hide=<secs>`, `seek=<secs>`, `next=random|first|last` and `map=<1-15>`; any of them makes the session a party. Whether
/// `word` was one.
pub fn parse_word(launch: &mut Option<Launch>, word: &str) -> Result<bool, String> {
    let (name, value) = word.split_once('=').unwrap_or((word, ""));
    if !matches!(name, "party" | "go" | "hide" | "seek" | "next" | "map") {
        return Ok(false);
    }
    let launch = launch.get_or_insert(Launch { settings: Settings::default(), start: false });
    let number = || value.parse::<u16>().map_err(|_| format!("--coop-rules {name} takes a number, not {value}"));
    match name {
        "go" => launch.start = true,
        "hide" => launch.settings.hide_secs = number()?,
        "seek" => launch.settings.seek_secs = number()?,
        "map" => launch.settings.map = number()?.try_into().map_err(|_| "--coop-rules map takes 1 to 15".to_owned())?,
        "next" => {
            let rule = match value {
                "random" => 0,
                "first" => 1,
                "last" => 2,
                _ => return Err(format!("--coop-rules next takes random, first or last, not {value}")),
            };
            launch.settings.next = sb4_coop::party::Next::from_byte(rule).unwrap_or_default();
        }
        _ => {}
    }
    launch.settings = launch.settings.clamped();
    Ok(true)
}

/// The rules line of the player list, worded for a party when one is on.
pub(super) fn rules_line(line: String) -> String {
    if on() { line.replacen("Co-op", "Hide and Seek", 1) } else { line }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_party_words_of_the_rules_option() {
        let mut launch = None;
        assert_eq!(parse_word(&mut launch, "push"), Ok(false));
        assert!(launch.is_none());
        for word in ["party", "go", "hide=20", "seek=90", "next=last", "map=3"] {
            assert_eq!(parse_word(&mut launch, word), Ok(true));
        }
        let launch = launch.unwrap();
        assert!(launch.start);
        assert_eq!(
            launch.settings,
            Settings { map: 3, hide_secs: 20, seek_secs: 90, next: sb4_coop::party::Next::LastFound, seeker: sb4_coop::party::NO_SEEKER }
        );
        assert!(parse_word(&mut Some(launch), "hide=x").is_err());
        assert!(parse_word(&mut None, "next=sometimes").is_err());
    }

    #[test]
    fn a_time_is_put_inside_its_range() {
        let mut launch = None;
        parse_word(&mut launch, "hide=9000").unwrap();
        assert_eq!(launch.unwrap().settings.hide_secs, 120);
    }
}
