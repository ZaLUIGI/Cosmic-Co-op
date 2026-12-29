//! The Mods screen's GameBanana list and a mod's page, with a GameBanana of the tests' own: two
//! made-up mods, one a zip and one a rar, with pictures, and a browser that only takes note.

use super::*;
use crate::gamebanana::{Details, File, Listed, Page, Picture};
use crate::mods_page::{SEARCH_ID as SEARCH, Source, View};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn assert_no_jobs(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        assert!(!entry.unwrap().file_name().to_string_lossy().starts_with(".faceship-job-"), "nothing is left of the download");
    }
}

/// The pages the made-up browser was asked to open.
static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn picture_url(id: u64, size: &str) -> String {
    format!("https://images.gamebanana.com/img/ss/mods/{size}-90_{id}.jpg")
}

fn listed(id: u64, name: &str) -> Listed {
    Listed {
        id,
        name: name.into(),
        author: "Someone".into(),
        category: "Maps".into(),
        version: "1.2".into(),
        likes: 34,
        views: 47_754,
        added: 1_656_961_982,
        updated: Some(1_768_821_062),
        thumbnail: Some(picture_url(id, "220")),
    }
}

fn file(id: u64, name: &str) -> File {
    File {
        id,
        name: name.into(),
        size: 128_401_502,
        md5: "0123456789abcdef0123456789abcdef".into(),
        scan: "clean".into(),
        url: format!("https://gamebanana.com/dl/{id}"),
        added: 1_680_709_685,
        downloads: 664,
        description: String::new(),
        has_contents: true,
        archived: false,
    }
}

/// A page of a list of `total`, 20 to a page.
fn page_of(listed: Vec<Listed>, page: u32, total: u64) -> Page {
    Page { listed, total, complete: u64::from(page) * 20 >= total }
}

fn fake_list(page: u32) -> Result<Page, String> {
    let mods = if page == 1 { vec![listed(101, "Cosmic Garden Galaxy"), listed(102, "Starlight Remix")] } else { Vec::new() };
    Ok(page_of(mods, page, 2))
}

/// GameBanana's search, made up: "remix" finds a mod the list does not have first, and the
/// one that has it in its name; "nothing" finds nothing; "broken" fails.
fn fake_search(query: &str, page: u32) -> Result<Page, String> {
    SEARCHED.lock().unwrap().push(query.to_string());
    match query {
        "remix" => Ok(page_of(vec![listed(103, "Remixed Comets"), listed(102, "Starlight Remix")], page, 2)),
        "broken" => Err("timed out".into()),
        _ => Ok(page_of(Vec::new(), page, 0)),
    }
}

/// What the made-up search was asked for.
static SEARCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn fake_profile(id: u64) -> Result<Details, String> {
    let one = match id {
        101 => listed(101, "Cosmic Garden Galaxy"),
        104 => listed(104, "Slow Galaxy"),
        _ => listed(102, "Starlight Remix"),
    };
    let files = if id == 101 {
        vec![file(901, "cosmic_garden_galaxy_v12.zip")]
    } else if id == 104 {
        vec![file(904, "slow_galaxy.zip")]
    } else {
        vec![file(902, "starlight_remix_v12.rar"), File { has_contents: false, scan: "unknown".into(), size: 106, ..file(903, "use_link_below.zip") }]
    };
    Ok(Details {
        id,
        name: one.name.clone(),
        author: one.author.clone(),
        category: one.category.clone(),
        version: one.version.clone(),
        description: "Three new galaxies to explore, with a comet in each.".into(),
        text: "A level pack made for testing.\n\nFeatures\n\n· Three galaxies\n· Nine stars\n· New music for each".into(),
        downloads: 3_816,
        likes: one.likes,
        views: one.views,
        added: one.added,
        updated: one.updated,
        pictures: (0..3)
            .map(|n| Picture {
                small: picture_url(id * 10 + n, "220"),
                large: picture_url(id * 10 + n, "530"),
                caption: if n == 1 { "The second galaxy".into() } else { String::new() },
            })
            .collect(),
        files,
        elsewhere: if id == 102 { vec!["mediafire.com".into()] } else { Vec::new() },
        credits: vec![("Key Authors".into(), vec!["Someone".into(), "Someone Else".into()])],
    })
}

