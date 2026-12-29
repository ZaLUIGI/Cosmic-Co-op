//! The player list's buttons, and the warp: to just above another player when they are in this stage, and through a change of
//! stage first when they are not. The warp waits for the stage to be there and for Mario to have landed, and gives up after a
//! while.

use std::sync::Mutex;

use sb4_coop::Info;
use sb4_render::coop_panel::{self, Player, Request};
use sb4_runtime::{Cpu, Mem};

use super::puppet::{call, is_ram};
use super::{COOP, party, place, spectate};

unsafe extern "Rust" {
    /// `MR::setPlayerPosAndWait(const TVec3f&, bool)`: Mario put down there.
    safe fn fn_8004fbf0(c: &mut Cpu);
    /// `MarioActor::updateGravityVec(this, bool, bool)`.
    safe fn fn_803b9b60(c: &mut Cpu);
    /// `GameSequenceFunction::requestChangeStageMarioFaceShip(0, scenario)`.
    safe fn fn_804d63f0(c: &mut Cpu);
    /// `GameSequenceFunction::requestChangeStage(name, scenario, selected, idInfo)`.
    safe fn fn_804d8410(c: &mut Cpu);
    /// `MR::setRestartMarioNo(idInfo)`, without the world's hook: a stage change is no checkpoint.
    safe fn orig_fn_800251e0(c: &mut Cpu);
    /// `GameSequenceInGame::setInStage(this, name)`.
    safe fn fn_804b3f00(c: &mut Cpu);
}

/// Frames a warp waits for the other player's stage and for Mario to land.
const WAIT_FRAMES: u32 = 1200;
/// Frames after asking for a stage before it is asked for again.
const STAGE_CHANGE_FRAMES: u32 = 600;
/// How far above the other player Mario is put down.
const ABOVE: f32 = 120.0;

/// The Starship's plain visit, as the game falls back to after a stage: its scenario comes from the story.
const PLAIN_VISIT: u32 = u32::MAX;
/// The game keeps 0x30 bytes of a stage's name, the end mark included.
const LONGEST_NAME: usize = 47;
const MOST_SCENARIO: i32 = 32;

/// `MarioActor`: Mario's own object, and whether he is carried; in Mario, his status bits.
const MARIO_MARIO: u32 = 0x584;
const MARIO_CARRIED: u32 = 0xE24;
const MARIO_STATUS: u32 = 0x0C;
const STATUS_ON_GROUND: u32 = 0x4000_0000;

/// From `r13`, where the game's sequence is reached: three loads, as `GameSequenceFunction` does.
const SEQUENCE_ROOT: u32 = (-25980i32) as u32;
const SEQUENCE_HOLDER: u32 = 12;
/// `GameSequence`'s holder of the in-game part.
const SEQUENCE_IN_GAME: u32 = 16;

/// What the stage change puts on the stack: a `JMapIdInfo` (two words), then the name.
const STAGE_SCRATCH: u32 = 64;
const ID_INFO: u32 = 8;
const NAME: u32 = 16;
/// What a put-down puts on the stack: the place, three floats.
const PLACE_SCRATCH: u32 = 32;

struct Warp {
    /// The player Mario is to be put down by.
    to: Option<u8>,
    /// Frames left before the warp is given up.
    wait: u32,
    /// Frames left before another stage change is asked for.
    stage_wait: u32,
    /// Mario has stood on the ground since this scene began.
    landed: bool,
}

static WARP: Mutex<Warp> = Mutex::new(Warp { to: None, wait: 0, stage_wait: 0, landed: false });

/// What a warp does next.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    GiveUp,
    /// Both are on the Starship at other points of the story: each player's ship is their own save's, so Mario stays on his.
    OtherStarship,
    /// The other player is in another stage: go there.
    Travel,
    Wait,
    Land,
}

/// What a warp to a player at `there` (their stage and scenario, if they are anywhere) does next from `here`.
fn next(here: (&str, u8), there: Option<(&str, i32)>, time_left: bool, landed: bool) -> Next {
    let Some((galaxy, scenario)) = there.filter(|_| time_left) else { return Next::GiveUp };
    let same_stage = here.0 == galaxy;
    let same_scenario = i32::from(here.1) == scenario;
    if same_stage && !same_scenario && galaxy == place::SHIP {
        Next::OtherStarship
    } else if !same_stage || !same_scenario {
        if galaxy.is_empty() { Next::Wait } else { Next::Travel }
    } else if landed {
        Next::Land
    } else {
        Next::Wait
    }
}

