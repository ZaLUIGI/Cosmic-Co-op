//! Online co-op: `--coop-host <port>` or `--coop-join <address>` starts a session with that name
//! (`--coop-name`). Every frame Mario's pose goes to the others, and theirs arrive; each other
//! player in the same stage is shown by a puppet (see [`puppet`]).

pub mod bubble;
mod bump;
mod chat;
mod dress;
mod dust;
mod dust_draw;
mod figure_make;
pub mod figure_models;
pub mod guest;
mod late_models;
pub mod leaving;
mod map;
pub mod party;
pub mod matrix;
mod place;
pub mod poses;
mod public;
mod puppet;
mod shadow;
mod sounds;
pub mod spectate;
mod squash;
mod tags;
mod visible;
mod warp_to;
mod water_bubble;
pub mod world;

pub use figure_make::first_existing;
pub use place::stage_text;
pub use public::{here, public_games, set_public};
pub use puppet::{MODEL_DATA, call, is_ram, joints_of, model_of, player_of, ram_word, read_string, write_string};
pub use sounds::sound_object;

use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sb4_coop::{Event, Glide, HostOptions, Info, PlayerState, RoomStatus, Rules, Session};
use sb4_render::coop_page::{Member, Mode, Room, Status};
use sb4_render::coop_panel::{self, Player, Racer};
use sb4_settings::{Character, CoopSettings};
use sb4_settings::product::NET_PORT;

/// How this copy of the game takes part.
#[derive(Clone, Debug)]
pub enum Start {
    /// On a port, with a room code from the server if one is named.
    Host { port: u16, server: Option<String> },
    Join(SocketAddr),
    JoinRoom { code: String, server: String },
}

/// `<port>`, or `<port>@<room server>` to have a room code.
pub fn parse_host(text: &str) -> Result<Start, String> {
    let (port, server) = text.split_once('@').map_or((text, None), |(port, server)| (port, Some(server.to_string())));
    let port = port.parse().map_err(|_| format!("--coop-host takes a port, not {text}"))?;
    Ok(Start::Host { port, server })
}

/// An address with its port, or `<room code>[@<room server>]`.
pub fn parse_join(text: &str) -> Result<Start, String> {
    let (code, server) = text.split_once('@').unwrap_or((text, sb4_coop::ROOM_SERVERS));
    if sb4_coop::is_code(code) {
        return Ok(Start::JoinRoom { code: code.to_string(), server: server.to_string() });
    }
    let bad = |_| format!("--coop-join takes a room code or an address like 127.0.0.1:27051, not {text}");
    text.parse().map(Start::Join).map_err(bad)
}

struct Coop {
    session: Session,
    /// The newest state of each other player, by id.
    players: HashMap<u8, PlayerState>,
    /// What is drawn of each of them.
    glides: HashMap<u8, Glide>,
    names: HashMap<u8, String>,
    name: String,
    hosting: bool,
    /// How many may play, as the host chose.
    most: usize,
    /// The room code a guest joined by.
    joined_by: Option<String>,
    /// A host that asked for a room code, and whether the log has it.
    with_room: bool,
    room_said: bool,
    /// Why the session is over.
    ended: Option<String>,
    /// What each other player said of themselves.
    infos: HashMap<u8, Info>,
    /// What this player last said of themselves.
    said: Option<Info>,
    /// The others' ping in milliseconds, asked for once in a while.
    pings: HashMap<u8, u16>,
    pinged: Option<Instant>,
    /// When the host's save was last looked at for a newer one.
    save_checked: Option<Instant>,
    /// The options the host last told the session.
    options_told: Option<HostOptions>,
}