fn fake_picture(_url: &str) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(64, 36, image::Rgba([40, 120, 200, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

/// "Downloads" a zip or a rar Riivolution mod, as the file's name says; a "slow" one comes a
/// byte at a time until it is cancelled (as a real download leaves a part file behind until
/// then).
fn fake_download(file: &File, folder: &Path, progress: &dyn Fn(u64) -> bool) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let out = folder.join(&file.name);
    if file.name.starts_with("slow") {
        let part = out.with_extension("part");
        std::fs::write(&part, b"part").map_err(|e| e.to_string())?;
        for done in 1..4000 {
            if !progress(done) {
                let _ = std::fs::remove_file(&part);
                return Err(crate::mod_install::STOPPED.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        return Err("it was never cancelled".into());
    }
    if file.name.ends_with(".rar") {
        std::fs::write(&out, crate::mod_install::TEST_RAR).map_err(|e| e.to_string())?;
    } else {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&out).map_err(|e| e.to_string())?);
        for (name, bytes) in [("Mod/riivolution/garden.xml", &b"<wiidisc/>"[..]), ("Mod/garden/StageData/a.arc", b"a")] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
            zip.write_all(bytes).map_err(|e| e.to_string())?;
        }
        zip.finish().map_err(|e| e.to_string())?;
    }
    if !progress(file.size / 2) || !progress(file.size) {
        let _ = std::fs::remove_file(&out);
        return Err(crate::mod_install::STOPPED.into());
    }
    Ok(out)
}

fn fake_open(url: &str) -> std::io::Result<()> {
    OPENED.lock().unwrap().push(url.to_string());
    Ok(())
}

/// The folders the made-up bin was given.
static BINNED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The system's bin, made up: takes note, and removes the (test's own) folder, unless it is
/// one named to fail.
fn fake_bin(path: &Path) -> std::io::Result<()> {
    if path.ends_with("Stuck Mod") {
        return Err(std::io::Error::other("the folder is in use"));
    }
    BINNED.lock().unwrap().push(path.to_path_buf());
    std::fs::remove_dir_all(path)
}

fn source() -> Source {
    Source { list: fake_list, search: fake_search, profile: fake_profile, picture: fake_picture, download: fake_download, open_link: fake_open, bin: fake_bin }
}

/// Runs frames until `done`, as long as the threads behind the screen take.
fn wait(h: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
    for _ in 0..600 {
        if done(h) {
            return;
        }
        h.frame(vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{what} never happened");
}

#[test]
fn gamebanana_shows_each_mod_with_its_picture_and_installs_it_with_a_click() {
    let mut h = Harness::new("mods-gamebanana");
    h.state.mods.source = source();
    h.click(Id::new("home_menu").with(2usize));
    assert_eq!(h.state.screen, Screen::Mods);
    h.click(Id::new("mods_menu").with(2usize));
    assert_eq!(h.state.mods.view, View::Browse);
    wait(&mut h, "the list", |h| h.state.mods.listed_count() == 2);
    // Each mod's picture comes in.
    wait(&mut h, "the pictures", |h| h.state.mods.pictures_in() == 2);

    // Install on the list's row: downloaded, unpacked, in the mods folder and turned on.
    h.click(Id::new(("gamebanana_install", 101u64)));
    wait(&mut h, "the install", |h| !h.state.mods.installing() && h.state.mods.result_of(101).is_some());
    assert_eq!(h.state.mods.result_of(101), Some(&Ok(vec!["Cosmic Garden Galaxy".to_string()])));
    let folder = h.state.mods_dir().join("Cosmic Garden Galaxy");
    assert!(folder.join("riivolution/garden.xml").is_file());
    assert!(h.state.settings.game.mods.contains(&"Cosmic Garden Galaxy".to_string()));
    // Nothing is left of the download.
    assert_no_jobs(&h.state.mods_dir());
    // The row says it is installed now, with no button.
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new(("gamebanana_install", 101u64))).is_none());
    assert!(h.ctx.read_response(Id::new(("gamebanana_install", 102u64))).is_some());

    // A click on the other row opens its page: its pictures, its files, and Install.
    h.click(Id::new(("gamebanana_mod", 102u64)));
    assert_eq!(h.state.mods.view, View::Mod);
    assert_eq!(h.state.mods.open_id(), Some(102));
    wait(&mut h, "its page", |h| h.state.mods.page_read(102));
    h.frame(vec![]);
    for n in 0..3u64 {
        assert!(h.ctx.read_response(Id::new(("gamebanana_picture", 102u64, n as usize))).is_some(), "picture {n} is in the strip");
    }
    assert!(h.ctx.read_response(Id::new(("gamebanana_file", 902u64))).is_some());
    // A rar mod installs as a zip one does (where the system reads rar: every Windows 10 since
    // 2018 and macOS do).
    h.click(Id::new(("gamebanana_install_page", 102u64)));
    wait(&mut h, "the rar install", |h| !h.state.mods.installing() && h.state.mods.result_of(102).is_some());
    let rar_read = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap_or_default()).join("System32/tar.exe").is_file() || cfg!(target_os = "macos");
    if rar_read {
        assert_eq!(h.state.mods.result_of(102), Some(&Ok(vec!["Starlight Remix".to_string()])));
        assert!(h.state.mods_dir().join("Starlight Remix/riivolution/mod.xml").is_file());
        assert!(h.state.settings.game.mods.contains(&"Starlight Remix".to_string()));
    }

    // Its page on GameBanana opens in the browser.
    h.click(Id::new(("gamebanana_visit", 102u64)));
    assert!(OPENED.lock().unwrap().contains(&"https://gamebanana.com/mods/102".to_string()));

    // Back goes to the list, to the row the page was opened from (the search box is row 0).
    h.pointer_away();
    h.key(Key::Escape);
    assert_eq!(h.state.mods.view, View::Browse);
    assert_eq!(h.state.row, 2);
    assert_eq!(h.state.focus, Focus::Panel);
}

