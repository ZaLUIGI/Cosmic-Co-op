//! The launcher as an app's screen (Android): the app is a pretend one, asked for files, a game
//! bundle and the game as the real one is, and the screens are a phone's.

use super::*;
use crate::extract::Image;
use crate::host::{Host, Import, Pretend, Program, Step};
use std::sync::Arc;

/// Phones' screens lying on their side, in points: a small one, common ones, a tall one, a small
/// tablet, and a narrow window beside another app's.
pub(super) const PHONE_SIZES: [(f32, f32); 7] = [(640.0, 360.0), (731.0, 411.0), (780.0, 360.0), (915.0, 412.0), (930.0, 430.0), (960.0, 540.0), (472.0, 411.0)];

/// Makes the launcher the screen of a pretend app, whose folder is in the test's and whose game is
/// the test's.
pub(super) fn in_an_app(h: &mut Harness) -> Arc<Pretend> {
    let calls = Arc::new(Pretend::default());
    calls.answer("program", "ready:libmain.so");
    let home = h.game.join("app");
    std::fs::create_dir_all(&home).unwrap();
    h.state.host = Some(Host::new(home, calls.clone()).with_game(h.game.clone()));
    h.state.adopt_checkout_game_folder();
    h.state.refresh_checks_now();
    calls
}

fn app(name: &str) -> (Harness, Arc<Pretend>) {
    sb4_look::ui::set_phone(true);
    let mut h = Harness::new(name);
    let calls = in_an_app(&mut h);
    h.frame(vec![]);
    (h, calls)
}

