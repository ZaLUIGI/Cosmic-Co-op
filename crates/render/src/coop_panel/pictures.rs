//! Test-only: the player list and the party's screens drawn from the game's real files into pictures, for looking at.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sb4_settings::Character;

use super::party_list::Combo;
use super::shots::Rasteriser;
use super::*;

const FILES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted/files");
const OUT: &str = "C:/cc2/ccr_test/look_pngs";
const PICTURE: [usize; 2] = [1920, 1080];
const SKY: [f32; 3] = [0.55, 0.72, 0.9];
const NAMES: [&str; 8] = ["ClientLuigi", "HostMario", "Waluigi_The_Great", "Toad", "Yoshi", "Peach", "Rosalina", "Bowser"];

fn files() -> Option<PathBuf> {
    let files = PathBuf::from(std::env::var("SB4_FILES").unwrap_or_else(|_| FILES.to_owned()));
    files.join("LayoutData/TimeLimit.arc").exists().then_some(files)
}

fn out() -> PathBuf {
    let out = PathBuf::from(std::env::var("LOOK_PNGS").unwrap_or_else(|_| OUT.to_owned()));
    std::fs::create_dir_all(&out).unwrap();
    out
}

/// A panel that has read the game's look, and what has been drawn to be written out.
struct Shots {
    panel: CoopPanel,
    files: PathBuf,
    rasteriser: Rasteriser,
    pages: Vec<(String, Page)>,
}

impl Shots {
    fn new(files: &Path) -> Shots {
        let mut panel = CoopPanel::new(16384);
        panel.look.start(&panel.ctx, files);
        let waited = Instant::now();
        while panel.look.theme().is_none() && waited.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(panel.look.theme().is_some(), "the game's look is read");
        Shots { panel, files: files.to_path_buf(), rasteriser: Rasteriser::default(), pages: Vec::new() }
    }

    /// Lays the page out as it is now, to be drawn with the others at the end.
    fn lay_out(&mut self, name: &str) {
        let (page, textures) = self.panel.page(&self.files, [PICTURE[0] as f32, PICTURE[1] as f32]);
        self.rasteriser.take(&textures);
        self.pages.push((name.to_owned(), page.expect("something to show")));
    }

    fn write(&self) {
        for (name, page) in &self.pages {
            let picture = self.rasteriser.draw(&page.primitives, PICTURE, PICTURE[1] as f32 / HEIGHT, SKY);
            picture.save(&out().join(format!("{name}.png")));
        }
    }
}

fn player(id: u8, name: &str) -> Player {
    Player {
        id,
        name: name.into(),
        face: Character::OFFERED[usize::from(id) % Character::OFFERED.len()].into(),
        place: "Starship Mario (1)".into(),
        ping: Some(20 + 9 * u16::from(id)),
        can_warp: true,
        can_spectate: id != 3,
        ..Player::default()
    }
}

fn players(count: usize) -> Vec<Player> {
    (0..count)
        .map(|i| {
            let mut p = player(i as u8, NAMES[i % NAMES.len()]);
            (p.you, p.host) = (i == 1, i == 0);
            if i == 2 {
                p.place = "Puzzle Plank Galaxy (3)".into();
            }
            if i == 4 {
                p.watched = true;
            }
            p
        })
        .collect()
}

fn party_players(count: usize) -> Vec<PartyPlayer> {
    let results = [(0xFFFF, 0), (41, 2), (0, 1), (0, 0)];
    (0..count)
        .map(|i| PartyPlayer {
            id: i as u8,
            name: NAMES[i % NAMES.len()].into(),
            role: if i % 3 == 0 { PartyRole::Seeker } else { PartyRole::Hider },
            score: 21 - 3 * i as u16,
            gain: 8 - i as u8,
            catches: results[i % 4].1,
            free_secs: results[i % 4].0,
            you: i == 1,
            face: Character::OFFERED[i % Character::OFFERED.len()].into(),
        })
        .collect()
}

