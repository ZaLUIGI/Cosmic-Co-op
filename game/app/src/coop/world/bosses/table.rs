//! The table of the shared bosses (`sync_bosses.txt`): by what name a stage places each, where its state lives in memory and where its
//! code is. The header of the file says what every key means.

use crate::region::span;
use sb4_code::here;
use std::ops::Range;
use std::sync::OnceLock;

/// A path from a boss actor: the offset of the pointer to read at each step.
pub type Path = Vec<u32>;

/// A value inside an object: the object the path leads to, the offset in it, and how many bytes it takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub via: Path,
    pub offset: u32,
    pub bytes: u32,
}

/// Actors that stand one after the other in memory: where the first is, what each takes and how many there are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Array {
    pub first: Path,
    pub size: u32,
    pub count: u32,
}

/// A list of actors that a boss's own code keeps: the object that has it, and where in it the list and their number are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    pub holder: Path,
    pub actors: u32,
    pub count: u32,
}

/// What the table says of one boss.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub name: String,
    pub states: Vec<Path>,
    pub actors: Vec<Path>,
    pub parts: Vec<Path>,
    pub hit_parts: Vec<Path>,
    /// Actors whose models are hidden and shown with its own.
    pub shown: Vec<Path>,
    pub scenes: Vec<Path>,
    pub live_scenes: Vec<Path>,
    pub sync: Vec<Field>,
    pub hp: Vec<Field>,
    pub calls: Vec<u32>,
    pub own: Vec<u32>,
    pub code: Range<u32>,
    pub demos: Vec<u32>,
    pub follow: Vec<u32>,
    /// The scene without which it is not made ready for its fight: a player who comes after it plays it first.
    pub entrance: Option<u32>,
    /// What it stays in once it is beaten, for one that never dies to the game.
    pub over: Option<u32>,
    /// Those of its scenes that only show a hit, and its code that shows one outside a scene.
    pub hit_scenes: Vec<u32>,
    pub hit_code: Vec<Range<u32>>,
    /// The messages its own parts send it: only the leader's boss takes them, its parts are the ones that count.
    pub own_messages: Vec<u32>,
    /// A nerve of a state, and the function that goes into it with the sound and the look of it.
    pub starts: Vec<(u32, u32)>,
    /// A scene that each player ends alone, and the fight it leads to: the first player in that fight leads.
    pub alone: Option<(u32, u32)>,
    /// Draws the damage of its first `hp` counter, which the game does only in the hit itself.
    pub wounds: Option<u32>,
    /// Its scenes are the game's own directed cutscenes, which cannot play as plain animations.
    pub whole: bool,
    /// What it throws and calls up: the groups that hold them, the lists of its own code, and the arrays.
    pub groups: Vec<Path>,
    pub lists: Vec<List>,
    /// The group whose actors keep the boss from their throw to their end, and where in them.
    pub owner: Option<(Path, u32)>,
    pub thrown: Vec<Array>,
    /// The code of those, where the player it asks for is the one the boss goes for.
    pub minion_code: Vec<Range<u32>>,
    /// A guest's own game decides a hit on it.
    pub local: bool,
    /// Where its running state is an actor picked by an index: the offset of the index and of the array of actors.
    pub active: Option<(u32, u32)>,
}

impl Config {
    /// Whether this code is the boss's own, or that of what it throws.
    pub fn asks_from(&self, code: u32) -> bool {
        self.code.contains(&code) || self.minion_code.iter().any(|range| range.contains(&code))
    }
}

/// The most entries an `*` in a path stands for, and the most bytes a field takes.
const MOST_IN_ARRAY: u32 = 32;
const MOST_FIELD_BYTES: u32 = 256;
const MOST_THROWN: u32 = 64;
/// What a pointer in an array takes.
const POINTER: u32 = 4;

fn hex(text: &str) -> Result<u32, String> {
    u32::from_str_radix(text, 16).map_err(|_| format!("`{text}` is not a number"))
}

fn items(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').filter(|item| !item.is_empty())
}

/// Places in the game, in this version of it.
fn addresses(value: &str) -> Result<Vec<u32>, String> {
    items(value).map(|item| here(hex(item)?).ok_or_else(|| format!("`{item}` is not in this version"))).collect()
}

fn path(value: &str) -> Result<Path, String> {
    value.split('>').filter(|step| !step.is_empty()).map(hex).collect()
}

/// A list of paths; `D0>18*6` is the six pointers of an array at that path.
fn paths(value: &str) -> Result<Vec<Path>, String> {
    let mut out = Vec::new();
    for item in items(value) {
        let Some((base, count)) = item.split_once('*') else {
            out.push(path(item)?);
            continue;
        };
        let base = path(base)?;
        let count: u32 = count.parse().map_err(|_| format!("`{item}` has no count"))?;
        for k in 0..count.min(MOST_IN_ARRAY) {
            out.push(base.iter().copied().chain([k * POINTER]).collect());
        }
    }
    Ok(out)
}

