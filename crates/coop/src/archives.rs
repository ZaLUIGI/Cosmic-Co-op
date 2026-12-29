//! The game's model archives by the names players send them under: which of them show the same
//! skeleton, which one a puppet picks for what a player shows, and the copies puppets are made from.

use crate::Part;

pub const MARIO: &str = "Mario";
pub const LUIGI: &str = "Luigi";
pub const MARIO_FACE: &str = "MarioFace";
pub const LUIGI_FACE: &str = "LuigiFace";
pub const HAND_L: &str = "MarioHandL";
pub const HAND_R: &str = "MarioHandR";
pub const YOSHI: &str = "Yoshi";
pub const YOSHI_HAND_L: &str = "YoshiHandL";
pub const YOSHI_HAND_R: &str = "YoshiHandR";
/// What Yoshi wears with a power-up; its part's pose is the number of the form, also of one that has no pieces.
pub const YOSHI_SUIT: &str = "YoshiSuit";
pub const STAR_BALL: &str = "Tamakoro";
pub const FLUZZARD: &str = "GliBird";

/// Mario's and Luigi's models, and what a puppet is made of for each.
pub const MARIO_SET: [&str; 4] = [MARIO, MARIO_FACE, HAND_L, HAND_R];
pub const LUIGI_SET: [&str; 4] = [LUIGI, LUIGI_FACE, HAND_L, HAND_R];
pub const YOSHI_SET: [&str; 3] = [YOSHI, YOSHI_HAND_L, YOSHI_HAND_R];
/// What a puppet has for a player who is Yoshi.
pub const PLAYED_YOSHI_SET: [&str; 4] = [YOSHI, YOSHI_HAND_L, YOSHI_HAND_R, YOSHI_SUIT];

/// The game's Toad, whose colour an animation shows.
pub const TOAD: &str = "Kinopio";
/// The characters' models: each is a whole body with a skeleton of its own.
pub const COSTUMES: [&str; 10] = [
    TOAD,
    "ScoreAttackMan",
    "Wario",
    "Waluigi",
    "PlayerPrincessLuigi",
    "PlayerPeach",
    "PlayerPeachFire",
    "PlayerRosetta",
    "PlayerRosettaFire",
    "PlayerDaisy",
];

/// `MarioActor`'s player modes that change how he is drawn.
const MODE_BEE: u16 = 4;
const MODE_SPRING: u16 = 5;
pub const MODE_BOO: u16 = 6;
pub const MODE_YOSHI: u16 = 10;
const MODE_CLOUD: u16 = 12;
const MODE_ROCK: u16 = 13;

/// The suits that are a whole body with Mario's skeleton.
const POWER_BODIES: [&str; 8] = ["BeeMario", "BeeLuigi", "HopperMario", "HopperLuigi", "CloudMario", "CloudLuigi", "RockMario", "RockLuigi"];
pub const ROCK_BODIES: [&str; 2] = ["RockMario", "RockLuigi"];
const BOO_PREFIX: &str = "Teresa";
const BOOS: [&str; 3] = ["TeresaMario", "TeresaLuigi", ENEMY_BOO];
/// The Boo of the enemies, which a princess is.
pub const ENEMY_BOO: &str = "Teresa";
/// What a character's Boo wears: a crown with hair, or a face.
const CROWNS: [&str; 5] = ["PeachCrown", "DaisyCrown", "RosettaCrown", "WarioFace", "WaluigiFace"];

/// Archives the launcher copies once each, and once more for each player slot.
const COPIED: [&str; 20] = [
    "Mario",
    "MarioFace",
    "MarioHandL",
    "MarioHandR",
    "Luigi",
    "LuigiFace",
    "Tamakoro",
    "GliBird",
    "WaterBullet",
    "TeresaMario",
    "TeresaLuigi",
    "Teresa",
    "RockMario",
    "RockLuigi",
    "HopperMario",
    "HopperLuigi",
    YOSHI,
    YOSHI_HAND_L,
    YOSHI_HAND_R,
    YOSHI_SUIT,
];
const SLOTTED: [&str; 11] =
    ["Mario", "Luigi", "TeresaMario", "TeresaLuigi", "Teresa", "RockMario", "RockLuigi", YOSHI, YOSHI_HAND_L, YOSHI_HAND_R, YOSHI_SUIT];