/// Runs frames until `done`, or fails after a few seconds: what is picked is read on threads.
fn until(h: &mut Harness, what: &str, mut done: impl FnMut(&State) -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(&h.state) {
        assert!(std::time::Instant::now() < end, "{what}: it never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
        // (What is asked for now and then is asked for every fifth of a second.)
        h.time += 0.05;
        h.frame(vec![]);
    }
    h.frame(vec![]);
}

fn line(i: usize) -> Id {
    Id::new("app_files_menu").with(i)
}

#[test]
fn an_app_has_its_own_game_files_screen() {
    let (mut h, calls) = app("app-files");
    assert_eq!(h.state.settings.game.extracted_dir.as_ref(), Some(&h.game), "the app's folder is the game's");
    assert_eq!(h.state.program, Some(Program::Ready("libmain.so".into())));
    h.click(Id::new("home_menu").with(1usize));
    assert_eq!(h.state.screen, Screen::Files);
    // Nothing is chosen by its path.
    assert!(h.ctx.read_response(Id::new(("browse", PathTarget::ExtractedDir))).is_none());
    h.click(line(6));
    assert_eq!(calls.calls("licences"), [["Licenses"]]);
    h.click(line(7));
    assert_eq!(h.state.screen, Screen::Home);
    // No Updates screen: Quit is the line after Music.
    h.click(Id::new("home_menu").with(5usize));
    assert!(h.state.want_quit);
}

#[test]
fn a_game_bundle_is_imported_and_told_of() {
    let (mut h, calls) = app("app-import");
    h.state.screen = Screen::Files;
    h.frame(vec![]);
    calls.answer("import_state", "picking");
    h.click(line(0));
    assert_eq!(calls.calls("import").len(), 1);
    assert!(h.state.app.importing());
    calls.answer("import_state", "running:Unpacking:12000000:34000000");
    until(&mut h, "the import's progress", |s| s.app.importing());
    // Closing asks first; staying goes on with it.
    assert!(!h.state.may_quit() && h.state.updates.ask_quit);
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(Id::new("update_quit_keep"));
    assert!(h.state.app.importing() && !h.state.want_quit);
    // The same line stops it.
    h.click(line(0));
    assert_eq!(calls.calls("import_stop").len(), 1);
    calls.answer("import_state", "stopped");
    until(&mut h, "the end of a stopped import", |s| !s.app.importing());
    assert!(h.state.toast.as_ref().unwrap().0.contains("nothing was changed"));
    // One that fails says why.
    calls.answer("import_state", "failed:Damaged");
    h.click(line(0));
    until(&mut h, "the end of a failed import", |s| !s.app.importing());
    let modal = h.state.modal.take().unwrap();
    assert_eq!((modal.title.as_str(), modal.lines), ("The game bundle was not imported", vec!["The game bundle is damaged: copy it to this device again.".to_string()]));
    // One that is in place brings the look anew.
    h.state.want_reload_look = false;
    calls.answer("import_state", "done:1");
    h.frame(vec![]);
    h.click(line(0));
    until(&mut h, "the end of an import", |s| !s.app.importing());
    assert!(h.state.want_reload_look);
    assert_eq!(h.state.saved.game.extracted_dir.as_ref(), Some(&h.game));
}

#[test]
fn the_players_disc_image_is_checked_and_asks_for_its_key() {
    let (mut h, calls) = app("app-disc");
    h.state.screen = Screen::Files;
    h.frame(vec![]);
    // Nothing picked, nothing done.
    h.click(line(1));
    until(&mut h, "the answer", |s| !s.app.picking());
    assert!(h.state.modal.is_none() && h.state.extraction.is_none());
    // Not a disc image.
    let notes = h.game.join("notes.txt");
    std::fs::write(&notes, "not a disc image at all, though it is long enough to look like one").unwrap();
    calls.answer("pick", &format!("path:{}", notes.display()));
    h.click(line(1));
    until(&mut h, "the answer", |s| !s.app.picking());
    assert_eq!(h.state.modal.take().unwrap().title, "This disc image can't be used");
    // What the system's file picker could not open.
    calls.fail("pick", "No such document");
    h.frame(vec![]);
    h.click(line(1));
    until(&mut h, "the answer", |s| !s.app.picking());
    assert_eq!(h.state.modal.take().unwrap().lines, ["No such document"]);
    // One that is encrypted asks for its key, and backing out of that extracts nothing.
    h.state.app.pretend_locked(Image::At(notes));
    h.frame(vec![]);
    h.frame(vec![]);
    calls.answer("pick", "");
    h.click(Id::new(("app_key_button".to_string(), 1usize)));
    assert!(!h.state.app.busy() && h.state.extraction.is_none());
}

#[test]
fn the_touch_controls_are_set_on_the_controls_page() {
    use sb4_settings::TouchControls;
    let (mut h, _calls) = app("app-touch");
    h.open_settings(Tab::Controls);
    let slider = Id::new("touch_size");
    assert_eq!(h.state.settings.input.touch_controls, TouchControls::Auto);
    assert!(h.ctx.read_response(slider).is_some_and(|r| r.sense.drag));
    // A finger taken away by the system (a swipe of its own) while it is on a slider leaves the
    // value where it was: it ends far outside the screen.
    let on = h.rect(slider);
    let (start, far) = (on.left_center() + vec2(on.width() * 0.3, 0.0), pos2(-10_000.0, -10_000.0));
    h.frame(vec![Event::PointerMoved(start), Harness::press(start, true)]);
    h.frame(vec![Event::PointerMoved(start + vec2(30.0, 0.0))]);
    h.frame(vec![Event::PointerMoved(start + vec2(60.0, 0.0))]);
    let set = h.state.settings.input.touch_size;
    assert!(set > 0.6 && set != 1.0, "it follows the finger: {set}");
    h.frame(vec![Event::PointerMoved(far), Harness::press(far, false), Event::PointerGone]);
    h.frame(vec![]);
    assert_eq!(h.state.settings.input.touch_size, set);
    h.click(Id::new("touch_controls").with(2usize));
    assert_eq!(h.state.settings.input.touch_controls, TouchControls::Off);
    h.frame(vec![]);
    assert!(h.ctx.read_response(slider).is_none_or(|r| !r.sense.drag), "there is nothing to size");
    // A computer has no such rows.
    sb4_look::ui::set_phone(false);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("touch_controls").with(0usize)).is_none());
}

