//! The game's four versions: the files of each, a program built for each, and what the launcher does
//! when the two are of different ones. In the style of the tests beside it, with made-up game
//! folders of each game ID.

use super::*;
use crate::updates::change::Status as Change;
use sb4_settings::{Language, Region};

/// A harness whose game folder is made up with the game ID of `region`, and chosen.
fn harness_for(name: &str, region: Region) -> Harness {
    let mut h = Harness::new(&format!("{name}-{}", region.game_id()));
    make_files_of(&h.game, region);
    h.state.set_path(PathTarget::ExtractedDir, Some(h.game.clone()));
    h.state.refresh_checks_now();
    h.frame(vec![]);
    h
}

pub(super) fn make_files_of(folder: &std::path::Path, region: Region) {
    let boot = folder.join("sys/boot.bin");
    let mut bytes = std::fs::read(&boot).unwrap_or_else(|_| vec![0; 0x60]);
    bytes[..6].copy_from_slice(region.game_id().as_bytes());
    put(&boot, &bytes);
}

/// Every text the next frames draw.
fn texts(h: &mut Harness) -> Vec<String> {
    h.frame(vec![]);
    h.theme.watch_text(true);
    h.frame(vec![]);
    let (_, drawn) = h.theme.take_watched();
    h.theme.watch_text(false);
    drawn.into_iter().map(|d| d.text).collect()
}

fn says(h: &mut Harness, text: &str) -> bool {
    texts(h).iter().any(|t| t == text)
}

/// What the next frames draw as one text: the lines of a note that was broken to fit joined as it was.
fn said_whole(h: &mut Harness) -> String {
    texts(h).join(" ")
}

/// A made-up program that says it was built for `region`, as the game's own does.
fn program_for(region: Region) -> Vec<u8> {
    let mut bytes = format!("a stand-in for the program of {}: ", region.name()).into_bytes();
    bytes.extend(sb4_settings::built::mark(region.game_id()));
    bytes.extend(b" and some more");
    bytes
}

/// Makes the harness's copy of the project: the sources' folders, and the game's program built
/// for `built` where the build puts it (and where the launcher starts it from).
fn sources(h: &mut Harness, built: Region) -> PathBuf {
    let root = h.game.join("sources");
    put(&root.join("game/Cargo.toml"), b"");
    put(&root.join("tools/sb4/Cargo.toml"), b"");
    let programs = crate::updates::change::programs_in(&root);
    put(&programs.program(), &program_for(built));
    h.state.updates.change.root_override = Some(root.clone());
    h.state.game_exe = programs.program();
    h.state.game_built = true;
    h.state.saves.own_game_only = true;
    let exe = h.state.game_exe.clone();
    h.state.updates.change.built.region_now(&exe);
    root
}

/// A build that prints the headings of `sb4 build --game-only`, and puts `program` in place of the
/// game's (as the build does) or fails.
fn fake_build(h: &Harness, program: Option<Vec<u8>>) -> crate::updates::update::BuildCommand {
    let exe = h.state.game_exe.clone();
    let new = h.game.join("the-new-program");
    let script = h.game.join(if cfg!(windows) { "fake-game-build.cmd" } else { "fake-game-build.sh" });
    let body = match (&program, cfg!(windows)) {
        (Some(bytes), true) => {
            put(&new, bytes);
            format!(
                "@echo off\r\necho ==^> [1/2] Recompiling the game's code (game/code)\r\necho ==^> [2/2] Building the game (game/target/release)\r\ncopy /Y \"{}\" \"{}\" >nul\r\nexit /b 0\r\n",
                new.display(),
                exe.display()
            )
        }
        (Some(bytes), false) => {
            put(&new, bytes);
            format!("echo '==> [1/2] Recompiling the game code'\necho '==> [2/2] Building the game'\ncp '{}' '{}'\n", new.display(), exe.display())
        }
        (None, true) => "@echo off\r\necho ==^> [1/2] Recompiling the game's code (game/code)\r\necho ==^> [2/2] Building the game (game/target/release)\r\necho error: could not compile `sb4-game` due to 2 previous errors 1>&2\r\nexit /b 101\r\n".to_string(),
        (None, false) => "echo '==> [1/2] Recompiling the game code'\necho '==> [2/2] Building the game'\necho 'error: could not compile sb4-game due to 2 previous errors' >&2\nexit 101\n".to_string(),
    };
    std::fs::write(&script, body).unwrap();
    script_command(h, script)
}

fn script_command(h: &Harness, script: PathBuf) -> crate::updates::update::BuildCommand {
    let (program, args): (&str, Vec<std::ffi::OsString>) = if cfg!(windows) { ("cmd", vec!["/C".into(), script.into_os_string()]) } else { ("sh", vec![script.into_os_string()]) };
    crate::updates::update::BuildCommand { program: program.into(), args, dir: h.game.clone(), env: vec![], step: None }
}