pub const SLOTS: usize = 4;

/// The model Mario or Luigi wears for a player mode that has one of its own: a suit, or the Boo alone.
pub fn power_body(mode: u16, luigi: bool) -> Option<&'static str> {
    let (mario, luigi_name) = match mode {
        MODE_BEE => ("BeeMario", "BeeLuigi"),
        MODE_SPRING => ("HopperMario", "HopperLuigi"),
        MODE_BOO => ("TeresaMario", "TeresaLuigi"),
        MODE_CLOUD => ("CloudMario", "CloudLuigi"),
        MODE_ROCK => ("RockMario", "RockLuigi"),
        _ => return None,
    };
    Some(if luigi { luigi_name } else { mario })
}

pub fn is_power_body(archive: &str) -> bool {
    POWER_BODIES.contains(&archive)
}

pub fn is_boo(archive: &str) -> bool {
    archive.starts_with(BOO_PREFIX)
}

/// The rides a stage places, which every puppet in it carries a model of.
pub fn stage_rides(stage: &str) -> &'static [&'static str] {
    match stage {
        "TamakoroPlanetGalaxy" | "TamakoroSliderGalaxy" => &[STAR_BALL],
        "JungleGliderGalaxy" | "ChallengeGliderGalaxy" => &[FLUZZARD],
        _ => &[],
    }
}

/// Whether a player can show a part of this archive: a name out of the network is not looked for among the game's files otherwise.
pub fn is_shown(archive: &str) -> bool {
    MARIO_SET.contains(&archive)
        || LUIGI_SET.contains(&archive)
        || PLAYED_YOSHI_SET.contains(&archive)
        || COSTUMES.contains(&archive)
        || CROWNS.contains(&archive)
        || BOOS.contains(&archive)
        || is_power_body(archive)
        || [STAR_BALL, FLUZZARD].contains(&archive)
}

fn is_body(archive: &str) -> bool {
    archive == MARIO || archive == LUIGI || is_power_body(archive)
}

fn is_face(archive: &str) -> bool {
    archive == MARIO_FACE || archive == LUIGI_FACE
}

/// Whether one joint after the first shows at a time: the expression of a face, the pose of a hand.
pub fn is_posed(archive: &str) -> bool {
    is_face(archive) || [HAND_L, HAND_R, YOSHI_HAND_L, YOSHI_HAND_R].contains(&archive)
}

/// The joint of a body whose material a face or hand is drawn in.
pub fn dressed_from(archive: &str) -> Option<&'static str> {
    match archive {
        MARIO_FACE | LUIGI_FACE => Some("Face0"),
        HAND_L => Some("HandL0"),
        HAND_R => Some("HandR0"),
        _ => None,
    }
}

/// Whether `body` is the model a face or hand takes its material from.
pub fn dresses(body: &str, archive: &str) -> bool {
    match archive {
        MARIO_FACE => body == MARIO,
        LUIGI_FACE => body == LUIGI,
        HAND_L | HAND_R => body == MARIO || body == LUIGI,
        _ => false,
    }
}

/// The joints of a body that stay hidden: his hands are models of their own.
pub fn own_hand_joints(archive: &str) -> &'static [&'static str] {
    if archive == MARIO || archive == LUIGI { &["HandL0", "HandR0"] } else { &[] }
}

/// Mario's and Luigi's models share a skeleton, so a puppet of one can show the other as he moves.
pub fn same_skeleton(a: &str, b: &str) -> bool {
    a == b || (is_body(a) && is_body(b)) || (is_face(a) && is_face(b))
}

/// The part of a state that a model of `archive` shows: the one of its own archive, else one of the same skeleton.
pub fn part_for<'a>(archive: &str, parts: &'a [Part]) -> Option<&'a Part> {
    parts.iter().find(|p| p.archive == archive).or_else(|| parts.iter().find(|p| same_skeleton(&p.archive, archive)))
}