impl Coop {
    /// Takes in what arrived.
    fn take_in(&mut self) {
        for event in self.session.poll() {
            match event {
                Event::Joined { id, name } => {
                    eprintln!("[coop] {name} joined (player {id})");
                    chat::joined(id, &name);
                    self.names.insert(id, name);
                }
                Event::Left { id } => {
                    let name = self.names.remove(&id).unwrap_or_default();
                    eprintln!("[coop] {name} left");
                    chat::left(&name);
                    self.players.remove(&id);
                    self.glides.remove(&id);
                    self.infos.remove(&id);
                }
                Event::State(state) => {
                    bump::note(&state);
                    self.glides.entry(state.player).or_default().note(&state);
                    self.players.insert(state.player, state);
                }
                Event::Info { id, info } => self.take_info(id, info),
                Event::Chat { from, text } => {
                    let character = self.infos.get(&from).map_or(Character::Mario, |info| Character::numbered(info.character));
                    chat::line(self.names.get(&from).map_or("?", String::as_str), character, &text);
                }
                Event::Welcome { rules, save } => {
                    set_rules(rules);
                    match save.as_deref().and_then(sb4_saves::format::why_not_a_save) {
                        Some(why) => self.finish(format!("The host's save cannot be used ({why}).")),
                        None => guest::welcomed(save),
                    }
                }
                Event::Options(options) => crate::conveniences::follow_host(Some(options)),
                Event::World { from, bytes } if sb4_coop::party::is_party(&bytes) => party::received(from, &bytes),
                Event::World { from, bytes } => world::received(from, bytes),
                Event::Refused(why) | Event::Closed(why) => self.finish(why),
            }
        }
    }

    /// The session is over, and why.
    fn finish(&mut self, why: String) {
        eprintln!("[coop] {why}");
        chat::ended(&why);
        self.players.clear();
        self.glides.clear();
        self.names.clear();
        self.infos.clear();
        leaving::session_over(&why);
        party::end();
        crate::conveniences::follow_host(None);
        self.ended = Some(why);
        ACTIVE.store(false, Ordering::Release);
        map::clear();
        coop_panel::set_players(Vec::new(), String::new());
    }

    /// How a host's room code stands.
    fn room(&self) -> Room {
        if !self.with_room {
            return Room::None;
        }
        match self.session.room() {
            RoomStatus { code: Some(code), .. } => Room::Code(code),
            RoomStatus { failed: Some(_), .. } => Room::Missing,
            _ => Room::Asked,
        }
    }

    /// Keeps what a player said of themselves, and says so when their mods are not ours.
    fn take_info(&mut self, id: u8, info: Info) {
        let new_mods = self.infos.get(&id).is_none_or(|old| old.mods != info.mods);
        if new_mods {
            chat::mods_differ(self.names.get(&id).map_or("Someone", String::as_str), &info.mods, place::local_mods());
        }
        self.infos.insert(id, info);
    }

    /// Tells the others where this player is when that changed, and shows the player list and the chat.
    fn publish(&mut self) {
        let Some(me) = self.session.my_id() else { return };
        let mine = place::info();
        if self.said.as_ref() != Some(&mine) {
            self.session.send_info(&mine);
            self.said = Some(mine.clone());
        }
        if self.pinged.is_none_or(|at| at.elapsed() >= PING_EVERY) {
            self.pings = self.session.pings().into_iter().collect();
            self.pinged = Some(Instant::now());
        }
        if self.hosting {
            self.session.set_listing(self.listing(&mine));
        }
        chat::send_typed(&self.session, &self.name);
        party::step(self);
        coop_panel::set_players(self.players_list(me, &mine), party::rules_line(place::rules_line(rules())));
        let room = self.room();
        if let Room::Code(code) = &room
            && !std::mem::replace(&mut self.room_said, true)
        {
            eprintln!("[coop] room code {code}");
        }
        coop_panel::set_room(room);
        party::publish(self, me);
        coop_panel::set_race(self.race_rows(me, &mine));
    }

    /// Who is in the race for stars, when there is one: stars not shared, two players or more, and this player in a stage.
    fn race_rows(&self, me: u8, mine: &Info) -> Vec<Racer> {
        if rules().shared_stars || self.names.is_empty() || !place::in_stage(&mine.stage) {
            return Vec::new();
        }
        let mut ids: Vec<u8> = self.names.keys().copied().filter(|&id| id != me).chain([me]).collect();
        ids.sort();
        let unknown = Info::default();
        ids.into_iter()
            .map(|id| {
                let you = id == me;
                let info = if you { mine } else { self.infos.get(&id).unwrap_or(&unknown) };
                let name = if you { &self.name } else { &self.names[&id] };
                Racer { name: name.clone(), face: place::face(info), stars: info.stars, you }
            })
            .collect()
    }