/// Frames until the change that runs is over.
fn settle(h: &mut Harness) {
    let started = std::time::Instant::now();
    loop {
        h.state.tick_change(h.time);
        h.frame(vec![]);
        if !h.state.updates.change.running() {
            break;
        }
        assert!(started.elapsed().as_secs() < 120, "the change never ended: {:?}", h.state.updates.change.status);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    h.state.tick_change(h.time);
    let exe = h.state.game_exe.clone();
    h.state.updates.change.built.region_now(&exe);
}

#[test]
fn the_game_files_of_each_version_are_taken_and_named() {
    for region in Region::ALL {
        let mut h = harness_for("files", region);
        assert_eq!(h.state.files_version, Some(region));
        assert_eq!(h.state.checks.extracted_dir, crate::gamefiles::Check::Good(format!("Extracted game found: {}, {}", region.game_id(), region.name())));
        assert!(h.state.checks.ready(), "{region:?}");
        // Home says which version is installed: the files' own.
        assert!(says(&mut h, &format!("Installed - {}", region.name())), "{region:?}");
        // The Game Files screen says what was found.
        h.click(Id::new("home_menu").with(1usize));
        assert!(texts(&mut h).iter().any(|t| t.contains(&format!("Extracted game found: {}, {}", region.game_id(), region.name()))), "{region:?}");
    }
    // The Korean version is recognised and not supported: not a version, and not ready.
    let mut h = harness_for("files", Region::Europe);
    put(&h.game.join("sys/boot.bin"), b"SB4K01 and the rest of the header, for Korea.");
    h.state.refresh_checks_now();
    assert_eq!(h.state.files_version, None);
    assert_eq!(h.state.checks.extracted_dir, crate::gamefiles::Check::Bad("The Korean version is not supported yet (SB4K01)".into()));
    assert!(!h.state.checks.ready());
    assert!(says(&mut h, "Game files needed"));
}

#[test]
fn a_disc_image_of_each_version_is_taken_and_named() {
    let mut h = Harness::new("versions-disc");
    for region in Region::ALL {
        let image = h.game.join(format!("{}.iso", region.game_id()));
        let mut header = vec![0u8; 0x60];
        header[..6].copy_from_slice(region.game_id().as_bytes());
        header[0x18..0x1C].copy_from_slice(&0x5D1C_9EA3u32.to_be_bytes());
        put(&image, &header);
        h.state.settings.game.extracted_dir = None;
        h.state.set_path(PathTarget::DiscImage, Some(image));
        h.state.refresh_checks_now();
        assert_eq!(h.state.checks.disc_image, crate::gamefiles::Check::Good(format!("Game found: {}, {} (ISO image)", region.game_id(), region.name())));
        assert_eq!(h.state.files_version, Some(region), "the image says which version the player has");
    }
}

#[test]
fn a_program_of_another_version_than_the_files_is_said_where_the_player_is() {
    let mut h = harness_for("mismatch", Region::Europe);
    sources(&mut h, Region::Europe);
    assert_eq!(h.state.version_mismatch(), None, "the same version: nothing to say");
    for line in ["Game built for another version: Play changes it", "Change Version"] {
        assert!(!says(&mut h, line), "{line}");
    }
    let exe = h.state.game_exe.clone();
    put(&exe, &program_for(Region::NorthAmerica));
    h.state.updates.change.built.region_now(&exe);
    assert_eq!(h.state.version_mismatch(), Some((Region::Europe, Region::NorthAmerica)));
    // Home: the plate, where an update's line is.
    assert!(says(&mut h, "Game built for another version: Play changes it"));
    // The Game Files screen: its menu has the button, before Back, and the window says it.
    h.click(Id::new("home_menu").with(1usize));
    h.rect(Id::new("files_menu").with(9usize));
    h.rect(Id::new("files_menu").with(10usize));
    let said = texts(&mut h);
    assert!(said.iter().any(|t| t == "Change Version"), "{said:?}");
    let whole = said.join(" ");
    assert!(whole.contains("It is built for the North American version, and your game files are of the European version."), "{whole}");
    // The Updates screen: the same button, where Update Now is, and the two versions.
    h.state.go(Screen::Updates, h.time);
    let said = texts(&mut h);
    for want in ["Change Version", "Game version", "Game files", "Built for"] {
        assert!(said.iter().any(|t| t == want), "{want} in {said:?}");
    }
    // The files of the same version as the program take it all away.
    make_files_of(&h.game, Region::NorthAmerica);
    h.state.refresh_checks_now();
    assert_eq!(h.state.version_mismatch(), None);
    h.state.go(Screen::Home, h.time);
    assert!(!says(&mut h, "Game built for another version: Play changes it"));
}

#[test]
fn a_held_key_does_not_answer_the_question_that_its_first_press_opened() {
    let mut h = harness_for("held-enter", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    let command = fake_build(&h, Some(program_for(Region::Europe)));
    h.state.updates.change.commands_override = Some(vec![command]);
    // The key goes down on Play, which opens the question, and goes on repeating.
    let key = |repeat| Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat, modifiers: Default::default() };
    h.frame(vec![key(false)]);
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert_eq!(h.state.updates.change.asking, Some(Region::Europe));
    for _ in 0..4 {
        h.frame(vec![key(true)]);
    }
    assert_eq!(h.state.updates.change.asking, Some(Region::Europe), "nothing is answered by the repeats");
    assert!(!h.state.updates.change.running());
    h.frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Default::default() }]);
    // A fresh press answers it, as before.
    h.key(Key::Enter);
    assert!(h.state.updates.change.running(), "{:?}", h.state.updates.change.status);
}

#[test]
fn the_cursor_on_back_of_the_game_files_screen_stays_on_back_when_change_version_appears() {
    let mut h = harness_for("cursor-back", Region::Europe);
    sources(&mut h, Region::Europe);
    h.click(Id::new("home_menu").with(1usize));
    h.rect(Id::new("files_menu").with(9usize));
    *h.state.cursor() = 9;
    h.frame(vec![]);
    assert_eq!(*h.state.cursor(), 9);
    // The program is of another version: the new line comes before Back, and the cursor goes with Back.
    let exe = h.state.game_exe.clone();
    put(&exe, &program_for(Region::NorthAmerica));
    h.state.updates.change.built.region_now(&exe);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(*h.state.cursor(), 10, "Back is the eleventh line now");
    // And back again when the line goes.
    make_files_of(&h.game, Region::NorthAmerica);
    h.state.refresh_checks_now();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(*h.state.cursor(), 9);
}