#[test]
fn install_again_turns_the_older_copy_off_and_keeps_it() {
    let mut h = Harness::new("mods-gamebanana-again");
    h.state.mods.source = source();
    h.state.screen = Screen::Mods;
    h.state.mods.fill_for_tests(vec![listed(101, "Cosmic Garden Galaxy")], vec![fake_profile(101).unwrap()]);
    h.state.open_mod_for_tests(101);
    h.frame(vec![]);
    let install = Id::new(("gamebanana_install_page", 101u64));
    h.click(install);
    wait(&mut h, "the install", |h| !h.state.mods.installing() && h.state.mods.result_of(101).is_some());
    let loadout = crate::loadouts::save_as_new(&mut h.state.settings.launcher.loadouts, &["Other".to_string(), "Cosmic Garden Galaxy".to_string()]).unwrap();
    h.frame(vec![]);
    h.click(install);
    wait(&mut h, "the second install", |h| !h.state.mods.installing() && h.state.mods.result_of(101).is_some());
    assert_eq!(h.state.mods.result_of(101), Some(&Ok(vec!["Cosmic Garden Galaxy (2)".to_string()])));
    let mods = &h.state.settings.game.mods;
    assert!(mods.contains(&"Cosmic Garden Galaxy (2)".to_string()), "the new copy is on: {mods:?}");
    assert!(!mods.contains(&"Cosmic Garden Galaxy".to_string()), "the older copy is off: {mods:?}");
    assert!(h.state.mods_dir().join("Cosmic Garden Galaxy/riivolution").is_dir(), "the older copy is kept");
    // A loadout that had the older copy has the new one in its place.
    assert_eq!(h.state.settings.launcher.loadouts[&loadout].mods, ["Other", "Cosmic Garden Galaxy (2)"]);
}

/// Page 2 of the list fails the first time it is asked for.
fn flaky_list(page: u32) -> Result<Page, String> {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    match page {
        1 => Ok(page_of((0..20).map(|n| listed(500 + n, &format!("Mod {n}"))).collect(), 1, 25)),
        2 if ASKED.fetch_add(1, Ordering::SeqCst) == 0 => Err("timed out".into()),
        _ => Ok(page_of((20..25).map(|n| listed(500 + n, &format!("Mod {n}"))).collect(), page, 25)),
    }
}

#[test]
fn a_page_of_the_list_that_fails_says_so_and_can_be_asked_for_again() {
    let mut h = Harness::new("mods-gamebanana-flaky");
    h.state.mods.source = Source { list: flaky_list, ..source() };
    h.state.show_gamebanana(None);
    wait(&mut h, "the first page and the failed second", |h| h.state.mods.listed_count() == 20 && h.state.mods.list_failed());
    h.frame(vec![]);
    // Try Again is the row after the search box and the twenty mods: the keys go there, and
    // Enter asks again.
    assert!(h.ctx.read_response(Id::new("gamebanana_next")).is_some(), "Try Again is drawn");
    h.pointer_away();
    h.state.row = 21;
    h.state.row_moved = true;
    h.frame(vec![]);
    h.key(Key::Enter);
    wait(&mut h, "the rest of the list", |h| h.state.mods.listed_count() == 25);
    assert!(!h.state.mods.list_failed());
}