/// How well models of these archives show a state: the model it shows first counts most, and the
/// same archive twice as much as one of the same skeleton.
pub fn fit(have: &[&str], shown: &[Part]) -> u32 {
    let mut score = 0;
    for (k, part) in shown.iter().enumerate() {
        let weight = if k == 0 { 4 } else { 1 };
        let mut best = 0;
        for archive in have {
            if *archive == part.archive {
                best = 2 * weight;
            } else if same_skeleton(archive, &part.archive) {
                best = best.max(weight);
            }
        }
        score += best;
    }
    score
}

/// How much a puppet is worth for a state: a spare that fits counts a little less, so that a puppet made for the player takes over.
pub fn score(fit: u32, spare: bool) -> u32 {
    if fit > 0 { fit * 2 - u32::from(spare) } else { 0 }
}

/// A puppet to choose from: the archives it is made of, and who it was made for and who it shows.
pub struct Candidate<'a> {
    pub archives: Vec<&'a str>,
    pub spare: bool,
    /// The player it was made for, when it is not a spare.
    pub owner: Option<u8>,
    /// The player it shows now.
    pub player: Option<u8>,
}

/// The puppet to show player `id` with: the one that does already, unless a free one that fits better has come up, and failing any fit a
/// free one. A puppet made for another player who is here is left to them. `None` when none is free.
pub fn pick(candidates: &[Candidate], id: u8, shown: &[Part], present: &dyn Fn(u8) -> bool) -> Option<usize> {
    let worth = |c: &Candidate| i64::from(score(fit(&c.archives, shown), c.spare));
    let current = candidates.iter().position(|c| c.player == Some(id));
    let mut best = current;
    let mut best_worth = current.map_or(-1, |i| worth(&candidates[i]));
    for (i, candidate) in candidates.iter().enumerate().filter(|(_, c)| c.player.is_none()) {
        if !candidate.spare && candidate.owner != Some(id) && candidate.owner.is_some_and(present) {
            continue;
        }
        let w = worth(candidate);
        // Level, a puppet that fits goes before a spare, and a spare before one that does not.
        let tie = best.is_some_and(|b| {
            Some(b) != current
                && w == best_worth
                && if w > 0 { candidates[b].spare && !candidate.spare } else { !candidates[b].spare && candidate.spare }
        });
        if w > best_worth || tie {
            (best, best_worth) = (Some(i), w);
        }
    }
    best
}

/// Why a puppet needs a model it has not, as text that is the same each time: the model a state shows first when a spare lacks it, or a
/// model of a kind that only a puppet made for the player has. Each reason is acted on once.
pub fn lacks(have: &[&str], spare: bool, shown: &[Part]) -> Option<String> {
    let first = shown.first()?.archive.as_str();
    let first_lacked = spare && !have.contains(&first);
    let missing = shown.iter().map(|p| p.archive.as_str()).find(|a| needs_own_model(a, spare) && !have.contains(a));
    (first_lacked || missing.is_some()).then(|| format!("{first}+{}", missing.unwrap_or("")))
}

fn needs_own_model(archive: &str, spare: bool) -> bool {
    (!spare && archive.starts_with("Yoshi"))
        || archive == STAR_BALL
        || archive == FLUZZARD
        || is_power_body(archive)
        || COSTUMES.contains(&archive)
        || CROWNS.contains(&archive)
        || is_boo(archive)
}