fn fields(value: &str) -> Result<Vec<Field>, String> {
    let mut out = Vec::new();
    for item in items(value) {
        let (location, bytes) = item.split_once(':').ok_or_else(|| format!("`{item}` has no size"))?;
        let mut via = path(location)?;
        let offset = via.pop().ok_or_else(|| format!("`{item}` has no offset"))?;
        let bytes: u32 = bytes.parse().map_err(|_| format!("`{item}` has no size"))?;
        let whole = matches!(bytes, 1 | 2) || (bytes % 4 == 0 && bytes > 0 && bytes <= MOST_FIELD_BYTES);
        if !whole {
            return Err(format!("`{item}` is not a size a field has"));
        }
        out.push(Field { via, offset, bytes });
    }
    Ok(out)
}

/// `DC:E8*8` is the eight actors of E8 bytes each at that path.
fn array(value: &str) -> Result<Array, String> {
    let (first, rest) = value.split_once(':').ok_or_else(|| format!("`{value}` has no size"))?;
    let (size, count) = pair(rest, '*')?;
    if size == 0 || count > MOST_THROWN {
        return Err(format!("`{value}` is not an array"));
    }
    Ok(Array { first: path(first)?, size, count })
}

fn pair(value: &str, between: char) -> Result<(u32, u32), String> {
    let (first, second) = value.split_once(between).ok_or_else(|| format!("`{value}` is not a pair"))?;
    Ok((hex(first)?, hex(second)?))
}

/// `C4:10:14` is an object, and where in it a list of actors and their number are.
fn list(value: &str) -> Result<List, String> {
    let (holder, at) = value.split_once(':').ok_or_else(|| format!("`{value}` is not a list"))?;
    let (actors, count) = pair(at, ':')?;
    Ok(List { holder: path(holder)?, actors, count })
}

/// `807D12E0:800B46F0` is two places in the game, in this version of it.
fn places(value: &str) -> Result<(u32, u32), String> {
    let (nerve, function) = value.split_once(':').ok_or_else(|| format!("`{value}` is not a pair"))?;
    match (&addresses(nerve)?[..], &addresses(function)?[..]) {
        (&[nerve], &[function]) => Ok((nerve, function)),
        _ => Err(format!("`{value}` is not a pair")),
    }
}

/// A stretch of the game's code, in this version of it.
fn range(value: &str) -> Result<Range<u32>, String> {
    pair(value, '-').map(|(first, end)| span(first..end))
}

/// One line of the table, without its comment.
fn line(text: &str) -> Result<Option<Config>, String> {
    let mut words = text.split_whitespace();
    let Some(name) = words.next() else { return Ok(None) };
    let mut config = Config { name: name.into(), ..Config::default() };
    for word in words {
        let (key, value) = word.split_once('=').ok_or_else(|| format!("`{word}` is not key=value"))?;
        match key {
            "states" => config.states = paths(value)?,
            "actors" => config.actors = paths(value)?,
            "parts" => config.parts = paths(value)?,
            "hitparts" => config.hit_parts = paths(value)?,
            "shown" => config.shown = paths(value)?,
            "scenes" => config.scenes = paths(value)?,
            "livescenes" => config.live_scenes = paths(value)?,
            "demos" => config.demos = addresses(value)?,
            "calls" => config.calls = addresses(value)?,
            "own" => config.own = addresses(value)?,
            "follow" => config.follow = addresses(value)?,
            "entrance" => config.entrance = addresses(value)?.first().copied(),
            "over" => config.over = addresses(value)?.first().copied(),
            "hitscenes" => config.hit_scenes = addresses(value)?,
            "hitcode" => config.hit_code = items(value).map(range).collect::<Result<_, _>>()?,
            "ownmessages" => config.own_messages = items(value).map(hex).collect::<Result<_, _>>()?,
            "starts" => config.starts = items(value).map(places).collect::<Result<_, _>>()?,
            "alone" => config.alone = Some(places(value)?),
            "wounds" => config.wounds = addresses(value)?.first().copied(),
            "cutscenes" if value == "whole" => config.whole = true,
            "active" => config.active = Some(pair(value, ':')?),
            "sync" => config.sync = fields(value)?,
            "hp" => config.hp = fields(value)?,
            "groups" => config.groups = paths(value)?,
            "lists" => config.lists = items(value).map(list).collect::<Result<_, _>>()?,
            "owner" => {
                let (group, offset) = value.split_once(':').ok_or_else(|| format!("`{value}` is not a pair"))?;
                config.owner = Some((path(group)?, hex(offset)?));
            }
            "thrown" => config.thrown = items(value).map(array).collect::<Result<_, _>>()?,
            "minioncode" => config.minion_code = items(value).map(range).collect::<Result<_, _>>()?,
            "hits" if value == "local" => config.local = true,
            "code" => config.code = range(value)?,
            _ => return Err(format!("`{key}` is not a key of the table")),
        }
    }
    Ok(Some(config))
}