/// A stage's name comes from the other player: only what a stage is called, and short enough to keep.
fn fits(name: &str) -> bool {
    name.len() <= LONGEST_NAME && !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn scenario_of(scenario: i32) -> u32 {
    scenario.clamp(1, MOST_SCENARIO) as u32
}

/// Where Mario is put down by a player whose model stands on `base` (3x4, row-major): above them along their up.
fn landing(base: &[f32; 12]) -> [f32; 3] {
    let up = [base[1], base[5], base[9]];
    let length = up.iter().map(|v| v * v).sum::<f32>().sqrt();
    let up = if length.is_finite() && length > 1e-3 { up.map(|v| v / length) } else { [0.0, 1.0, 0.0] };
    [0, 1, 2].map(|row| base[row * 4 + 3] + up[row] * ABOVE)
}

/// Mario stands on the ground and is not carried.
pub(super) fn standing(mem: Mem, mario: u32) -> bool {
    let body = mem.r32(mario + MARIO_MARIO);
    is_ram(body + MARIO_STATUS, 4) && mem.r32(body + MARIO_STATUS) & STATUS_ON_GROUND != 0 && !carried(mem, mario)
}

fn carried(mem: Mem, mario: u32) -> bool {
    mem.r8(mario + MARIO_CARRIED) != 0
}

/// Marks what the player list's buttons can do for the player in a row.
pub(super) fn allow(row: &mut Player, info: &Info) {
    let somewhere = !row.you && !info.stage.is_empty();
    row.can_warp = somewhere;
    row.can_spectate = somewhere;
    row.watched = spectate::watched(row.id);
}

/// A new scene: Mario has not landed in it yet, and a warp still wanted has all its time again.
pub(super) fn scene_made() {
    let mut warp = WARP.lock().unwrap();
    warp.landed = false;
    if warp.to.is_some() {
        warp.wait = WAIT_FRAMES;
    }
}

/// The game's frame, while Mario updates: answers the list's buttons, and goes on with the warp asked for.
pub(super) fn frame(c: &mut Cpu, stage: &str, scenario: u8, mario: u32) {
    answer_list();
    let step = {
        let mut warp = WARP.lock().unwrap();
        warp.stage_wait = warp.stage_wait.saturating_sub(1);
        if !place::in_stage(stage) {
            return;
        }
        if !warp.landed {
            warp.landed = standing(c.mem, mario);
        }
        let Some(to) = warp.to else { return };
        warp.wait = warp.wait.saturating_sub(1);
        let target = look_for(to);
        let there = target.as_ref().map(|t| (t.stage.as_str(), t.scenario));
        let mut step = next((stage, scenario), there, warp.wait > 0, warp.landed);
        let unplaced = target.as_ref().is_some_and(|t| t.base.is_none());
        if (step == Next::Travel && warp.stage_wait > 0) || (step == Next::Land && unplaced) {
            step = Next::Wait;
        }
        match step {
            Next::Travel => warp.stage_wait = STAGE_CHANGE_FRAMES,
            Next::Wait => {}
            Next::GiveUp | Next::OtherStarship | Next::Land => warp.to = None,
        }
        target.map(|target| (step, target))
    };
    let Some((step, target)) = step else { return };
    match step {
        Next::OtherStarship => coop_panel::notice(&format!("{}'s Starship is at another point in the story: you stay on yours", target.name)),
        Next::Travel => travel(c, &target),
        Next::Land => land(c, mario, &target),
        Next::GiveUp | Next::Wait => {}
    }
}

fn answer_list() {
    match coop_panel::take_request() {
        Some(Request::Warp(player)) => {
            let mut warp = WARP.lock().unwrap();
            (warp.to, warp.wait) = (Some(player), WAIT_FRAMES);
        }
        Some(Request::Spectate(player)) => spectate::toggle(player),
        Some(Request::Party(command)) => party::command(command),
        Some(Request::CopyRoom) => {}
        None => {}
    }
}

/// Where another player is: their name, stage and scenario, and where their model stands, when it is known.
struct Target {
    name: String,
    stage: String,
    scenario: i32,
    base: Option<[f32; 12]>,
}

fn look_for(player: u8) -> Option<Target> {
    let guard = COOP.lock().unwrap();
    let coop = guard.as_ref()?;
    let info = coop.infos.get(&player)?;
    let name = coop.names.get(&player).cloned().unwrap_or_default();
    Some(Target { name, stage: info.stage.clone(), scenario: info.scenario, base: coop.players.get(&player).map(|state| state.base) })
}

fn travel(c: &mut Cpu, target: &Target) {
    if target.stage != place::SHIP && !fits(&target.stage) {
        return;
    }
    coop_panel::notice(&format!("going to {}'s stage", target.name));
    go_to_stage(c, &target.stage, scenario_of(target.scenario));
}

/// Has the game go to this stage, whatever it is doing. The Starship has its own way in: the plain one leaves the
/// game's star counts unread and the coin counter reads them as it appears.
pub(super) fn go_to_stage(c: &mut Cpu, name: &str, scenario: u32) {
    let saved = c.save_registers();
    if name == place::SHIP {
        call(c, fn_804d63f0, &[0, PLAIN_VISIT]);
    } else {
        change_stage(c, name, scenario);
    }
    c.restore_registers(&saved);
}

/// Has the game go to the stage as it does when a galaxy is picked, with the place Mario starts from on a death the stage's own.
fn change_stage(c: &mut Cpu, name: &str, scenario: u32) {
    let sequence = game_sequence(c.mem, c.r[13]);
    let in_game = c.mem.r32(sequence + SEQUENCE_IN_GAME);
    c.r[1] -= STAGE_SCRATCH;
    let (id_info, text) = (c.r[1] + ID_INFO, c.r[1] + NAME);
    c.mem.w32(id_info, 0);
    c.mem.w32(id_info + 4, 0);
    c.mem.write_bytes(text, name.as_bytes());
    c.mem.w8(text + name.len() as u32, 0);
    call(c, fn_804d8410, &[text, scenario, scenario, id_info]);
    call(c, orig_fn_800251e0, &[id_info]);
    // Without this the game believes Mario is on the Starship, and takes him back there after a death.
    call(c, fn_804b3f00, &[in_game, text]);
    c.r[1] += STAGE_SCRATCH;
}

/// Where the game's sequence is: the three loads `GameSequenceFunction` makes.
fn game_sequence(mem: Mem, r13: u32) -> u32 {
    let holder = mem.r32(r13.wrapping_add(SEQUENCE_ROOT));
    mem.r32(mem.r32(holder + SEQUENCE_HOLDER))
}

fn land(c: &mut Cpu, mario: u32, target: &Target) {
    if carried(c.mem, mario) {
        coop_panel::notice("Can't warp while riding");
        return;
    }
    let Some(base) = target.base else { return };
    put_down(c, mario, landing(&base));
    spectate::reset_camera();
    coop_panel::notice(&format!("warped to {}", target.name));
}

/// Puts Mario down at `at`.
pub(super) fn put_down(c: &mut Cpu, mario: u32, at: [f32; 3]) {
    c.r[1] -= PLACE_SCRATCH;
    let room = c.r[1] + 8;
    for (i, v) in at.into_iter().enumerate() {
        c.mem.wf32(room + 4 * i as u32, v);
    }
    call(c, fn_8004fbf0, &[room, 1]);
    call(c, fn_803b9b60, &[mario, 1, 1]);
    c.r[1] += PLACE_SCRATCH;
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: (&str, u8) = ("HoneyBeeKingdomGalaxy", 2);

    #[test]
    fn a_stage_name_from_the_network_is_only_kept_when_it_is_a_stage_name() {
        assert!(fits("HoneyBeeKingdomGalaxy"));
        assert!(!fits(""));
        assert!(!fits("Honey Bee"));
        assert!(!fits("../Galaxy"));
        assert!(fits(&"A".repeat(LONGEST_NAME)));
        assert!(!fits(&"A".repeat(LONGEST_NAME + 1)));
    }

    #[test]
    fn a_scenario_stays_between_the_first_and_the_most() {
        assert_eq!([scenario_of(-3), scenario_of(0), scenario_of(4), scenario_of(900)], [1, 1, 4, 32]);
    }

    #[test]
    fn mario_is_put_down_above_the_other_player_along_their_up() {
        let level = [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 20.0, 0.0, 0.0, 1.0, 30.0];
        assert_eq!(landing(&level), [10.0, 20.0 + ABOVE, 30.0]);
        // On a wall the planet's up points along x, and the length of the matrix's column does not matter.
        let wall = [0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(landing(&wall), [ABOVE, 5.0, 0.0]);
        assert_eq!(landing(&[0.0; 12]), [0.0, ABOVE, 0.0], "an empty matrix is level");
    }

    #[test]
    fn a_warp_follows_the_other_player_land_or_stage() {
        let here = |there, left, landed| next(HOME, there, left, landed);
        assert_eq!(here(None, true, true), Next::GiveUp, "they left the session");
        assert_eq!(here(Some((HOME.0, 2)), false, true), Next::GiveUp, "out of time");
        assert_eq!(here(Some((HOME.0, 2)), true, false), Next::Wait, "Mario has not landed");
        assert_eq!(here(Some((HOME.0, 2)), true, true), Next::Land);
        assert_eq!(here(Some((HOME.0, 3)), true, true), Next::Travel, "another scenario is another stage");
        assert_eq!(here(Some(("GoldLeafGalaxy", 1)), true, true), Next::Travel);
        assert_eq!(here(Some(("", 0)), true, true), Next::Wait, "they are in the menus");
    }

    #[test]
    fn two_players_on_starships_of_other_stories_stay_apart() {
        let ship = place::SHIP;
        assert_eq!(next((ship, 1), Some((ship, 2)), true, true), Next::OtherStarship);
        assert_eq!(next((ship, 2), Some((ship, 2)), true, true), Next::Land);
        assert_eq!(next(HOME, Some((ship, 2)), true, true), Next::Travel);
    }
}