    /// Tells the others the options this player's game decides for them, when they changed.
    fn share_options(&mut self) {
        let options = crate::conveniences::options_to_share();
        if self.hosting && self.options_told != Some(options) {
            self.session.set_options(options);
            self.options_told = Some(options);
        }
    }

    /// Gives the players who join from now on the host's save as the game saved it last.
    fn keep_host_save(&mut self) {
        if !self.hosting || self.save_checked.is_some_and(|at| at.elapsed() < SAVE_EVERY) {
            return;
        }
        self.save_checked = Some(Instant::now());
        if let Some(save) = crate::saves::newer_save() {
            self.session.set_save(save);
        }
    }

    fn players_list(&self, me: u8, mine: &Info) -> Vec<Player> {
        let mut ids: Vec<u8> = self.names.keys().copied().filter(|&id| id != me).chain([me]).collect();
        ids.sort();
        let unknown = Info::default();
        ids.into_iter()
            .map(|id| {
                let you = id == me;
                let name = if you { &self.name } else { &self.names[&id] };
                let info = if you { mine } else { self.infos.get(&id).unwrap_or(&unknown) };
                let mut row = place::player(id, name, info, you, if you { None } else { self.pings.get(&id).copied() });
                warp_to::allow(&mut row, info);
                party::mark(&mut row);
                row
            })
            .collect()
    }
}

static COOP: Mutex<Option<Coop>> = Mutex::new(None);
/// Set once a session runs: the hooks do nothing without one.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// This player hosts the session that runs.
static HOSTING: AtomicBool = AtomicBool::new(false);
/// The session's rules, packed into a byte so that the hooks can ask for them without a lock.
static RULES: AtomicU8 = AtomicU8::new(DEFAULT_RULES);
/// Rules::default(): stars shared, touching bounces.
const DEFAULT_RULES: u8 = 0b011;

/// Counts the sessions, so that a session's thread knows when it is not the current one's.
static RUN: AtomicU64 = AtomicU64::new(0);

pub const MOST_PLAYERS: usize = 16;

/// How often the session is looked after when the game does not ask for it (on the title, say).
const TICK: Duration = Duration::from_millis(50);
const PING_EVERY: Duration = Duration::from_secs(1);
const SAVE_EVERY: Duration = Duration::from_secs(1);

pub fn start(how: &Start, name: &str, players: usize, rules: Rules, launch: Option<party::Launch>) -> Result<(), String> {
    // The last one's port is free again only once it is gone.
    leave();
    place::reset_stars();
    let session = match how {
        Start::Host { port, server: None } => Session::host(*port, name, players, rules, crate::saves::current_save()),
        Start::Host { port, server: Some(server) } => {
            Session::host_room(*port, server, name, players, rules, crate::saves::current_save())
        }
        Start::JoinRoom { code, server } => Session::join_room(server, code, name),
        Start::Join(addr) => Session::join(*addr, name),
    }
    .map_err(|e| format!("co-op: {e}"))?;
    match how {
        Start::Host { .. } => eprintln!("[coop] hosting on port {} as {name}", session.local_port()),
        Start::Join(addr) => eprintln!("[coop] joining {addr} as {name}"),
        Start::JoinRoom { code, .. } => eprintln!("[coop] joining room {code} as {name}"),
    }
    let hosting = matches!(how, Start::Host { .. });
    HOSTING.store(hosting, Ordering::Release);
    set_rules(if hosting { rules } else { Rules::default() });
    party::begin(hosting, launch);
    *COOP.lock().unwrap() = Some(Coop {
        session,
        players: HashMap::new(),
        glides: HashMap::new(),
        names: HashMap::new(),
        name: name.to_string(),
        hosting,
        most: players,
        joined_by: match how {
            Start::JoinRoom { code, .. } => Some(code.to_ascii_uppercase()),
            _ => None,
        },
        with_room: matches!(how, Start::Host { server: Some(_), .. }),
        room_said: false,
        ended: None,
        infos: HashMap::new(),
        said: None,
        pings: HashMap::new(),
        pinged: None,
        save_checked: None,
        options_told: None,
    });
    ACTIVE.store(true, Ordering::Release);
    let run = RUN.load(Ordering::Acquire);
    std::thread::spawn(move || {
        while ACTIVE.load(Ordering::Acquire) && RUN.load(Ordering::Acquire) == run {
            look_after();
            std::thread::sleep(TICK);
        }
    });
    Ok(())
}