#[test]
fn a_mods_files_that_cannot_be_installed_say_why() {
    let mut h = Harness::new("mods-gamebanana-files");
    h.state.mods.source = source();
    h.state.screen = Screen::Mods;
    let details = fake_profile(102).unwrap();
    h.state.mods.fill_for_tests(vec![listed(101, "Cosmic Garden Galaxy"), listed(102, "Starlight Remix")], vec![details]);
    h.state.open_mod_for_tests(102);
    h.frame(vec![]);
    h.frame(vec![]);
    // The placeholder file is drawn but cannot be clicked into an install.
    let placeholder = Id::new(("gamebanana_file", 903u64));
    h.click(placeholder);
    assert!(!h.state.mods.installing());
    assert!(h.state.mods.result_of(102).is_none());
}

/// The lines of text one frame draws.
fn texts(h: &mut Harness) -> Vec<String> {
    h.theme.watch_text(true);
    h.frame(vec![]);
    let (_, drawn) = h.theme.take_watched();
    h.theme.watch_text(false);
    drawn.into_iter().map(|d| d.text).collect()
}

/// Types `text`, a letter at a time, as the window passes them on.
fn type_text(h: &mut Harness, text: &str) {
    for c in text.chars() {
        h.frame(vec![Event::Text(c.to_string())]);
    }
}

#[test]
fn the_search_box_finds_mods_on_gamebanana_and_clear_brings_the_list_back() {
    let mut h = Harness::new("mods-gamebanana-search");
    h.state.mods.source = source();
    h.state.show_gamebanana(None);
    wait(&mut h, "the list", |h| h.state.mods.listed_count() == 2);
    h.frame(vec![]);

    // Enter on the box (the list's first row) starts typing into it: the keys are the box's
    // now, so Backspace takes a letter off and does not leave the screen.
    h.pointer_away();
    h.state.row = 0;
    h.state.row_moved = true;
    h.frame(vec![]);
    h.key(Key::Enter);
    assert!(h.state.mods.typing(), "the box is typed into");
    type_text(&mut h, "rex");
    h.key(Key::Backspace);
    assert_eq!(h.state.mods.search_text(), "re");
    assert_eq!(h.state.screen, Screen::Mods);
    assert_eq!(h.state.mods.view, View::Browse);
    // Two letters: the list's names are searched, GameBanana is not asked.
    for _ in 0..60 {
        h.frame(vec![]);
    }
    assert!(h.ctx.read_response(Id::new(("gamebanana_mod", 102u64))).is_some(), "Starlight Remix has \"re\"");
    assert!(h.ctx.read_response(Id::new(("gamebanana_mod", 101u64))).is_none(), "Cosmic Garden Galaxy has not");
    // (Only this test types these: the tests run side by side.)
    let asked = |h: &str| SEARCHED.lock().unwrap().iter().filter(|q| q.starts_with(h)).cloned().collect::<Vec<_>>();
    assert!(asked("re").is_empty());

    // Enter searches GameBanana at once, and leaves the box: what it found is shown, in its
    // order, a mod the list did not have included.
    type_text(&mut h, "mix");
    h.key(Key::Enter);
    assert!(!h.state.mods.typing());
    wait(&mut h, "the search", |h| h.state.mods.found_ids().is_some());
    assert_eq!(h.state.mods.found_ids(), Some(vec![103, 102]));
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new(("gamebanana_mod", 103u64))).is_some(), "the mod found is drawn");
    assert!(h.ctx.read_response(Id::new(("gamebanana_mod", 101u64))).is_none());
    assert_eq!(asked("re"), ["remix"], "asked once, not at each letter");

    // Down from the box goes to the first mod; Enter opens it; Back comes back to its row.
    h.key(Key::Enter);
    h.key(Key::ArrowDown);
    assert!(!h.state.mods.typing());
    assert_eq!(h.state.row, 1);
    h.key(Key::Enter);
    assert_eq!(h.state.mods.open_id(), Some(103));
    h.key(Key::Escape);
    assert_eq!(h.state.mods.view, View::Browse);
    assert_eq!(h.state.row, 1);
    assert_eq!(h.state.mods.found_ids(), Some(vec![103, 102]), "the search is kept");

    // Clear empties the box and brings the whole list back.
    h.click(Id::new("gamebanana_search_clear"));
    assert_eq!(h.state.mods.search_text(), "");
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new(("gamebanana_mod", 101u64))).is_some());
    assert!(h.ctx.read_response(Id::new(("gamebanana_mod", 103u64))).is_none());

    // A click on the box types into it; a search that finds nothing says so; a click
    // elsewhere leaves the box.
    h.click(Id::new(SEARCH));
    assert!(h.state.mods.typing());
    type_text(&mut h, "nothing");
    wait(&mut h, "the empty search", |h| h.state.mods.found_ids().is_some_and(|f| f.is_empty()));
    let said = texts(&mut h).join(" ");
    assert!(said.contains("GameBanana has no mods for the game that match"), "it says nothing was found: {said}");
    let elsewhere = h.rect(Id::new("mods_menu").with(0usize)).center();
    h.click_at(elsewhere);
    assert!(!h.state.mods.typing());
}