fn view(phase: PartyPhase, left_ms: u32, count: usize) -> PartyView {
    PartyView {
        phase,
        round: 2,
        round_map: "Puzzle Plank Galaxy".into(),
        left_ms,
        host: true,
        me: PartyRole::Hider,
        players: party_players(count),
        choices: PartyChoices {
            hide_secs: 45,
            seek_secs: 300,
            map_name: "Random".into(),
            map_names: vec!["Starshine Beach".into(), "Fluffy Bluff".into(), "Puzzle Plank Galaxy".into()],
            seeker_name: "Random".into(),
            ..PartyChoices::default()
        },
        returns: PartyReturns { left: Some(2), wait_secs: 0, flags: 3 },
        ..PartyView::default()
    }
}

#[test]
#[ignore = "needs the game's files"]
fn the_list_and_the_party_screens_come_out_in_the_settings_menus_look() {
    let Some(files) = files() else { return };
    let mut shots = Shots::new(&files);
    set_players(players(2), "Co-op, stars shared, bumping bounce".into());
    set_list_held(true);
    shots.lay_out("tab_2");
    set_room(Room::Code("ZJT6KF".into()));
    shots.lay_out("tab_room_code");
    set_room(Room::None);
    set_players(players(8), "Co-op, stars shared, bumping bounce".into());
    shots.lay_out("tab_8");
    set_players(players(3), "Hide and Seek, stars shared, bumping bounce".into());
    set_party(Some(view(PartyPhase::Lobby, 0, 3)));
    shots.lay_out("host_options");
    state().list.open = Some(Combo::Seeker);
    shots.lay_out("host_options_seeker_open");
    state().list.open = Some(Combo::Map);
    shots.lay_out("host_options_map_open");
    state().list.open = None;
    set_party(Some(view(PartyPhase::Seek, 120_000, 3)));
    shots.lay_out("tab_in_round");
    set_list_held(false);

    let mut seek = view(PartyPhase::Seek, 300_000, 3);
    set_party(Some(seek.clone()));
    shots.lay_out("clock_start");
    seek.left_ms = 59_000;
    set_party(Some(seek.clone()));
    shots.lay_out("clock_minute");
    seek.left_ms = 4_000;
    set_party(Some(seek));
    shots.lay_out("clock_last_ten");
    let mut hide = view(PartyPhase::Hide, 45_000, 3);
    set_party(Some(hide.clone()));
    shots.lay_out("hide_hider");
    hide.me = PartyRole::Seeker;
    set_party(Some(hide));
    shots.lay_out("hiding");
    set_party(Some(view(PartyPhase::Lobby, 0, 3)));
    shots.lay_out("lobby");
    set_party(Some(view(PartyPhase::Loading, 0, 3)));
    shots.lay_out("loading");

    let mut end = view(PartyPhase::End, 0, 2);
    set_party(Some(end.clone()));
    std::thread::sleep(Duration::from_millis(450));
    for (name, words, won) in [
        ("result_seekers", "SEEKERS WIN!", true),
        ("result_hiders", "HIDERS WIN!", true),
        ("result_name", "WALUIGI_THE_GREAT WINS!", true),
        ("result_lost", "SEEKERS WIN!", false),
    ] {
        end.result = Some((words.to_owned(), won));
        set_party(Some(end.clone()));
        shots.lay_out(name);
    }
    std::thread::sleep(Duration::from_millis(1500));
    for (name, count) in [("board_2", 2), ("board_8", 8)] {
        let mut end = view(PartyPhase::End, 0, count);
        end.result = Some(("SEEKERS WIN!".to_owned(), true));
        set_party(Some(end));
        shots.lay_out(name);
    }
    set_party(None);

    for (name, colour, text) in [
        ("HostMario", [230, 50, 45], "hi"),
        ("ClientLuigi", [60, 190, 70], "wait for me at the ship, I still have to feed the Luma before we go on to the next galaxy"),
        ("Waluigi_The_Great", [245, 205, 40], "ok"),
        ("Toad", [80, 140, 255], "\u{645}\u{631}\u{62d}\u{628}\u{627} hello"),
    ] {
        chat_line(name, colour, text);
    }
    shots.lay_out("chat_shut");
    open_chat();
    shots.lay_out("chat_empty");
    chat_event(&egui::Event::Text("on my way".into()));
    shots.lay_out("chat_open");
    set_players(Vec::new(), String::new());
    for text in ["warped to Bob", "Waluigi_The_Great popped your bubble", "Can't warp while riding"] {
        notice(text);
    }
    shots.lay_out("notices");
    shots.write();
}