#[test]
fn play_with_a_program_of_another_version_asks_and_then_builds_it() {
    let mut h = harness_for("play-build", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    let command = fake_build(&h, Some(program_for(Region::Europe)));
    h.state.updates.change.commands_override = Some(vec![command]);
    let now = h.time;
    // Play does not start the game: it asks.
    assert_eq!(h.state.prepare_play(now, false), None);
    assert_eq!(h.state.updates.change.asking, Some(Region::Europe));
    assert!(h.state.modal.is_none(), "a question, not a message");
    assert!(says(&mut h, "Build the game for the European version?"));
    // "Not Now" leaves everything as it was.
    h.key(Key::Escape);
    assert_eq!(h.state.updates.change.asking, None);
    assert!(!h.state.updates.change.running());
    // Asked again, the first button builds it.
    assert_eq!(h.state.prepare_play(now, false), None);
    h.key(Key::Enter);
    assert!(h.state.updates.change.running(), "{:?}", h.state.updates.change.status);
    // Meanwhile: the plate says how far it is; Play and an update wait.
    assert!(h.state.updates.busy() && h.state.updates.building());
    let plate = h.state.updates.home_line(h.time).unwrap();
    assert!(!plate.0 && plate.1.starts_with("Building the game for the European version: step "), "{plate:?}");
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert!(h.state.modal.take().is_some_and(|m| m.title == "Not now"), "Play says a change is under way");
    settle(&mut h);
    match &h.state.updates.change.status {
        Change::Done { to, quick, .. } => assert_eq!((*to, *quick), (Region::Europe, false)),
        other => panic!("{other:?}"),
    }
    assert_eq!(h.state.program_version(), Some(Region::Europe));
    assert_eq!(h.state.version_mismatch(), None);
    // Now Play works.
    assert_eq!(h.state.prepare_play(h.time, false), Some(h.state.game_exe.clone()));
    let log = std::fs::read_to_string(&h.state.updates.files.log).unwrap();
    assert!(log.contains("change of the game to the version for Europe (SB4P01)") && log.contains("done"), "{log}");
    assert!(!h.state.updates.files.lock.exists(), "the lock is let go");
}

#[test]
fn a_build_that_fails_leaves_the_old_program_and_says_which_version_it_is_of() {
    let mut h = harness_for("fail", Region::Japan);
    sources(&mut h, Region::Europe);
    let before = std::fs::read(&h.state.game_exe).unwrap();
    let command = fake_build(&h, None);
    h.state.updates.change.commands_override = Some(vec![command]);
    h.state.ask_version_change(Region::Japan, h.time);
    h.key(Key::Enter);
    settle(&mut h);
    let Change::Failed(failed) = h.state.updates.change.status.clone() else { panic!("{:?}", h.state.updates.change.status) };
    assert_eq!((failed.to, failed.still, failed.log), (Region::Japan, Some(Region::Europe), true));
    assert!(failed.why.starts_with("The game could not be built for the Japanese version: ") && failed.why.contains("could not compile"), "{}", failed.why);
    assert_eq!(std::fs::read(&h.state.game_exe).unwrap(), before, "the old program is still there");
    assert!(!h.state.updates.files.lock.exists());
    // Said on Home, and on the Updates screen with the log.
    assert!(says(&mut h, "The change to the Japanese version did not work"));
    h.state.go(Screen::Updates, h.time);
    let whole = said_whole(&mut h);
    assert!(whole.contains("The game's program is still there, and built for the European version."), "{whole}");
    assert!(whole.contains("Log: "), "{whole}");
    // Another try, with a build that works, goes through.
    let command = fake_build(&h, Some(program_for(Region::Japan)));
    h.state.updates.change.commands_override = Some(vec![command]);
    h.state.ask_version_change(Region::Japan, h.time);
    h.key(Key::Enter);
    settle(&mut h);
    assert!(matches!(h.state.updates.change.status, Change::Done { to: Region::Japan, .. }), "{:?}", h.state.updates.change.status);
}

#[test]
fn a_build_that_ends_with_a_program_of_the_wrong_version_is_a_failure() {
    let mut h = harness_for("wrong", Region::Asia);
    sources(&mut h, Region::NorthAmerica);
    // (A build that leaves a program for another version: the files were changed under it.)
    let command = fake_build(&h, Some(program_for(Region::Japan)));
    h.state.updates.change.commands_override = Some(vec![command]);
    h.state.ask_version_change(Region::Asia, h.time);
    h.key(Key::Enter);
    settle(&mut h);
    let Change::Failed(failed) = &h.state.updates.change.status else { panic!("{:?}", h.state.updates.change.status) };
    assert_eq!(failed.why, "The build ended, but the game's program is built for the Japanese version, not for the Asian version.");
    assert_eq!(failed.still, Some(Region::Japan));
}

#[test]
fn the_player_choosing_other_files_during_the_build_is_told_when_it_ends() {
    let mut h = harness_for("files-change", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    let command = fake_build(&h, Some(program_for(Region::Europe)));
    h.state.updates.change.commands_override = Some(vec![command]);
    h.state.ask_version_change(Region::Europe, h.time);
    h.key(Key::Enter);
    assert!(h.state.updates.change.running());
    // Japan's files are chosen while it builds Europe's.
    make_files_of(&h.game, Region::Japan);
    h.state.refresh_checks_now();
    h.state.toast = None;
    settle(&mut h);
    assert!(h.state.toast.as_ref().is_some_and(|(t, _)| t == "The game is built for the European version now, but your game files are of another version"), "{:?}", h.state.toast);
    // The program is Europe's, the files Japan's: the plate says so, and Play asks again.
    assert_eq!(h.state.version_mismatch(), Some((Region::Japan, Region::Europe)));
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert_eq!(h.state.updates.change.asking, Some(Region::Japan));
}

#[test]
fn a_program_kept_for_the_version_is_put_in_place_at_once_without_a_question() {
    let mut h = harness_for("quick", Region::Europe);
    let root = sources(&mut h, Region::NorthAmerica);
    // Built for Europe before, from the same sources: kept, and then North America's built over it.
    let programs = crate::updates::change::programs_in(&root);
    let (america, europe) = (program_for(Region::NorthAmerica), program_for(Region::Europe));
    put(&programs.program(), &europe);
    programs.keep(Region::Europe, "sources one").unwrap();
    put(&programs.program(), &america);
    programs.keep(Region::NorthAmerica, "sources one").unwrap();
    assert!(programs.can_change_to(Region::Europe));
    // Play puts it in place: a second, no question, and the game is not started by it.
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert_eq!(h.state.updates.change.asking, None);
    assert!(matches!(h.state.updates.change.status, Change::Running { quick: true, .. }), "{:?}", h.state.updates.change.status);
    settle(&mut h);
    assert!(matches!(h.state.updates.change.status, Change::Done { to: Region::Europe, quick: true, .. }), "{:?}", h.state.updates.change.status);
    assert_eq!(std::fs::read(&h.state.game_exe).unwrap(), europe);
    assert_eq!(h.state.program_version(), Some(Region::Europe));
    assert_eq!(h.state.prepare_play(h.time, false), Some(h.state.game_exe.clone()));
    // And back: also a second.
    make_files_of(&h.game, Region::NorthAmerica);
    h.state.refresh_checks_now();
    h.state.ask_version_change(Region::NorthAmerica, h.time);
    settle(&mut h);
    assert_eq!(std::fs::read(&h.state.game_exe).unwrap(), america);
    assert_eq!(h.state.version_mismatch(), None);
}

#[test]
fn nothing_is_changed_while_the_game_runs_an_update_or_the_pack_is_at_work() {
    let mut h = harness_for("refused", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    let command = fake_build(&h, Some(program_for(Region::Europe)));
    h.state.updates.change.commands_override = Some(vec![command]);
    let before = std::fs::read(&h.state.game_exe).unwrap();
    let refused = |h: &mut Harness, title: &str| {
        h.state.ask_version_change(Region::Europe, h.time);
        let modal = h.state.modal.take().unwrap_or_else(|| panic!("no message for {title}"));
        assert_eq!(modal.title, title);
        assert!(h.state.updates.change.asking.is_none() && !h.state.updates.change.running());
        assert_eq!(std::fs::read(&h.state.game_exe).unwrap(), before);
        modal.lines
    };
    // The game runs: on Windows its program cannot be written over, and it is not moved aside.
    h.state.game_running = true;
    let lines = refused(&mut h, "The game is running");
    assert!(lines.iter().any(|l| l.contains("Windows does not allow")) && lines.iter().any(|l| l.contains("does not move a running game")), "{lines:?}");
    h.state.game_running = false;
    // An update is being installed, or has been broken off, or is waiting for the restart.
    assert!(crate::updates::pretend(&mut h.state.updates, "updating"));
    refused(&mut h, "Not now");
    assert!(crate::updates::pretend(&mut h.state.updates, "interrupted"));
    refused(&mut h, "An update was broken off");
    assert!(crate::updates::pretend(&mut h.state.updates, "done"));
    refused(&mut h, "An update is installed");
    h.state.updates.status = crate::updates::Status::Idle;
    // The HD pack is being made.
    let mut h2 = hd_harness("version-pack");
    make_files_of(&h2.game, Region::Europe);
    h2.state.set_path(PathTarget::ExtractedDir, Some(h2.game.clone()));
    h2.state.refresh_checks_now();
    sources(&mut h2, Region::NorthAmerica);
    h2.state.hd.commands_override = Some(vec![fake_builder(&h2.game, 60, 0)]);
    h2.open_settings(Tab::Graphics);
    h2.hd_until(30, |s| s.hd.takes.is_some());
    h2.click(Id::new(("hd_pack_button", 0usize)));
    h2.hd_answer(true);
    h2.hd_until(60, |s| s.hd.job.as_ref().is_some_and(|j| j.making.is_some()));
    h2.state.ask_version_change(Region::Europe, h2.time);
    assert_eq!(h2.state.modal.take().as_ref().map(|m| m.title.as_str()), Some("Not now"));
    assert!(!h2.state.updates.change.running() && h2.state.updates.change.asking.is_none());
    h2.click(Id::new(("hd_pack_button", 0usize)));
    h2.hd_until(60, |s| s.hd.job.is_none());
}

#[test]
fn while_a_change_runs_the_update_and_the_pack_wait_and_closing_asks() {
    let mut h = harness_for("busy", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    // A build that takes a few seconds, so that there is something to see while it runs.
    let script = h.game.join(if cfg!(windows) { "slow.cmd" } else { "slow.sh" });
    let body = if cfg!(windows) {
        "@echo off\r\necho ==^> [1/2] Recompiling the game's code\r\nping -n 6 127.0.0.1 >nul\r\necho ==^> [2/2] Building the game\r\nexit /b 1\r\n"
    } else {
        "echo '==> [1/2] Recompiling'\nsleep 5\nexit 1\n"
    };
    std::fs::write(&script, body).unwrap();
    let slow = script_command(&h, script);
    h.state.updates.change.commands_override = Some(vec![slow]);
    h.state.ask_version_change(Region::Europe, h.time);
    h.key(Key::Enter);
    assert!(h.state.updates.change.running());
    // The update button cannot be pressed on the Updates screen, and an update asked for does not start.
    assert!(crate::updates::pretend(&mut h.state.updates, "available"));
    h.state.go(Screen::Updates, h.time);
    h.frame(vec![]);
    h.click(Id::new("updates_menu").with(1usize));
    assert!(!h.state.updates.want_install, "Update Now is not enabled while the game is built");
    h.state.updates.want_install = true;
    h.state.tick_updates(h.time, true, false);
    assert!(!h.state.updates.updating(), "an update does not start beside it");
    h.state.updates.want_install = false;
    // The pack's own rows give the reason, and the Updates screen shows the progress.
    assert_eq!(h.state.updates.build_note(), Some("The game is being built for another version: make the HD texture pack when that is done."));
    let said = texts(&mut h);
    assert!(said.iter().any(|t| t.starts_with("Building the game: step ")), "{said:?}");
    // Closing asks first, with its own words, and keeping goes on.
    assert!(h.state.would_ask_to_quit());
    assert!(!h.state.may_quit());
    assert!(says(&mut h, "Close while the game is built?"));
    h.key(Key::Enter);
    assert!(!h.state.updates.ask_quit && h.state.updates.change.running(), "Keep Building keeps going");
    settle(&mut h);
    assert!(matches!(h.state.updates.change.status, Change::Failed(_)));
    assert!(!h.state.would_ask_to_quit());
}

#[test]
fn a_copy_without_the_sources_says_what_to_do() {
    let mut h = harness_for("nosources", Region::Europe);
    h.state.game_exe = h.game.join("sb4-game.exe");
    put(&h.state.game_exe.clone(), &program_for(Region::NorthAmerica));
    let exe = h.state.game_exe.clone();
    h.state.updates.change.built.region_now(&exe);
    h.state.game_built = true;
    // (In a test the project's own folders are not looked for: this copy has none.)
    assert_eq!(h.state.prepare_play(h.time, false), None);
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "The game can't be changed");
    assert!(modal.lines.iter().any(|l| l.contains("made without the project's files")) && modal.lines.iter().any(|l| l.contains("setup program")), "{:?}", modal.lines);
    assert!(h.state.updates.change.asking.is_none() && !h.state.updates.change.running());
    // A copy whose program is not where the build puts it.
    sources(&mut h, Region::NorthAmerica);
    h.state.game_exe = h.game.join("elsewhere.exe");
    put(&h.state.game_exe.clone(), &program_for(Region::NorthAmerica));
    let exe = h.state.game_exe.clone();
    h.state.updates.change.built.region_now(&exe);
    h.state.ask_version_change(Region::Europe, h.time);
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "The game can't be changed");
    assert!(modal.lines[0].contains("not where the build puts it"), "{:?}", modal.lines);
    // A copy with no Cargo, where the program has to be built.
    sources(&mut h, Region::NorthAmerica);
    h.state.updates.change.cargo = Some(None);
    h.state.ask_version_change(Region::Europe, h.time);
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "The game can't be changed");
    assert!(modal.lines.iter().any(|l| l.contains("Rust was not found")) && modal.lines.iter().any(|l| l.contains("rustup.rs")), "{:?}", modal.lines);
}

#[test]
fn game_files_that_go_missing_are_what_play_says_first() {
    let mut h = harness_for("missing", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    std::fs::remove_dir_all(h.game.join("sys")).unwrap();
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert_eq!(h.state.modal.take().unwrap().title, "Game files needed");
    assert!(h.state.updates.change.asking.is_none());
    // A change asked for with the files gone says where the build is made from.
    h.state.refresh_checks_now();
    h.state.ask_version_change(Region::Europe, h.time);
    let modal = h.state.modal.take().unwrap();
    assert!(modal.lines[0].contains("your own game files"), "{:?}", modal.lines);
    assert!(h.state.updates.change.asking.is_none() && !h.state.updates.change.running());
}

#[test]
fn the_language_row_shows_the_languages_of_the_version_and_writes_nothing_over() {
    // The languages offered: side by side, or, of Europe's five, in the list the row opens.
    let labels = |h: &mut Harness| -> Vec<&'static str> {
        // (Two, as egui still answers for what the frame before the last drew.)
        h.frame(vec![]);
        h.frame(vec![]);
        if h.ctx.read_response(Id::new("language")).is_some() {
            h.click(Id::new("language"));
        }
        let said = match h.state.popup.take() {
            Some(list) => list.items.clone(),
            None => texts(h),
        };
        Language::ALL.iter().map(|l| l.label()).filter(|label| said.iter().any(|t| t == label)).collect()
    };
    let mut h = harness_for("language", Region::NorthAmerica);
    h.open_settings(Tab::Game);
    assert_eq!(labels(&mut h), ["English", "Français", "Español"]);
    // Automatic comes first, saying the language it comes to with this version.
    let automatic = format!("Automatic ({})", Region::NorthAmerica.language(Language::Automatic).label);
    assert!(texts(&mut h).contains(&automatic), "{automatic}");
    // Europe has five: choosing German is kept.
    make_files_of(&h.game, Region::Europe);
    h.state.refresh_checks_now();
    assert_eq!(labels(&mut h), ["English", "Français", "Español", "Deutsch", "Italiano"]);
    let german = 1 + Region::Europe.languages().iter().position(|l| *l == Language::German).unwrap();
    h.click(Id::new("language"));
    assert!(h.state.popup.is_some(), "clicking the field opens the list");
    h.click(Id::new("language").with(("item", german)));
    assert_eq!(h.state.settings.play.language, Language::German);
    // North America has no German: the row shows English, and German is not written over.
    make_files_of(&h.game, Region::NorthAmerica);
    h.state.refresh_checks_now();
    assert_eq!(labels(&mut h), ["English", "Français", "Español"]);
    assert_eq!(h.state.settings.play.language, Language::German);
    // Japan and Asia have one language: the row says it and cannot be changed.
    for (region, name) in [(Region::Japan, "Japanese"), (Region::Asia, "Traditional Chinese")] {
        make_files_of(&h.game, region);
        h.state.refresh_checks_now();
        let said = texts(&mut h);
        assert!(said.iter().any(|t| t == name) && said.iter().any(|t| t == "This version of the game has one language."), "{region:?}: {said:?}");
        assert!(labels(&mut h).is_empty(), "{region:?}");
        h.click(Id::new("language").with(0usize));
        assert_eq!(h.state.settings.play.language, Language::German, "{region:?}: nothing is written over");
    }
    // Back to Europe: the language they had is there.
    make_files_of(&h.game, Region::Europe);
    h.state.refresh_checks_now();
    h.frame(vec![]);
    assert_eq!(h.state.settings.play.language, Language::German);
}

/// The save in a place, with its stars.
fn stars_of(place: &crate::saves::Place) -> Option<u32> {
    match crate::saves::read_present(place) {
        crate::saves::Present::Valid(summary) => Some(summary.stars()),
        _ => None,
    }
}

#[test]
fn the_saves_page_works_on_the_save_of_the_version_chosen() {
    use crate::saves::{Place, Present, list_backups, read_present};
    let mut h = harness_for("saves", Region::Europe);
    let nand = h.game.join("storage");
    h.state.saves.nand = Some(nand.clone());
    h.state.saves.dolphin_roots = Some(vec![h.game.join("dolphin")]);
    h.state.saves.own_game_only = true;
    let settings = h.state.settings_path.clone();
    let place = |version: Region| Place { nand: nand.clone(), backups: version.backups_in(&crate::saves::backups_beside(&settings)), version };
    put(&place(Region::NorthAmerica).save_file(), &made_save(7, 100_000));
    put(&place(Region::Europe).save_file(), &made_save(21, 200_000));
    // A console that has been played has the picture file the game keeps beside its save.
    for version in [Region::NorthAmerica, Region::Europe] {
        put(&place(version).data_dir().join("banner.bin"), &crate::saves::made::picture());
    }
    h.click(Id::new("home_menu").with(1usize));
    let said = texts(&mut h);
    // The window shows Europe's save, in Europe's folder of the storage.
    assert!(said.iter().any(|t| t == "The save of the European game"), "{said:?}");
    let whole = said.join("");
    assert!(whole.contains("Kept in: ") && whole.contains("title\\00010000\\53423450\\data") || whole.contains("title/00010000/53423450/data"), "{whole}");
    assert_eq!(stars_of(&place(h.state.save_version())), Some(21));
    // Backups of each version are kept apart: a backup of Europe's is not offered for North America's.
    let backed = crate::saves::back_up(&place(Region::Europe), crate::saves::Stamp::now()).unwrap();
    assert!(backed.starts_with(Region::Europe.backups_in(&crate::saves::backups_beside(&settings))), "{backed:?}");
    assert_eq!(list_backups(&place(Region::Europe)).len(), 1);
    assert!(list_backups(&place(Region::NorthAmerica)).is_empty());
    assert!(backed.file_name().unwrap().to_string_lossy().starts_with("by-hand-"), "the names still say what they are");
    // Import Save offers the other version's save in the launcher's own storage.
    h.click(Id::new("files_menu").with(5usize));
    let items = h.state.popup.as_ref().unwrap().items.clone();
    let at = items.iter().position(|i| i.starts_with("Bring my save from the North American game: ")).unwrap_or_else(|| panic!("{items:?}"));
    assert!(!items.iter().any(|i| i.contains("European game")), "{items:?}");
    h.click(Id::new("save_import_list").with(("item", at)));
    // The question says where it is from, and that it works here too: never that it must be American.
    let lines = h.state.saves_question_lines().unwrap();
    assert!(lines.iter().any(|l| l == "It comes from the North American game, and works in this version too."), "{lines:?}");
    assert!(lines.iter().all(|l| !l.contains("yours is") && !l.contains("must be")), "{lines:?}");
    h.state.saves_answer(true, h.time);
    assert!(h.state.modal.is_none(), "{:?}", h.state.modal.as_ref().map(|m| (&m.title, &m.lines)));
    assert_eq!(stars_of(&place(Region::Europe)), Some(7));
    assert_eq!(stars_of(&place(Region::NorthAmerica)), Some(7), "the other version's save is untouched");
    assert!(matches!(read_present(&place(Region::Asia)), Present::Missing));
}

#[test]
fn a_save_of_each_version_is_told_where_it_comes_from_when_imported_into_another() {
    let mut h = harness_for("import-from", Region::Asia);
    let nand = h.game.join("storage");
    h.state.saves.nand = Some(nand.clone());
    h.state.saves.dolphin_roots = Some(vec![h.game.join("dolphin")]);
    h.state.saves.own_game_only = true;
    for (i, from) in Region::ALL.into_iter().enumerate() {
        put(&nand.join("title/00010000").join(from.title_folder()).join("data/GameData.bin"), &made_save(5 + i as u32, 300_000));
    }
    for from in Region::ALL {
        let file = nand.join("title/00010000").join(from.title_folder()).join("data/GameData.bin");
        h.state.import_from(&file);
        let lines = h.state.saves_question_lines().unwrap_or_default();
        let said = lines.iter().any(|l| l == &format!("It comes from the {} game, and works in this version too.", crate::updates::change::adjective(from)));
        // Asia's own save says nothing of where it comes from: it is the one that is here.
        assert_eq!(said, from != Region::Asia, "{from:?}: {lines:?}");
        h.state.saves.dismiss_question();
        h.state.modal = None;
    }
    // Korea's is recognised, and not promised to work.
    let korea = h.game.join("korea/title/00010000/5342344b/data/GameData.bin");
    put(&korea, &made_save(9, 400_000));
    h.state.import_from(&korea);
    let lines = h.state.saves_question_lines().unwrap();
    assert!(lines.iter().any(|l| l.contains("Korean game, which is not supported yet")), "{lines:?}");
    h.state.saves.dismiss_question();
    // One that says nothing of where it is from.
    let anywhere = h.game.join("anywhere/GameData.bin");
    put(&anywhere, &made_save(11, 500_000));
    h.state.import_from(&anywhere);
    let lines = h.state.saves_question_lines().unwrap();
    assert!(lines.iter().any(|l| l == "Where it comes from is not known. If it is from one of the game's versions, it works here."), "{lines:?}");
    // Each version's folder is known by its name, for a save found in a console's storage.
    for (folder, region) in [
        ("53423445", crate::saves::Region::NorthAmerica),
        ("53423450", crate::saves::Region::Europe),
        ("5342344a", crate::saves::Region::Japan),
        ("5342344A", crate::saves::Region::Japan),
        ("53423457", crate::saves::Region::Asia),
        ("5342344B", crate::saves::Region::Korea),
    ] {
        assert_eq!(crate::saves::region_of(&PathBuf::from(format!("/x/title/00010000/{folder}/data/GameData.bin"))), region, "{folder}");
    }
}

#[test]
fn the_launchers_words_for_versions_are_in_french_and_spanish() {
    for language in [Language::French, Language::Spanish] {
        for text in [
            "Build the game for the European version?",
            "Change Version",
            "Game built for another version: Play changes it",
            "Close while the game is built?",
            "This version of the game has one language.",
            "It comes from the European game, and works in this version too.",
            "Bring my save from the Asian game: 2000-01-02 00:00, 40 stars",
            "Game found: SB4P01, Europe (RVZ image)",
            "Extracted game found: SB4J01, Japan",
            "The Korean version is not supported yet (SB4K01)",
            "The change to the Asian version did not work",
            "The save of the Japanese game",
        ] {
            let said = sb4_look::words::say_in(language, text);
            assert_ne!(said, text, "{language:?}: {text}");
            assert!(!said.contains('{'), "{said}");
        }
    }
    assert_eq!(sb4_look::words::say_in(Language::French, "Game found: SB4P01, Europe (RVZ image)"), "Jeu trouvé : SB4P01, Europe (image RVZ)");
    assert_eq!(sb4_look::words::say_in(Language::Spanish, "Extracted game found: SB4J01, Japan"), "Juego extraído encontrado: SB4J01, Japón");
    assert_eq!(sb4_look::words::say_in(Language::French, "Build the game for the Asian version?"), "Construire le jeu pour la version asiatique ?");
}

/// The whole of it once, with real game files and a real build: the launcher with a settings file of
/// its own that points at one version's files and then another's, the button that builds the game's
/// program for them, the game started with them, and the way back. Ignored: it builds the game (some
/// minutes) and starts it. Run by hand:
/// `FACESHIP_E2E_RUN=<folder> FACESHIP_E2E_FILES='US=<folder>|EU=<folder>' FACESHIP_E2E_START=<command that starts the game from the program in
/// FACESHIP_E2E_PROGRAM, with the files of the version in FACESHIP_E2E_VERSION and says what it saw> cargo test -p sb4-launcher -- --ignored real_change`
/// with the game already built (`sb4 build <folder> --game-only`) for the first version.
#[test]
#[ignore]
fn real_change_between_two_versions_builds_the_game_and_starts_it_and_goes_back() {
    let (Some(run), Some(files), Some(start)) = (std::env::var_os("FACESHIP_E2E_RUN"), std::env::var("FACESHIP_E2E_FILES").ok(), std::env::var("FACESHIP_E2E_START").ok()) else {
        eprintln!("skipped: FACESHIP_E2E_RUN, FACESHIP_E2E_FILES and FACESHIP_E2E_START say where and how");
        return;
    };
    let folder = |id: &str| -> PathBuf {
        let list = files.split('|').filter_map(|pair| pair.split_once('=')).collect::<Vec<_>>();
        PathBuf::from(list.iter().find(|(key, _)| *key == id).unwrap_or_else(|| panic!("no folder for {id}")).1)
    };
    let (america, europe) = (folder("US"), folder("EU"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap();
    let programs = crate::updates::change::programs_in(&root);
    let e2e = PathBuf::from(run).join("e2e");
    let _ = std::fs::remove_dir_all(&e2e);
    std::fs::create_dir_all(&e2e).unwrap();
    // The launcher's settings file: its own, pointing at America's files.
    let settings_path = e2e.join("settings.toml");
    let mut settings = Settings::default();
    settings.game.extracted_dir = Some(america.clone());
    settings.save_to(&settings_path).unwrap();
    println!("settings file: {}", settings_path.display());

    let mut h = Harness::new("e2e");
    h.state = State::new(settings_path.clone());
    h.state.updates.change.root_override = Some(root.clone());
    h.state.game_exe = programs.program();
    h.state.game_built = true;
    h.state.saves.nand = Some(e2e.join("nand"));
    h.state.saves.own_game_only = true;
    h.state.refresh_checks_now();
    let exe = h.state.game_exe.clone();
    assert_eq!(h.state.updates.change.built.region_now(&exe), Some(Region::NorthAmerica), "the game is built for North America to begin with");
    assert_eq!(h.state.files_version, Some(Region::NorthAmerica));
    assert_eq!(h.state.version_mismatch(), None);
    println!("start: files {:?}, program built for {:?}, quick change to Europe possible: {}", h.state.files_version, h.state.program_version(), programs.can_change_to(Region::Europe));

    let start_game = |h: &mut Harness, version: Region, name: &str| {
        // As Play does: the files and the program checked, then the program started (muted, on a hidden desktop).
        let program = h.state.prepare_play(h.time, false).expect("Play hands back the program to start");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(&start)
            .env("FACESHIP_E2E_PROGRAM", &program)
            .env("FACESHIP_E2E_VERSION", match version {
                Region::NorthAmerica => "US",
                Region::Europe => "EU",
                Region::Japan => "JP",
                Region::Asia => "AS",
            })
            .env("FACESHIP_E2E_NAME", name)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        println!("{name}: {said}");
        assert!(out.status.success(), "{said} {}", String::from_utf8_lossy(&out.stderr));
        said
    };

    // The player chooses Europe's files.
    h.state.set_path(PathTarget::ExtractedDir, Some(europe.clone()));
    h.state.save().unwrap();
    h.state.refresh_checks_now();
    assert_eq!(h.state.files_version, Some(Region::Europe));
    assert_eq!(h.state.version_mismatch(), Some((Region::Europe, Region::NorthAmerica)));
    println!("plate: {}", says(&mut h, "Game built for another version: Play changes it"));
    // Play asks; the first button builds.
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert_eq!(h.state.updates.change.asking, Some(Region::Europe));
    assert!(says(&mut h, "Build the game for the European version?"));
    h.key(Key::Enter);
    let began = std::time::Instant::now();
    let mut shown = (0, String::new());
    loop {
        h.state.tick_change(h.time);
        h.frame(vec![]);
        match &h.state.updates.change.status {
            Change::Running { progress, .. } => {
                if (progress.step, progress.what.clone()) != shown {
                    shown = (progress.step, progress.what.clone());
                    println!("[{:>4} s] step {} of {}: {}", began.elapsed().as_secs(), progress.step, progress.steps, progress.what);
                }
            }
            _ => break,
        }
        assert!(began.elapsed().as_secs() < 3600, "the build took over an hour");
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    println!("ended after {} s: {:?}", began.elapsed().as_secs(), h.state.updates.change.status);
    assert!(matches!(h.state.updates.change.status, Change::Done { to: Region::Europe, .. }), "{:?}", h.state.updates.change.status);
    h.state.updates.change.built.forget();
    assert_eq!(h.state.updates.change.built.region_now(&exe), Some(Region::Europe));
    assert_eq!(h.state.version_mismatch(), None);
    println!("update.log:\n{}", std::fs::read_to_string(&h.state.updates.files.log).unwrap_or_default());
    start_game(&mut h, Region::Europe, "e2e-eu");

    // And back: North America's files, and the program kept for them put in place at once.
    h.state.set_path(PathTarget::ExtractedDir, Some(america));
    h.state.save().unwrap();
    h.state.refresh_checks_now();
    assert_eq!(h.state.version_mismatch(), Some((Region::NorthAmerica, Region::Europe)));
    let began = std::time::Instant::now();
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert!(matches!(h.state.updates.change.status, Change::Running { quick: true, .. }), "the kept program is put in place without a question: {:?}", h.state.updates.change.status);
    settle(&mut h);
    println!("back after {} ms: {:?}", began.elapsed().as_millis(), h.state.updates.change.status);
    assert!(matches!(h.state.updates.change.status, Change::Done { to: Region::NorthAmerica, quick: true, .. }));
    assert_eq!(h.state.updates.change.built.region_now(&exe), Some(Region::NorthAmerica));
    start_game(&mut h, Region::NorthAmerica, "e2e-us");
    println!("settings file at the end:\n{}", std::fs::read_to_string(&settings_path).unwrap());
}

#[test]
fn another_versions_disc_image_is_extracted_while_one_version_plays() {
    let mut h = harness_for("extract-other", Region::NorthAmerica);
    // The image of the same version as the folder that plays: never extracted over it.
    let image = fake_rvz(&h.game);
    h.state.set_path(PathTarget::DiscImage, Some(image.clone()));
    assert!(h.state.checks.ready() && h.state.checks.can_extract());
    assert!(!h.state.can_extract_now());
    // Europe's image: its folder is the one way to Europe's game here.
    let mut header = std::fs::read(&image).unwrap();
    header[0x58..0x5E].copy_from_slice(b"SB4P01");
    let europe = h.game.join("SB4P01.rvz");
    put(&europe, &header);
    h.state.set_path(PathTarget::DiscImage, Some(europe));
    assert_eq!(h.state.disc_version, Some(Region::Europe));
    assert!(h.state.can_extract_now(), "{:?}", h.state.checks);
}

#[test]
fn what_the_pack_lacks_of_one_version_is_not_shown_for_the_files_of_another() {
    let mut h = harness_for("lack-stale", Region::NorthAmerica);
    h.state.hd.lack = Some(sb4_hd::manage::Lack { game_id: "SB4P01".into(), textures: Some(165), texels: Some(4_631_040) });
    h.state.hd.adding = Some(sb4_hd::manage::takes_adding(&h.game, 4_631_040));
    make_files_of(&h.game, Region::Japan);
    h.state.refresh_checks_now();
    assert_eq!(h.state.files_version, Some(Region::Japan));
    assert!(h.state.hd.lack.is_none() && h.state.hd.adding.is_none(), "Europe's lack is no answer for Japan's files");
}

#[test]
fn play_waits_while_the_game_is_built_for_another_version_even_for_files_of_the_version_in_place() {
    let mut h = harness_for("play-while-building", Region::NorthAmerica);
    let root = sources(&mut h, Region::NorthAmerica);
    let _ = root;
    h.state.updates.change.status = Change::Running { to: Region::Europe, progress: crate::updates::logic::Progress::for_change(), started: std::time::Instant::now(), quick: false };
    assert_eq!(h.state.prepare_play(h.time, false), None);
    assert_eq!(h.state.modal.as_ref().map(|m| m.title.as_str()), Some("Not now"));
}

#[test]
fn the_question_about_building_is_answered_with_the_arrow_keys_too() {
    let mut h = harness_for("question-keys", Region::Europe);
    sources(&mut h, Region::NorthAmerica);
    let command = fake_build(&h, Some(program_for(Region::Europe)));
    h.state.updates.change.commands_override = Some(vec![command]);
    // Right to Not Now, then Enter: nothing is built.
    h.state.ask_version_change(Region::Europe, h.time);
    h.frame(vec![]);
    h.key(Key::ArrowRight);
    assert_eq!(h.state.updates.change.focus, 1);
    h.key(Key::Enter);
    assert_eq!((h.state.updates.change.asking, h.state.updates.change.running()), (None, false));
    // Asked again it starts on Build (the focus is not kept from the answer before), and Left, Right, Left ends there.
    h.state.ask_version_change(Region::Europe, h.time);
    assert_eq!(h.state.updates.change.focus, 0);
    h.frame(vec![]);
    for key in [Key::ArrowLeft, Key::ArrowRight, Key::ArrowLeft] {
        h.key(key);
    }
    assert_eq!(h.state.updates.change.focus, 1, "each arrow moves to the other button");
    h.key(Key::ArrowUp);
    h.key(Key::Enter);
    assert!(h.state.updates.change.running(), "{:?}", h.state.updates.change.status);
    settle(&mut h);
}