#[test]
fn play_goes_through_the_app_and_says_what_is_missing() {
    let (mut h, calls) = app("app-play");
    // Without a program for the game there is nothing to start: the Game Files screen says so.
    calls.answer("program", "missing");
    let now = h.time;
    assert!(h.state.prepare_play(now, false).is_none());
    let modal = h.state.modal.take().unwrap();
    assert_eq!(modal.title, "Game program needed");
    assert_eq!(h.state.screen, Screen::Files);
    calls.answer("program", "unusable:Mismatch");
    assert!(h.state.prepare_play(now, false).is_none());
    assert!(h.state.modal.take().unwrap().lines[0].contains("another version of this app"));
    // With one, its path is handed out (the launcher starts nothing itself).
    calls.answer("program", "ready:libmain.so");
    let ready = h.state.prepare_play(now, false);
    assert!(h.state.modal.is_none(), "{:?}", h.state.modal.as_ref().map(|m| &m.lines));
    assert_eq!(ready, Some(PathBuf::from("libmain.so")));
}

#[test]
fn a_failed_game_offers_its_report_to_other_apps() {
    let (mut h, calls) = app("app-failed");
    let report = h.game.join("crash.txt");
    h.state.game_failed(vec!["The game crashed (signal 11)".into()], Some(report.clone()));
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.state.app.failure().is_some() && h.state.modal.is_none());
    h.click(Id::new(("app_failed_button".to_string(), 0usize)));
    assert_eq!(calls.calls("share"), [[report.to_string_lossy().into_owned()]]);
    assert!(!h.state.app.busy());
    // Without one there is only the message.
    h.state.game_failed(vec!["Exit code 1".into()], None);
    assert_eq!(h.state.modal.take().unwrap().title, "The game stopped");
}

#[test]
fn a_graphics_driver_is_installed_whole_or_not_at_all() {
    let (mut h, calls) = app("app-driver");
    let folder = h.state.host.as_ref().unwrap().driver_folder();
    let package = |h: &Harness, name: &str, files: &[(&str, &str)]| {
        let path = h.game.join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        format!("path:{}", path.display())
    };
    let meta = r#"{"name":"Test Driver 1","libraryName":"vulkan.test.so"}"#;
    let pick = |h: &mut Harness, line_of_list: usize| {
        h.state.screen = Screen::Files;
        h.frame(vec![]);
        h.click(line(5));
        let id = h.state.popup.as_ref().expect("the list of drivers").id;
        h.state.popup = None;
        h.state.popup_result = Some((id, line_of_list));
        h.frame(vec![]);
        until(h, "the driver", |s| !s.app.picking());
    };
    h.state.settings.launcher.system_driver = true;
    calls.answer("pick", &package(&h, "driver.zip", &[("meta.json", meta), ("vulkan.test.so", "a library")]));
    pick(&mut h, 1);
    assert!(h.state.modal.is_none(), "{:?}", h.state.modal.as_ref().map(|m| &m.lines));
    assert!(folder.join("vulkan.test.so").is_file() && !h.state.settings.launcher.system_driver);
    assert!(!h.game.join("driver.zip").exists(), "the copy that was picked goes");
    // One without the library it names leaves the one that is there.
    calls.answer("pick", &package(&h, "bad.zip", &[("meta.json", meta)]));
    pick(&mut h, 2);
    assert_eq!(h.state.modal.take().unwrap().title, "This graphics driver can't be used");
    assert!(folder.join("vulkan.test.so").is_file());
    // The device's own is one line up, and the player's stays to be gone back to.
    pick(&mut h, 0);
    assert!(h.state.settings.launcher.system_driver && folder.is_dir());
    pick(&mut h, 1);
    assert!(!h.state.settings.launcher.system_driver);
}