/// The archives to make a model from, best first: the copy for a player's slot, the copy for all, then the game's own.
pub fn sources(archive: &str, slot: Option<usize>) -> Vec<String> {
    let mut names = Vec::new();
    if let (Some(slot), true) = (slot, SLOTTED.contains(&archive) || COSTUMES.contains(&archive)) {
        names.push(format!("Coop{archive}{}", slot % SLOTS));
    }
    if COPIED.contains(&archive) || COSTUMES.contains(&archive) {
        names.push(format!("Coop{archive}"));
    }
    names.push(archive.to_string());
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WHOLE;

    fn shown(archives: &[&str]) -> Vec<Part> {
        archives.iter().map(|a| Part { archive: a.to_string(), pose: WHOLE, hidden: 0, joints: Vec::new() }).collect()
    }

    #[test]
    fn a_mode_has_its_suit_for_mario_and_luigi() {
        assert_eq!(power_body(MODE_BEE, false), Some("BeeMario"));
        assert_eq!(power_body(MODE_ROCK, true), Some("RockLuigi"));
        assert_eq!(power_body(MODE_BOO, false), Some("TeresaMario"));
        assert_eq!(power_body(MODE_YOSHI, false), None);
        assert_eq!(power_body(0, true), None);
    }

    #[test]
    fn every_suit_with_mario_s_skeleton_is_found_by_its_mode() {
        for mode in [MODE_BEE, MODE_SPRING, MODE_CLOUD, MODE_ROCK] {
            for luigi in [false, true] {
                assert!(is_power_body(power_body(mode, luigi).unwrap()));
            }
        }
        assert!(!is_power_body("TeresaMario"));
    }

    #[test]
    fn bodies_and_faces_of_the_two_brothers_share_skeletons() {
        assert!(same_skeleton(MARIO, LUIGI));
        assert!(same_skeleton(MARIO, "BeeLuigi"));
        assert!(same_skeleton(MARIO_FACE, LUIGI_FACE));
        assert!(!same_skeleton(MARIO, MARIO_FACE));
        assert!(!same_skeleton(MARIO, "TeresaMario"));
        assert!(!same_skeleton(YOSHI, MARIO));
    }

    #[test]
    fn a_part_of_the_models_own_archive_comes_before_one_of_its_skeleton() {
        let parts = shown(&[LUIGI, MARIO]);
        assert_eq!(part_for(MARIO, &parts).map(|p| p.archive.as_str()), Some(MARIO));
        assert_eq!(part_for("BeeMario", &parts).map(|p| p.archive.as_str()), Some(LUIGI));
        assert!(part_for(YOSHI, &parts).is_none());
    }

    #[test]
    fn the_first_model_counts_most_in_a_fit() {
        let state = shown(&[MARIO, MARIO_FACE, YOSHI]);
        assert_eq!(fit(&MARIO_SET, &state), 8 + 2 + 0);
        assert_eq!(fit(&LUIGI_SET, &state), 4 + 1 + 0);
        let all: Vec<&str> = MARIO_SET.iter().chain(&YOSHI_SET).copied().collect();
        assert_eq!(fit(&all, &state), 8 + 2 + 2);
        assert_eq!(fit(&YOSHI_SET, &shown(&[MARIO])), 0);
    }

    #[test]
    fn a_spare_that_fits_is_worth_a_little_less() {
        assert_eq!(score(10, false), 20);
        assert_eq!(score(10, true), 19);
        assert_eq!(score(0, true), 0);
    }

    #[test]
    fn a_spare_lacks_the_first_model_it_does_not_have() {
        assert_eq!(lacks(&MARIO_SET, true, &shown(&[MARIO, MARIO_FACE])), None);
        assert!(lacks(&MARIO_SET, true, &shown(&["BeeMario"])).is_some());
        assert!(lacks(&MARIO_SET, true, &shown(&[LUIGI])).is_some());
    }

    #[test]
    fn a_ride_or_a_suit_missing_is_made_for_a_puppet_of_its_own_as_well() {
        let state = shown(&[MARIO, STAR_BALL]);
        assert!(lacks(&MARIO_SET, true, &state).is_some());
        assert_eq!(lacks(&[MARIO, STAR_BALL], false, &state), None);
        let yoshi = shown(&[MARIO, YOSHI]);
        assert_eq!(lacks(&[MARIO], true, &yoshi), None);
        assert!(lacks(&[MARIO], false, &yoshi).is_some());
    }

    #[test]
    fn a_costume_is_made_for_its_player() {
        let state = shown(&["PlayerPeachFire"]);
        assert!(lacks(&["PlayerPeach"], false, &state).is_some());
        assert_eq!(lacks(&["PlayerPeach", "PlayerPeachFire"], false, &state), None);
        assert_eq!(sources("Wario", Some(2)), ["CoopWario2", "CoopWario", "Wario"]);
    }

    #[test]
    fn the_same_reason_gives_the_same_text() {
        let state = shown(&["TeresaMario"]);
        assert_eq!(lacks(&MARIO_SET, true, &state), lacks(&MARIO_SET, true, &state));
        assert_ne!(lacks(&MARIO_SET, true, &state), lacks(&MARIO_SET, true, &shown(&["BeeMario"])));
    }

    #[test]
    fn copies_come_best_first_and_end_with_the_games_own() {
        assert_eq!(sources(MARIO, Some(5)), ["CoopMario1", "CoopMario", "Mario"]);
        assert_eq!(sources(MARIO, None), ["CoopMario", "Mario"]);
        assert_eq!(sources(MARIO_FACE, Some(2)), ["CoopMarioFace", "MarioFace"]);
        assert_eq!(sources(YOSHI, None), ["CoopYoshi", "Yoshi"]);
        assert_eq!(sources(YOSHI_HAND_R, Some(1)), ["CoopYoshiHandR1", "CoopYoshiHandR", "YoshiHandR"]);
        assert_eq!(sources("BeeMario", Some(0)), ["BeeMario"]);
        assert_eq!(sources(STAR_BALL, None), ["CoopTamakoro", "Tamakoro"]);
    }

    #[test]
    fn a_face_is_dressed_by_the_body_of_its_brother() {
        assert!(dresses(MARIO, MARIO_FACE));
        assert!(!dresses(LUIGI, MARIO_FACE));
        assert!(dresses(LUIGI, HAND_L));
        assert!(!dresses(MARIO, YOSHI_HAND_L));
        assert_eq!(dressed_from(HAND_R), Some("HandR0"));
        assert_eq!(dressed_from(YOSHI), None);
    }

    fn spare(archives: &[&'static str]) -> Candidate<'static> {
        Candidate { archives: archives.to_vec(), spare: true, owner: None, player: None }
    }

    #[test]
    fn a_player_keeps_the_puppet_that_shows_them_unless_a_better_one_is_free() {
        let mut shows = spare(&MARIO_SET);
        shows.player = Some(1);
        let yoshi: Vec<&str> = MARIO_SET.iter().chain(&YOSHI_SET).copied().collect();
        let free = spare(&yoshi);
        let state = shown(&[MARIO, MARIO_FACE, YOSHI]);
        assert_eq!(pick(&[shows, free], 1, &state, &|_| true), Some(1));
        let mut shows = spare(&yoshi);
        shows.player = Some(1);
        assert_eq!(pick(&[shows, spare(&MARIO_SET)], 1, &state, &|_| true), Some(0));
    }

    #[test]
    fn a_player_with_nothing_that_fits_gets_a_free_puppet_anyway() {
        let candidates = [spare(&YOSHI_SET), spare(&MARIO_SET)];
        assert_eq!(pick(&candidates, 2, &shown(&["BeeMario"]), &|_| true), Some(1));
        assert_eq!(pick(&[], 2, &shown(&[MARIO]), &|_| true), None);
    }

    #[test]
    fn a_puppet_made_for_the_player_goes_before_a_spare_of_the_same_fit() {
        let own = Candidate { archives: vec![MARIO, MARIO_FACE], spare: false, owner: Some(2), player: None };
        let state = shown(&[MARIO, MARIO_FACE]);
        assert_eq!(pick(&[spare(&MARIO_SET), own], 2, &state, &|_| true), Some(1));
    }

    #[test]
    fn a_puppet_made_for_another_player_who_is_here_is_not_taken() {
        let theirs = Candidate { archives: vec![MARIO], spare: false, owner: Some(3), player: None };
        let state = shown(&[MARIO]);
        assert_eq!(pick(&[theirs], 2, &state, &|id| id == 3), None);
        let theirs = Candidate { archives: vec![MARIO], spare: false, owner: Some(3), player: None };
        assert_eq!(pick(&[theirs], 2, &state, &|_| false), Some(0));
    }

    #[test]
    fn only_what_a_player_wears_or_rides_is_shown() {
        assert!(["Mario", "LuigiFace", "YoshiSuit", "PlayerPeachFire", "TeresaLuigi", "PeachCrown", "RockMario", "GliBird"].into_iter().all(is_shown));
        assert!(!["", "../Mario", "Koopa", "TeresaChief", "CoopMario"].into_iter().any(is_shown));
    }

    #[test]
    fn a_stage_has_its_rides() {
        assert_eq!(stage_rides("TamakoroPlanetGalaxy"), [STAR_BALL]);
        assert_eq!(stage_rides("JungleGliderGalaxy"), [FLUZZARD]);
        assert!(stage_rides("HoneyBeeKingdomGalaxy").is_empty());
    }
}