#[test]
fn a_search_that_fails_says_so_and_can_be_asked_again() {
    let mut h = Harness::new("mods-gamebanana-search-fails");
    h.state.mods.source = source();
    h.state.show_gamebanana(None);
    wait(&mut h, "the list", |h| h.state.mods.listed_count() == 2);
    h.frame(vec![]);
    h.click(Id::new(SEARCH));
    type_text(&mut h, "broken");
    h.key(Key::Enter);
    wait(&mut h, "the failed search", |h| h.ctx.read_response(Id::new("gamebanana_search_again")).is_some());
    let asked = SEARCHED.lock().unwrap().iter().filter(|q| q.as_str() == "broken").count();
    h.click(Id::new("gamebanana_search_again"));
    wait(&mut h, "the search asked again", |_| SEARCHED.lock().unwrap().iter().filter(|q| q.as_str() == "broken").count() > asked);
}

/// A mod folder of `name` in the test's mods folder, turned on; `save`: its XML keeps a save.
fn mod_folder(h: &mut Harness, name: &str, save: bool) -> PathBuf {
    let folder = h.state.mods_dir().join(name);
    std::fs::create_dir_all(folder.join("riivolution")).unwrap();
    let keeps = if save { r#"<savegame external="/Save" />"# } else { "" };
    std::fs::write(folder.join("riivolution/mod.xml"), format!(r#"<wiidisc version="1"><id game="SB4"/><patch id="p">{keeps}</patch></wiidisc>"#)).unwrap();
    crate::mods_page::set_on(&mut h.state.settings.game.mods, name, true);
    folder
}

/// Presses mod `name`'s Uninstall, and waits for the question it asks (a frame later).
fn press_uninstall(h: &mut Harness, name: &str) {
    h.click(Id::new(("mod_uninstall", name)));
    h.frame(vec![]);
}

#[test]
fn uninstall_asks_first_and_moves_the_mods_folder_to_the_bin() {
    let mut h = Harness::new("mods-uninstall");
    h.state.mods.source = source();
    let kept = mod_folder(&mut h, "Kept Mod", false);
    let gone = mod_folder(&mut h, "Saving Mod", true);
    h.click(Id::new("home_menu").with(2usize));
    h.click(Id::new("mods_menu").with(0usize));
    assert_eq!(h.state.mods.view, View::Installed);
    h.frame(vec![]);
    let button = Id::new(("mod_uninstall", "Saving Mod"));

    // Asked first; Keep It leaves it as it is.
    press_uninstall(&mut h, "Saving Mod");
    assert_eq!(h.state.mods.asking_uninstall(), Some(("Saving Mod", true)), "the question says it keeps its own save");
    let said = texts(&mut h);
    assert!(said.iter().any(|t| t == "Uninstall this mod?") && said.iter().any(|t| t.contains("goes with it")), "{said:?}");
    h.click(Id::new(("mods_uninstall_button", 1usize)));
    assert_eq!(h.state.mods.asking_uninstall(), None);
    assert!(gone.is_dir() && h.state.settings.game.mods.contains(&"Saving Mod".to_string()));

    // Uninstall: to the bin, off, out of the list; the other mod as it was.
    press_uninstall(&mut h, "Saving Mod");
    h.click(Id::new(("mods_uninstall_button", 0usize)));
    wait(&mut h, "the uninstall", |h| !h.state.mods.removing());
    assert!(BINNED.lock().unwrap().contains(&gone));
    assert!(!gone.exists() && kept.is_dir());
    assert_eq!(h.state.settings.game.mods, vec!["Kept Mod".to_string()]);
    assert!(h.state.mods.status_text().contains("Saving Mod is uninstalled"), "{}", h.state.mods.status_text());
    h.frame(vec![]);
    assert!(h.ctx.read_response(button).is_none(), "its row is gone");

    // With the keys: Right goes to the row's Uninstall, Enter asks, Escape keeps it; Left goes
    // back to the switch, where Enter turns it off.
    h.pointer_away();
    h.state.focus = Focus::Panel;
    h.state.row = 0;
    h.frame(vec![]);
    h.key(Key::ArrowRight);
    assert_eq!(h.state.mods.uninstall_column(), Some(0));
    h.key(Key::Enter);
    assert_eq!(h.state.mods.asking_uninstall(), Some(("Kept Mod", false)));
    h.key(Key::Escape);
    assert_eq!(h.state.mods.asking_uninstall(), None);
    assert!(kept.is_dir());
    h.key(Key::ArrowLeft);
    h.key(Key::Enter);
    assert!(h.state.settings.game.mods.is_empty(), "Enter on the switch turns it off");
    assert!(kept.is_dir());

    // A folder the bin cannot take stays, and is on again as it was, in its place: first.
    let stuck = mod_folder(&mut h, "Stuck Mod", false);
    crate::mods_page::set_on(&mut h.state.settings.game.mods, "Kept Mod", true);
    h.state.refresh_mods();
    h.frame(vec![]);
    press_uninstall(&mut h, "Stuck Mod");
    h.click(Id::new(("mods_uninstall_button", 0usize)));
    wait(&mut h, "the failed uninstall", |h| !h.state.mods.removing());
    assert!(stuck.is_dir());
    assert_eq!(h.state.settings.game.mods, vec!["Stuck Mod".to_string(), "Kept Mod".to_string()]);
    assert!(h.state.mods.status_text().contains("could not be uninstalled"), "{}", h.state.mods.status_text());

    // While the game runs (the launcher shows only that it runs; one started some other way
    // is looked for), it is not asked: the game reads the mods' files.
    h.state.game_running = true;
    h.state.ask_uninstall("Kept Mod");
    assert_eq!(h.state.mods.asking_uninstall(), None);
    assert!(h.state.mods.status_text().contains("Close the game"), "{}", h.state.mods.status_text());
    h.state.game_running = false;
}

#[test]
fn an_install_can_be_cancelled_and_leaves_nothing_behind() {
    let mut h = Harness::new("mods-cancel");
    h.state.mods.source = source();
    h.state.screen = Screen::Mods;
    h.state.mods.fill_for_tests(vec![listed(104, "Slow Galaxy")], vec![fake_profile(104).unwrap()]);

    // From its row in the list.
    h.state.mods.view = View::Browse;
    h.frame(vec![]);
    h.click(Id::new(("gamebanana_install", 104u64)));
    wait(&mut h, "the download under way", |h| h.state.mods.installing() && h.state.mods.foot_for_tests().starts_with("Downloading"));
    h.frame(vec![]);
    h.click(Id::new(("gamebanana_cancel", 104u64)));
    wait(&mut h, "the cancel", |h| !h.state.mods.installing());
    assert!(h.state.mods.status_text().contains("was cancelled"), "{}", h.state.mods.status_text());
    assert_eq!(h.state.mods.result_of(104), None, "no failure is shown for it");
    let dir = h.state.mods_dir();
    assert!(!dir.join("Slow Galaxy").exists());
    assert_no_jobs(&dir);
    assert!(h.state.settings.game.mods.is_empty());

    // From its page, with the keys: Right goes from Installing... to Cancel, and Enter cancels.
    h.state.open_mod_for_tests(104);
    h.frame(vec![]);
    h.click(Id::new(("gamebanana_install_page", 104u64)));
    wait(&mut h, "the second download under way", |h| h.state.mods.installing());
    h.pointer_away();
    h.state.focus = Focus::Panel;
    h.state.row = h.state.mods.install_row();
    h.frame(vec![]);
    h.key(Key::Enter);
    assert!(h.state.mods.installing(), "Enter on Installing... does nothing");
    h.key(Key::ArrowRight);
    assert!(h.state.mods.on_second_button());
    h.key(Key::Enter);
    wait(&mut h, "the second cancel", |h| !h.state.mods.installing());
    assert!(!dir.join("Slow Galaxy").exists());
    assert_no_jobs(&dir);
    // With the install over, its Cancel is gone, and the keys are back on Install.
    assert!(!h.state.mods.on_second_button());
    // A page opened anew starts with the keys on Install, not where they were left on it.
    h.click(Id::new(("gamebanana_install_page", 104u64)));
    wait(&mut h, "a third download under way", |h| h.state.mods.installing());
    h.pointer_away();
    h.state.focus = Focus::Panel;
    h.state.row = h.state.mods.install_row();
    h.frame(vec![]);
    h.key(Key::ArrowRight);
    assert!(h.state.mods.on_second_button());
    h.key(Key::Escape);
    assert_eq!(h.state.mods.view, View::Browse);
    h.state.open_mod_for_tests(104);
    assert!(!h.state.mods.on_second_button());
    h.state.cancel_for_tests();
    wait(&mut h, "the third cancel", |h| !h.state.mods.installing());

    // A click on a greyed-out Cancel (one being cancelled) does nothing: it does not open the
    // mod's page under it.
    h.state.mods.view = View::Browse;
    assert!(h.state.pretend_mods("installing:104"));
    h.state.cancel_for_tests();
    h.frame(vec![]);
    h.click(Id::new(("gamebanana_cancel", 104u64)));
    assert_eq!(h.state.mods.view, View::Browse);
    h.state.stop_pretending_for_tests();
}

#[test]
fn an_install_under_way_is_asked_about_before_the_launcher_closes() {
    let mut h = Harness::new("mods-gamebanana-close");
    assert!(h.state.may_quit() && !h.state.mods.busy());
    assert!(h.state.pretend_mods("installing:104"));
    assert!(h.state.mods.busy());
    assert!(!h.state.may_quit());
    // The question stays up for as long as the install goes on.
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.state.updates.ask_quit);
    h.click(Id::new("update_quit_keep"));
    assert!(!h.state.updates.ask_quit && !h.state.want_quit && h.state.mods.busy());
    // It ends while the question is up: there is nothing to ask about.
    assert!(!h.state.may_quit());
    h.state.stop_pretending_for_tests();
    h.frame(vec![]);
    assert!(!h.state.updates.ask_quit && h.state.may_quit());
}

#[test]
fn a_mod_installed_from_gamebanana_is_uninstalled_from_its_page_and_its_row() {
    let mut h = Harness::new("mods-gamebanana-uninstall");
    h.state.mods.source = source();
    h.state.screen = Screen::Mods;
    h.state.mods.fill_for_tests(vec![listed(101, "Cosmic Garden Galaxy")], vec![fake_profile(101).unwrap()]);
    h.state.open_mod_for_tests(101);
    h.frame(vec![]);
    let install = Id::new(("gamebanana_install_page", 101u64));
    let page_uninstall = Id::new(("gamebanana_uninstall_page", 101u64));
    assert!(h.ctx.read_response(page_uninstall).is_none(), "no Uninstall before it is installed");
    // Installed twice (Install Again keeps the first copy): Uninstall takes both.
    for round in 0..2 {
        h.click(install);
        wait(&mut h, "the install", |h| !h.state.mods.installing() && h.state.mods.result_of(101).is_some());
        h.frame(vec![]);
        assert!(h.ctx.read_response(page_uninstall).is_some(), "Uninstall once installed ({round})");
    }
    let dir = h.state.mods_dir();
    let (first, second) = (dir.join("Cosmic Garden Galaxy"), dir.join("Cosmic Garden Galaxy (2)"));
    assert!(first.is_dir() && second.is_dir());

    // With the keys: Right to Uninstall, Enter asks; Keep It keeps it.
    h.pointer_away();
    h.state.focus = Focus::Panel;
    h.state.row = h.state.mods.install_row();
    h.frame(vec![]);
    h.key(Key::ArrowRight);
    assert!(h.state.mods.on_second_button());
    h.key(Key::Enter);
    assert_eq!(h.state.mods.asking_uninstall(), Some(("Cosmic Garden Galaxy", false)));
    assert_eq!(h.state.mods.asked_folders(), vec!["Cosmic Garden Galaxy".to_string(), "Cosmic Garden Galaxy (2)".to_string()]);
    let said = texts(&mut h);
    assert!(said.iter().any(|t| t.contains("2 folders")), "{said:?}");
    h.key(Key::Escape);
    assert_eq!(h.state.mods.asking_uninstall(), None);
    assert!(first.is_dir() && second.is_dir());

    // With a click, and Uninstall in the question: both to the bin, off, and Install again.
    h.click(page_uninstall);
    h.frame(vec![]);
    h.click(Id::new(("mods_uninstall_button", 0usize)));
    wait(&mut h, "the uninstall", |h| !h.state.mods.removing());
    assert!(!first.exists() && !second.exists());
    assert!(BINNED.lock().unwrap().contains(&first) && BINNED.lock().unwrap().contains(&second));
    assert!(h.state.settings.game.mods.is_empty(), "{:?}", h.state.settings.game.mods);
    assert!(h.state.mods.status_text().contains("its folders are in the"), "{}", h.state.mods.status_text());
    assert_eq!(h.state.mods.result_of(101), None);
    h.frame(vec![]);
    assert!(h.ctx.read_response(page_uninstall).is_none());
    assert!(h.ctx.read_response(install).is_some());

    // On the list's row: installed, then Uninstall there.
    h.click(install);
    wait(&mut h, "the third install", |h| !h.state.mods.installing() && h.state.mods.result_of(101).is_some());
    h.state.mods.view = View::Browse;
    h.frame(vec![]);
    let row_uninstall = Id::new(("gamebanana_uninstall", 101u64));
    assert!(h.ctx.read_response(Id::new(("gamebanana_install", 101u64))).is_none());
    h.click(row_uninstall);
    h.frame(vec![]);
    assert_eq!(h.state.mods.asked_folders(), vec!["Cosmic Garden Galaxy".to_string()]);
    h.click(Id::new(("mods_uninstall_button", 0usize)));
    wait(&mut h, "the uninstall from the row", |h| !h.state.mods.removing());
    assert!(!first.exists());
    assert!(h.state.mods.status_text().contains("its folder is in the"), "{}", h.state.mods.status_text());
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new(("gamebanana_install", 101u64))).is_some());
}