/// Takes in what arrived and shows the players, whether or not a stage is running.
fn look_after() {
    let mut guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_mut() else { return };
    coop.take_in();
    if coop.ended.is_none() {
        coop.publish();
        coop.keep_host_save();
        coop.share_options();
    }
}

/// Starts a session as the Host Co-op or Join Co-op page has it.
pub fn start_from_page(host: bool, settings: &CoopSettings) -> Result<(), String> {
    let name = settings.name.trim();
    let name = if name.is_empty() { "Player" } else { name };
    if host {
        set_public(settings.public);
        let problem = |_| format!("Port {} is already in use on this PC.", settings.port);
        let launch = settings.party.then(|| party::Launch { settings: sb4_coop::party::Settings::from(settings), start: false });
        let how = Start::Host { port: settings.port, server: Some(sb4_coop::ROOM_SERVERS.to_string()) };
        return start(&how, name, settings.players.into(), settings.into(), launch).map_err(problem);
    }
    let address = settings.address.trim();
    if sb4_coop::is_code(address) {
        let how = Start::JoinRoom { code: address.to_string(), server: sb4_coop::ROOM_SERVERS.to_string() };
        return start(&how, name, MOST_PLAYERS, Rules::default(), None);
    }
    let found = address.to_socket_addrs().or_else(|_| (address, NET_PORT).to_socket_addrs());
    let found = found.ok().and_then(|mut all| all.find(SocketAddr::is_ipv4));
    let address = found.ok_or("That doesn't look like a room code. Check it with your friend.")?;
    start(&Start::Join(address), name, MOST_PLAYERS, Rules::default(), None)
}

pub fn leave() {
    ACTIVE.store(false, Ordering::Release);
    HOSTING.store(false, Ordering::Release);
    set_rules(Rules::default());
    party::end();
    guest::forget();
    crate::conveniences::follow_host(None);
    RUN.fetch_add(1, Ordering::AcqRel);
    *COOP.lock().unwrap() = None;
    map::clear();
    coop_panel::set_players(Vec::new(), String::new());
}

pub fn status() -> Status {
    let mut guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_mut() else { return Status::default() };
    coop.take_in();
    if let Some(why) = &coop.ended {
        return Status { mode: Mode::Failed, message: why.clone(), ..Status::default() };
    }
    let mode = match coop.session.my_id() {
        _ if coop.hosting => Mode::Hosting,
        Some(_) => Mode::Connected,
        None => Mode::Joining,
    };
    let mut others: Vec<_> = coop.names.iter().collect();
    others.sort();
    let me = Member { name: coop.name.clone(), face: crate::character::portrait() };
    let face = |id: &u8| coop.infos.get(id).map(place::face).unwrap_or_default();
    let players = std::iter::once(me).chain(others.into_iter().map(|(id, name)| Member { name: name.clone(), face: face(id) })).collect();
    Status { mode, players, room: coop.room(), ..Status::default() }
}

/// What the host chose for this session.
pub fn rules() -> Rules {
    unpack(RULES.load(Ordering::Relaxed))
}

/// In a race for stars each player's world is their own: the others are seen in it, and nothing they do changes it.
pub fn worlds_apart() -> bool {
    !rules().shared_stars && !party::on()
}

fn set_rules(rules: Rules) {
    RULES.store(pack(Rules { touching: rules.touching.min(Rules::MOST_TOUCHING), ..rules }), Ordering::Relaxed);
}

fn pack(rules: Rules) -> u8 {
    u8::from(rules.shared_stars) | rules.touching << 1
}

fn unpack(bits: u8) -> Rules {
    Rules { shared_stars: bits & 1 != 0, touching: bits >> 1 }
}