fn parse(text: &str) -> Vec<Result<Config, String>> {
    let mut out = Vec::new();
    for l in text.lines() {
        match line(l.split('#').next().unwrap_or("")) {
            Ok(Some(config)) => out.push(Ok(config)),
            Ok(None) => {}
            Err(why) => out.push(Err(format!("{}: {why}", l.trim()))),
        }
    }
    out
}

/// Every boss of the table. A line that cannot be understood is left out, and said so.
pub fn all() -> &'static [Config] {
    static ALL: OnceLock<Vec<Config>> = OnceLock::new();
    ALL.get_or_init(|| {
        parse(include_str!("../sync_bosses.txt"))
            .into_iter()
            .filter_map(|line| line.map_err(|why| eprintln!("[coop] sync_bosses.txt, a line left out: {why}")).ok())
            .collect()
    })
}

/// The boss a stage places under this name.
pub fn named(name: &str) -> Option<&'static Config> {
    all().iter().find(|config| config.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb4_code::at;

    #[test]
    fn every_line_of_the_table_is_understood() {
        let lines = parse(include_str!("../sync_bosses.txt"));
        let wrong: Vec<_> = lines.iter().filter_map(|line| line.as_ref().err()).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!(lines.len(), 22);
        assert_eq!(all().len(), 22, "none is lost");
    }

    #[test]
    fn the_names_are_not_repeated() {
        let mut names: Vec<_> = all().iter().map(|c| c.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all().len());
    }

    #[test]
    fn a_boss_move_fits_in_a_message() {
        for config in all() {
            let words = 6 + config.sync.iter().chain(&config.hp).map(|f| f.bytes.div_ceil(4).max(1)).sum::<u32>();
            assert!(words <= 64, "{} {words}", config.name);
        }
    }

    #[test]
    fn every_boss_has_its_code_and_its_scenes() {
        for boss in all() {
            assert!(boss.code.start < boss.code.end, "{}", boss.name);
            assert!(!boss.demos.is_empty(), "{}", boss.name);
            assert!(boss.follow.iter().all(|nerve| boss.demos.contains(nerve)), "{}: follows a nerve that is no scene", boss.name);
        }
    }

    #[test]
    fn a_path_follows_pointers_and_a_star_stands_for_an_array() {
        assert_eq!(path("9C>18").unwrap(), [0x9C, 0x18]);
        let dragon = named("BellyDragon").unwrap();
        assert_eq!(dragon.actors.len(), 6);
        assert_eq!(dragon.actors[0], [0xD0, 0x18, 0]);
        assert_eq!(dragon.actors[5], [0xD0, 0x18, 20]);
    }

    #[test]
    fn a_field_is_a_path_and_an_offset_and_a_size() {
        let sandy = named("Sandy").unwrap();
        assert_eq!(sandy.hp[0], Field { via: vec![0x90, 0x10], offset: 0x10, bytes: 4 });
        assert_eq!(sandy.sync, [Field { via: vec![], offset: 0xCC, bytes: 16 }, Field { via: vec![], offset: 0xDC, bytes: 16 }]);
    }

    #[test]
    fn a_boss_with_states_for_actors_has_an_index() {
        assert_eq!(named("Dodoryu").unwrap().active, Some((0xD0, 0xD4)));
        assert_eq!(named("Dodoryu").unwrap().calls, [at(0x800C_1090), at(0x800C_2FF0)]);
        assert!(named("TwoLegs").unwrap().local);
    }

    #[test]
    fn what_a_boss_throws_is_an_array_of_actors() {
        assert_eq!(array("DC:E8*8").unwrap(), Array { first: vec![0xDC], size: 0xE8, count: 8 });
        assert!(array("DC:0*8").is_err() && array("DC:E8").is_err() && array("DC").is_err());
        let polta = named("Polta").unwrap();
        assert_eq!(polta.groups.len(), 3);
        assert_eq!(polta.owner, Some((polta.groups[1].clone(), 0x90)), "his rocks");
    }

    #[test]
    fn what_a_boss_shoots_is_a_list_of_actors() {
        assert_eq!(named("TwoLegs").unwrap().lists, [List { holder: vec![0xC4], actors: 0x10, count: 0x14 }]);
        assert!(list("C4").is_err() && list("C4:10").is_err());
    }

    #[test]
    fn a_nerve_is_started_by_a_function() {
        assert_eq!(places("807D12E0:800B46F0").unwrap(), (at(0x807D_12E0), at(0x800B_46F0)));
        assert!(places("807D12E0").is_err() && places("807D12E0:").is_err());
    }

    #[test]
    fn what_is_not_in_the_table_is_refused() {
        assert!(line("Boss states=A0 mood=bad").is_err());
        assert!(line("Boss states=A0 hits=far").is_err());
        assert!(line("Boss sync=90:3").is_err());
        assert!(line("Boss sync=90").is_err());
        assert!(line("Boss states=zz").is_err());
        assert!(line("Boss code=80000000").is_err());
        assert!(line("Boss loose").is_err());
        assert_eq!(line("   ").unwrap(), None);
    }
}