/// The Mods screen's views at `size`, for the sweep of every text: the mods folder, GameBanana's
/// list and a mod's page, with the made-up GameBanana's mods.
pub(super) fn sweep(h: &mut Harness, size: (f32, f32)) -> Vec<Short> {
    let mut found = Vec::new();
    h.state.mods.source = source();
    h.state.mods.fill_for_tests(vec![listed(101, "Cosmic Garden Galaxy"), listed(102, "Starlight Remix")], vec![fake_profile(101).unwrap(), fake_profile(102).unwrap()]);
    h.state.screen = Screen::Mods;
    h.state.mods.view = View::Installed;
    let folder = mod_folder(h, "Cosmic Garden Galaxy", true);
    h.state.refresh_mods();
    found.extend(watched(h, size, "Mods: Installed"));
    h.state.open_loadouts();
    found.extend(watched(h, size, "Mods: no loadouts"));
    crate::loadouts::save_as_new(&mut h.state.settings.launcher.loadouts, &["Cosmic Garden Galaxy".to_string(), "Not Installed".to_string()]).unwrap();
    crate::loadouts::save_as_new(&mut h.state.settings.launcher.loadouts, &[]).unwrap();
    found.extend(watched(h, size, "Mods: Loadouts"));
    h.state.mods.view = View::Installed;
    found.extend(watched(h, size, "Mods: Installed, with a loadout in use"));
    h.state.settings.launcher.loadouts.clear();
    h.state.mods.view = View::Installed;
    h.state.ask_uninstall("Cosmic Garden Galaxy");
    found.extend(watched(h, size, "Mods: the question about uninstalling one"));
    h.state.mods.close_question_for_tests();
    let _ = std::fs::remove_dir_all(folder);
    crate::mods_page::set_on(&mut h.state.settings.game.mods, "Cosmic Garden Galaxy", false);
    h.state.refresh_mods();
    h.state.mods.view = View::Browse;
    found.extend(watched(h, size, "Mods: GameBanana"));
    h.state.mods.search_for_tests("re");
    found.extend(watched(h, size, "Mods: GameBanana, searched"));
    h.state.mods.search_for_tests("");
    h.state.open_mod_for_tests(102);
    found.extend(watched(h, size, "Mods: a mod's page"));
    // One installed from GameBanana (Uninstall beside it), and one being installed (Cancel).
    let folder = mod_folder(h, "Cosmic Garden Galaxy", false);
    std::fs::write(folder.join(".gamebanana"), "mod = 101\nfile = 901\n").unwrap();
    h.state.refresh_mods();
    assert!(h.state.pretend_mods("installing:102"));
    h.state.mods.view = View::Browse;
    found.extend(watched(h, size, "Mods: GameBanana, one installed and one installing"));
    h.state.open_mod_for_tests(101);
    found.extend(watched(h, size, "Mods: an installed mod's page"));
    h.state.open_mod_for_tests(102);
    found.extend(watched(h, size, "Mods: a mod's page while it installs"));
    h.state.stop_pretending_for_tests();
    h.state.ask_uninstall_of_for_tests("Cosmic Garden Galaxy", &["Cosmic Garden Galaxy", "Cosmic Garden Galaxy (2)"]);
    found.extend(watched(h, size, "Mods: the question about uninstalling one of two folders"));
    h.state.mods.close_question_for_tests();
    let _ = std::fs::remove_dir_all(folder);
    crate::mods_page::set_on(&mut h.state.settings.game.mods, "Cosmic Garden Galaxy", false);
    h.state.refresh_mods();
    h.state.mods.view = View::Installed;
    h.state.focus = Focus::Menu;
    h.state.screen = Screen::Home;
    found
}