/// The rules as `--coop-rules` words them: `race,push`, in any order, none needed. A Hide and Seek party has words too: see
/// [`party::parse_word`].
pub fn parse_rules(text: &str) -> Result<(Rules, Option<party::Launch>), String> {
    let mut rules = Rules::default();
    let mut launch = None;
    for word in text.split(',').map(str::trim) {
        if party::parse_word(&mut launch, word)? {
            continue;
        }
        match word {
            "shared" => rules.shared_stars = true,
            "race" => rules.shared_stars = false,
            "off" => rules.touching = 0,
            "bounce" => rules.touching = 1,
            "push" => rules.touching = 2,
            _ => return Err(format!("--coop-rules takes shared or race, off, bounce or push, or party, go, hide=, seek=, next=, map=, not {word}")),
        }
    }
    Ok((rules, launch))
}

/// This player got a Power Star: the race scoreboard counts it, once.
pub fn add_star(id: u32) {
    place::add_star(id);
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// This player hosts the session.
pub fn hosting() -> bool {
    HOSTING.load(Ordering::Acquire)
}

/// Ends the session at once, for a reason of this player's own game.
pub fn end(why: String) {
    if let Some(coop) = COOP.lock().unwrap().as_mut() {
        coop.finish(why);
    }
}

/// The host's name, as the other players see it.
pub fn host_name() -> String {
    name_of(place::HOST)
}

/// The game plays on another save now: that is what the players who join from now on get.
pub fn host_save_changed() {
    let mut guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_mut().filter(|coop| coop.hosting) else { return };
    if let Some(save) = crate::saves::current_save() {
        coop.session.set_save(save);
    }
}

fn name_of(player: u8) -> String {
    COOP.lock().unwrap().as_ref().and_then(|coop| coop.names.get(&player).cloned()).unwrap_or_default()
}

/// The other players and who they play as.
fn characters() -> Vec<(u8, Character)> {
    let guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_ref() else { return Vec::new() };
    let mut found: Vec<_> = coop.infos.iter().filter(|(id, _)| coop.names.contains_key(id)).map(|(id, info)| (*id, place::face(info).character)).collect();
    found.sort_by_key(|(id, _)| *id);
    found
}

/// These players as they are to be seen and heard: moving evenly, however their states arrive.
fn glided(players: &HashMap<u8, PlayerState>) -> HashMap<u8, PlayerState> {
    let mut guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_mut() else { return HashMap::new() };
    let shown: HashMap<_, _> = coop.glides.iter_mut().filter_map(|(&id, glide)| Some((id, glide.next()?))).collect();
    shown.into_iter().filter(|(id, _)| players.contains_key(id)).collect()
}

/// Takes in what arrived, then sends this frame's state, if there is one. Gives back the others who are in this scenario.
fn exchange(ours: Option<PlayerState>) -> HashMap<u8, PlayerState> {
    if let Some(state) = &ours {
        place::seen(&state.stage, state.scenario);
    }
    let scenario = ours.as_ref().map(|state| state.scenario);
    let mut guard = COOP.lock().unwrap();
    let Some(coop) = guard.as_mut() else { return HashMap::new() };
    coop.take_in();
    if let Some(mut state) = ours {
        if let Some(id) = coop.session.my_id() {
            state.player = id;
            coop.session.send_state(&state);
        }
    }
    coop.players.iter().filter(|(id, state)| scenario.is_none_or(|n| state.scenario == n) && !party::unseen(**id)).map(|(&id, state)| (id, state.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_come_back_from_their_byte() {
        for touching in 0..=Rules::MOST_TOUCHING {
            for shared_stars in [true, false] {
                let rules = Rules { shared_stars, touching };
                assert_eq!(unpack(pack(rules)), rules);
            }
        }
        assert_eq!(unpack(DEFAULT_RULES), Rules::default());
    }

    #[test]
    fn the_rules_option_names_what_it_changes() {
        assert_eq!(parse_rules("race,push"), Ok((Rules { shared_stars: false, touching: 2 }, None)));
        assert_eq!(parse_rules("off"), Ok((Rules { touching: 0, ..Rules::default() }, None)));
        assert!(parse_rules("race,fast").is_err());
    }
}