#[test]
fn an_adreno_7xx_is_told_of_graphics_driver_before_play_until_one_is_chosen() {
    let (mut h, _) = app("app-driver-note");
    h.state.gpus = vec!["Adreno (TM) 740".into()];
    let button = |i: usize| Id::new(("app_driver_note_button".to_string(), i));
    let play = |h: &mut Harness| {
        let started = h.state.prepare_play(h.time, false).is_some();
        h.frame(vec![]);
        h.frame(vec![]);
        started
    };
    assert!(!play(&mut h) && h.state.app.driver_note.is_some(), "told first, nothing started");
    // Cancel starts nothing, and the next Play tells it again.
    h.click(button(2));
    assert!(h.state.app.driver_note.is_none() && !h.state.want_play);
    assert!(!play(&mut h) && h.state.app.driver_note.is_some());
    // Graphics Driver opens the list of drivers on the Game Files screen.
    h.click(button(0));
    assert_eq!((h.state.screen, h.state.popup.as_ref().map(|p| p.id)), (Screen::Files, Some(Id::new("app_driver_list"))));
    assert!(h.state.settings.launcher.driver_note_shown && !h.state.want_play);
    h.state.popup = None;
    // Told once: Play then plays.
    assert!(play(&mut h) && h.state.app.driver_note.is_none());
}

#[test]
fn play_anyway_plays_and_a_driver_of_ones_own_is_not_told_of() {
    let (mut h, _) = app("app-driver-anyway");
    h.state.gpus = vec!["Adreno (TM) 740".into()];
    assert!(h.state.prepare_play(h.time, false).is_none());
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(Id::new(("app_driver_note_button".to_string(), 1usize)));
    assert!(h.state.settings.launcher.driver_note_shown && h.state.want_play, "the game is started");
    // Nor is it told with a driver of the player's, or on another chip.
    let (mut h, _) = app("app-driver-own");
    let host = h.state.host.clone().unwrap();
    h.state.gpus = vec!["Adreno (TM) 740".into()];
    assert!(h.state.driver_note_due(&host));
    let folder = host.driver_folder();
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("meta.json"), r#"{"name":"Turnip","libraryName":"vulkan.test.so"}"#).unwrap();
    std::fs::write(folder.join("vulkan.test.so"), "a library").unwrap();
    assert!(!h.state.driver_note_due(&host));
    std::fs::remove_dir_all(&folder).unwrap();
    h.state.gpus = vec!["Adreno (TM) 660".into()];
    assert!(!h.state.driver_note_due(&host));
}

#[test]
fn a_driver_of_ones_own_that_stops_the_game_before_its_first_picture_is_set_aside() {
    let (mut h, _) = app("app-driver-aside");
    h.state.gpus = vec!["Adreno (TM) 740".into()];
    let host = h.state.host.clone().unwrap();
    let folder = host.driver_folder();
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("meta.json"), r#"{"name":"Turnip","libraryName":"vulkan.test.so"}"#).unwrap();
    std::fs::write(folder.join("vulkan.test.so"), "a library").unwrap();
    std::fs::write(host.game_log(), "[render] Vulkan driver: vulkan.test.so (through libadrenotools)\n").unwrap();
    let started = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
    // Closed by Android for memory before its first picture: not the driver's doing.
    let mut lines = vec!["Android closed the game to free memory.".to_string()];
    h.state.driver_after_failure(&host, false, started, &mut lines);
    assert!(!h.state.settings.launcher.system_driver && lines.len() == 1, "{lines:?}");
    // Crashed before it: set aside, and saved at once.
    let mut lines = vec!["The game crashed (signal 6)".to_string()];
    h.state.driver_after_failure(&host, true, started, &mut lines);
    assert!(h.state.settings.launcher.system_driver, "the device's own from the next start");
    assert!(std::fs::read_to_string(&h.state.settings_path).unwrap().contains("system_driver = true"));
    assert!(lines[0].contains("Turnip") && lines[0].contains("Graphics Driver"), "{lines:?}");
    // The device's own then loses the chip: the message names Graphics Driver.
    std::fs::write(host.game_log(), "error: Vulkan: The logical device has been lost\n").unwrap();
    let reset = "error: the graphics card was reset, or its driver was replaced, while the game ran: start the game again";
    let mut lines = vec![reset.to_string(), "The game crashed (signal 6)".to_string()];
    h.state.driver_after_failure(&host, true, started, &mut lines);
    assert!(lines[0].starts_with("Qualcomm's own driver lost"), "{lines:?}");
    assert!(!lines.iter().any(|line| line == reset), "not another start, which loses it again: {lines:?}");
    // A log older than the run is the last run's, and says nothing of this one.
    let mut lines = vec!["The game crashed (signal 6)".to_string()];
    h.state.driver_after_failure(&host, true, std::time::SystemTime::now() + std::time::Duration::from_secs(60), &mut lines);
    assert_eq!(lines.len(), 1, "{lines:?}");
}

#[test]
fn a_mod_is_installed_from_a_file_of_the_players() {
    let (mut h, calls) = app("app-mod");
    let archive = h.game.join("Starlight Remix.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("Mod/riivolution/mod.xml", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut zip, b"<wiidisc/>").unwrap();
    zip.finish().unwrap();
    calls.answer("pick", &format!("path:{}", archive.display()));
    h.state.screen = Screen::Mods;
    h.frame(vec![]);
    h.click(Id::new("mods_menu").with(3usize));
    until(&mut h, "the mod", |s| s.settings.game.mods.contains(&"Starlight Remix".to_string()));
    assert_eq!(calls.calls("pick"), [["mod"]]);
    assert!(h.state.mods_dir().join("Starlight Remix").is_dir() && !archive.exists());
}

#[test]
fn a_save_goes_in_and_out_through_the_apps_file_picker() {
    let (mut h, calls) = app("app-save");
    let host = h.state.host.clone().unwrap();
    h.state.saves.own_game_only = true;
    let place = crate::saves::Place { nand: host.nand(), backups: h.game.join("launcher").join("backups"), version: h.state.save_version() };
    put(&place.save_file(), &made_save(5, 100));
    h.state.screen = Screen::Files;
    h.frame(vec![]);
    // No folder to open: the list has a line less, and Delete Save is still Delete Save.
    h.click(line(4));
    let list = h.state.popup.take().unwrap();
    assert!(!list.items.iter().any(|i| i == "Open Save Folder") && list.items[3] == "Delete Save", "{:?}", list.items);
    // Exported: written where the app can read it, saved by the app, and the copy goes.
    calls.answer("save", "saved");
    h.state.popup_result = Some((list.id, 2));
    until(&mut h, "the export", |s| s.toast.as_ref().is_some_and(|(text, _)| text == "Exported your save."));
    let made = &calls.calls("save")[0];
    assert!(!std::path::Path::new(&made[0]).exists() && made[0].contains("tmp"));
    // Imported: only a file can be picked.
    let other = h.game.join("other.bin");
    put(&other, &made_save(60, 9000));
    calls.answer("pick", &format!("path:{}", other.display()));
    h.click(line(3));
    let list = h.state.popup.take().unwrap();
    assert_eq!(list.items, ["Choose a save file..."]);
    h.state.popup_result = Some((list.id, 0));
    until(&mut h, "the question about the import", |s| s.saves.busy() && !calls.calls("pick").is_empty() && s.saves.question_up());
}

/// The states of the app's own screens, at each phone size.
pub(super) fn sweep(h: &mut Harness) -> Vec<Short> {
    let mut found = Vec::new();
    let files = At::Screen(Screen::Files);
    let home = At::Screen(Screen::Home);
    // No game, no program; then each thing that can be wrong with the program.
    reset(h);
    h.state.game_built = false;
    h.state.program = Some(Program::Missing);
    found.extend(look_at(h, "No game program", files));
    found.extend(look_at(h, "No game program", home));
    for reason in ["Mismatch", "LinkFailed", "NotElf", "Truncated"] {
        reset(h);
        let Program::Unusable(why) = crate::host::tests_program(&format!("unusable:{reason}")) else { panic!("{reason}") };
        h.state.program = Some(Program::Unusable(why));
        h.state.game_built = false;
        found.extend(look_at(h, &format!("Program {reason}"), files));
    }
    // An import, step by step, and what may come of it.
    for (step, done, total) in [(Step::Checking, 0, 0), (Step::Unpacking, 1_234_000_000, 3_456_000_000), (Step::Finishing, 0, 0), (Step::CleaningUp, 0, 0)] {
        reset(h);
        h.state.app.pretend_import(Import::Running { step, done, total });
        found.extend(look_at(h, &format!("Import, {step:?}"), files));
        if step == Step::Unpacking {
            h.state.updates.ask_quit = true;
            found.extend(look_at(h, "Close during an import", files));
        }
    }
    let problems = [
        "CantRead", "NotAZip", "Unsupported", "NoManifest", "BadManifest", "NewerFormat", "ContractMismatch", "UnsafePath", "NoSpace:3500000000:1200000000", "Damaged",
        "LibraryUnusable", "CantSave", "",
    ];
    for problem in problems {
        reset(h);
        let Import::Failed(why) = crate::host::tests_import(&format!("failed:{problem}")) else { panic!("{problem}") };
        h.state.show_modal("The game bundle was not imported", vec![why]);
        found.extend(look_at(h, &format!("Import failed, {problem}"), files));
    }
    // An extraction, the key question, a driver of the player's own.
    reset(h);
    h.state.extraction = Some(crate::extract::Job::pretend("disc.rvz".into(), h.game.join("app").join("extracted"), 1234, 3940));
    found.extend(look_at(h, "Extracting in an app", files));
    h.state.updates.ask_quit = true;
    found.extend(look_at(h, "Close during an extraction in an app", files));
    reset(h);
    h.state.app.pretend_locked(Image::At("disc.wbfs".into()));
    found.extend(look_at(h, "Key question", files));
    let driver = h.state.host.as_ref().unwrap().driver_folder();
    put(&driver.join("meta.json"), br#"{"name":"Mesa Turnip driver 25.3.0 (revision 11)","libraryName":"v.so"}"#);
    put(&driver.join("v.so"), b"x");
    reset(h);
    h.state.hd_pack = Some(h.game.join("hd"));
    found.extend(look_at(h, "A driver of one's own", files));
    // The game failed, with a report.
    reset(h);
    let report = PathBuf::from("/storage/emulated/0/Android/data/io.github.zaluigi.cosmiccoopr/files/sb4-recomp/crashes/crash-20261214-213000.txt");
    let lines = vec![
        "thread 'main' panicked at game/app/src/main.rs:812:14: called `Result::unwrap()` on an `Err` value: Os { code: 5, kind: PermissionDenied }".to_string(),
        "The game crashed (signal 11)".to_string(),
    ];
    h.state.game_failed(lines, Some(report));
    found.extend(look_at(h, "The game stopped, with a report", home));
    // The longest toasts of an app.
    for toast in ["Your game is in place, with the HD texture pack.", "Close the game first: it reads its files while it runs.", "The import was stopped: nothing was changed.", "The game draws with Mesa Turnip driver 25.3.0 (revision 11) from its next start."] {
        reset(h);
        h.state.toast = Some((toast.to_string(), h.time + 1000.0));
        found.extend(look_at(h, "Toast", files));
    }
    reset(h);
    found
}

fn every_text_shows_on_a_phone_in(language: sb4_settings::Language, folder: &str) {
    sb4_look::ui::set_phone(true);
    let Some(found) = sweep_in(language, folder) else { return };
    let said = |text: &str| sb4_look::words::say_in(language, text);
    for text in ["Import Game Bundle", "Graphics Driver", "Install from a File", "Key file needed", "Send the Report", "Close during an import?", "Unpacking your game: 1234 of 3456 MB", "Binding: Fast-forward"] {
        assert!(SEEN.with(|seen| seen.borrow().contains(&said(text))), "{language:?}: the sweep never drew {:?}", said(text));
    }
    println!("{language:?}:\n{}", report(&found));
    let failing: Vec<Short> = found.into_iter().filter(|f| !f.allowed).collect();
    assert!(failing.is_empty(), "text not shown in full on a phone:\n{}", report(&failing));
}

#[test]
fn every_text_shows_in_full_on_a_phone() {
    every_text_shows_on_a_phone_in(sb4_settings::Language::English, "fit-phone");
}

#[test]
fn every_text_shows_in_full_on_a_phone_in_french() {
    every_text_shows_on_a_phone_in(sb4_settings::Language::French, "fit-phone-fr");
}

#[test]
fn every_text_shows_in_full_on_a_phone_in_spanish() {
    every_text_shows_on_a_phone_in(sb4_settings::Language::Spanish, "fit-phone-es");
}
