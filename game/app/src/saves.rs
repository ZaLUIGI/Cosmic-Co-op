//! The save that is played: one of the player's own, picked in the title's menu. The game loads
//! it again at its title, and its file select, out of sight, starts file 1 by itself. With the
//! classic file select the game keeps the three files of its own file select in a folder of its own.
//! A player who joins a host plays on a copy of the host's save in the system's temp folder instead,
//! which goes when the game ends.

use sb4_code::at;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use sb4_formats::archive::Archive;
use sb4_formats::bcsv::Table;
use sb4_render::title;
use sb4_runtime::Cpu;
use sb4_saves::format::{GreenStars, galaxy_hash};
use sb4_saves::{Saves, format};

use crate::coop::guest::{self, Welcome};

unsafe extern "Rust" {
    /// `GameSequenceFunction::requestChangeStageMarioFaceShip(0, scenario)`.
    safe fn fn_804d63f0(c: &mut Cpu);
    safe fn orig_fn_804d62c0(c: &mut Cpu);
    /// `GameSequence::setInGame()`, `GameSequenceFunction::resetPlayResultHolders()` and
    /// `GameSequenceFunction::requestChangeStageMarioFaceShip(0, scenario)`.
    safe fn fn_804b3100(c: &mut Cpu);
    safe fn fn_804d7ba0(c: &mut Cpu);
    safe fn orig_fn_8024f5b0(c: &mut Cpu);
    safe fn orig_fn_80252180(c: &mut Cpu);
    safe fn orig_fn_804d5d70(c: &mut Cpu);
    safe fn orig_fn_804517f0(c: &mut Cpu);
    /// `GameSequenceFunction::getSaveDataHandleSequence()` and `isActiveSaveDataHandleSequence()`.
    safe fn fn_804d5a20(c: &mut Cpu);
    safe fn fn_804d6070(c: &mut Cpu);
    /// `LiveActor::setNerve(this, nerve)` and `isNerve(this, nerve)`.
    safe fn fn_80237980(c: &mut Cpu);
    safe fn fn_80237990(c: &mut Cpu);
    /// `FileSelector::restoreUserFile()`, `invalidateSelectAll()` and `storeSetMiiIdUserFile(file, icon)`.
    safe fn fn_80250180(c: &mut Cpu);
    safe fn fn_80250060(c: &mut Cpu);
    safe fn fn_80250fc0(c: &mut Cpu);
    /// `UserFile::isCreated()`.
    safe fn fn_804df070(c: &mut Cpu);
}

/// The states of the game's `FileSelector`.
const NERVE_FILE_SELECT_START: u32 = at(0x807d_3574);
const NERVE_FILE_SELECT: u32 = at(0x807d_3578);
const NERVE_DEMO_START_WAIT: u32 = at(0x807d_3590);
const NERVE_CREATE: u32 = at(0x807d_35a0);
const NERVE_ICON_SELECT_START: u32 = at(0x807d_35a8);

/// In the `FileSelector`: its planets (a group: how many, and where they are), the chosen one, and
/// the files. In a planet: the number of its file.
const PLANETS: u32 = 0x98;
const GROUP_COUNT: u32 = 0x18;
const GROUP_ITEMS: u32 = 0x1c;
const CHOSEN: u32 = 0xb0;
const USER_FILES: u32 = 0xc4;
const PLANET_FILE: u32 = 0x144;

/// In the game's save sequence its save handler, and there the save as the game has it.
const SAVE_HANDLER: u32 = 0x18;
const SAVE_BUFFER: u32 = 0x18;

const FILE: u32 = 1;

/// From `r13`, where the game's sequence is reached: three loads, as `GameSequenceFunction` does.
const SEQUENCE_ROOT: u32 = (-25980i32) as u32;
const SEQUENCE_HOLDER: u32 = 12;

/// The Starship's plain visit, as the game falls back to after a stage.
const PLAIN_VISIT: u32 = u32::MAX;
const GAME_DATA: &str = "GameData.bin";
/// What the folder of a joined player's copy of the host's save is called, then the process number.
const GUEST_FOLDER: &str = "cosmic-coop-guest-save-";
/// Copies that a game which did not end properly left behind go after this long.
const LEFT_BEHIND_AFTER: Duration = Duration::from_secs(24 * 3600);

/// The folder the classic file select keeps its three files in, beside the saves'.
const CLASSIC_FOLDER: &str = "classic";
/// The folder of a Power Star's scenario list in the game's files.
const STAGES: &str = "StageData";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The player has not picked a save, or plays it already.
    Idle,
    Picked,
    /// The game loads the save, for so many frames now.
    Loading(u32),
    /// The file select comes up, and has been there for so many frames.
    FileSelect(u32),
    Creating,
    /// The new file's icon is being saved, for so many frames now.
    StoringIcon(u32),
    Starting,
}

struct Play {
    step: Step,
    since: Option<Instant>,
}

static SAVES: OnceLock<(Saves, PathBuf)> = OnceLock::new();
/// The folder the game keeps its save in, when it is the player's own.
static KEPT: Mutex<Option<PathBuf>> = Mutex::new(None);
/// When the game's save, as the host sends it to those who join, was last written.
static SAVE_SEEN: Mutex<Option<SystemTime>> = Mutex::new(None);
/// The game plays on a copy of the host's save.
static GUEST: AtomicBool = AtomicBool::new(false);
/// The game plays on the three files of its own file select, which Play Solo goes to.
static CLASSIC: AtomicBool = AtomicBool::new(false);
/// The save about to be played has a new game that starts on Starship Mario.
static START_ON_SHIP: AtomicBool = AtomicBool::new(false);
static PLAY: Mutex<Play> = Mutex::new(Play { step: Step::Idle, since: None });
/// A save with no game in it, as the game makes it before it loads its own.
static BLANK: OnceLock<Vec<u8>> = OnceLock::new();

/// Opens the player's saves in the storage `nand`, with their backups in `backups`, and has the
/// game start on the one played last, or (`classic`) on the files of its own file select.
pub fn open(nand: &Path, backups: &Path, classic: bool) -> std::io::Result<()> {
    let earlier = nand.join(sb4_hw::SAVE_FOLDER.trim_start_matches('/'));
    let saves = Saves::open(nand.join("profiles"), &earlier)?;
    let (saves, backups) = SAVES.get_or_init(|| (saves, backups.to_path_buf()));
    CLASSIC.store(classic, Ordering::Relaxed);
    if classic {
        return keep_classic_files(nand, &earlier, backups);
    }
    match saves.last() {
        Some(last) => keep(saves.folder(&last.id), backups.join(&last.id)),
        None => Ok(()),
    }
}

/// Has the game keep its save in `folder`.
fn keep(folder: PathBuf, backups: PathBuf) -> std::io::Result<()> {
    sb4_hw::keep_saves_in(folder.clone(), backups)?;
    *KEPT.lock().unwrap() = Some(folder);
    Ok(())
}

/// The three files, starting from the ones the game had before the saves' list.
fn keep_classic_files(nand: &Path, earlier: &Path, backups: &Path) -> std::io::Result<()> {
    let folder = nand.join(CLASSIC_FOLDER);
    let (from, to) = (earlier.join("GameData.bin"), folder.join("GameData.bin"));
    if from.is_file() && !to.exists() {
        std::fs::create_dir_all(&folder)?;
        std::fs::copy(from, to)?;
    }
    keep(folder, backups.join(CLASSIC_FOLDER))
}

pub fn all() -> Option<&'static Saves> {
    SAVES.get().map(|(saves, _)| saves)
}

/// Reads in the background which stars of the disc's galaxies are Green Stars, for the saves' lists.
pub fn count_green_stars(disc: &Path) {
    let stages = disc.join("files").join(STAGES);
    std::thread::spawn(move || {
        if let Some(saves) = all() {
            saves.set_green(green_stars(&stages));
        }
    });
}

fn green_stars(stages: &Path) -> GreenStars {
    let galaxies = std::fs::read_dir(stages).into_iter().flatten().flatten().filter_map(|stage| {
        let name = stage.file_name().into_string().ok()?;
        let scenarios = std::fs::read(stage.path().join(format!("{name}Scenario.arc"))).ok()?;
        Some((galaxy_hash(&name), green_scenarios(scenarios)?))
    });
    GreenStars::new(galaxies)
}

/// A mask with the bit of every scenario (the first is bit 0) of a galaxy whose star is green.
fn green_scenarios(archive: Vec<u8>) -> Option<u32> {
    let archive = Archive::open(archive)?;
    let table = Table::decode(archive.bytes(archive.find_suffix("ScenarioData.bcsv")?))?;
    let green = (0..table.len()).filter(|&row| table.text(row, "PowerStarType") == Some("Green")).filter_map(|row| table.int(row, "ScenarioNo"));
    Some(green.filter(|number| (1..=32).contains(number)).fold(0, |mask, number| mask | 1 << (number - 1)))
}

/// Goes into the game on the save `id`, from the title.
pub fn play(id: &str) -> Result<(), String> {
    if CLASSIC.load(Ordering::Relaxed) {
        // The game's own files are not in its place any more while it holds the host's.
        if GUEST.load(Ordering::Relaxed) {
            return Err("Restart the game to play your own files.".into());
        }
        title::start_game();
        return Ok(());
    }
    let (saves, backups) = SAVES.get().ok_or("The saves cannot be read.")?;
    let profile = saves.get(id).ok_or("This save is gone.")?;
    let folder = saves.folder(id);
    let file = folder.join("GameData.bin");
    // Without a file the game would go on with the save it has.
    let blank = BLANK.get().filter(|_| !file.exists());
    let ready = blank
        .map_or(Ok(()), |blank| std::fs::write(&file, blank))
        .and_then(|()| keep(folder, backups.join(id)))
        .and_then(|()| saves.set_last(id));
    ready.map_err(|e| format!("This save cannot be opened: {e}"))?;
    eprintln!("[saves] playing {id}");
    GUEST.store(false, Ordering::Relaxed);
    START_ON_SHIP.store(profile.skip_prologue, Ordering::Relaxed);
    *PLAY.lock().unwrap() = Play { step: Step::Picked, since: Some(Instant::now()) };
    crate::coop::host_save_changed();
    title::cover(profile.name);
    Ok(())
}

/// The game plays on the copy of the host's save.
pub fn on_host_copy() -> bool {
    GUEST.load(Ordering::Relaxed)
}

/// The save the game plays on, if it is there and whole.
pub fn current_save() -> Option<Vec<u8>> {
    read_save(false)
}

/// The save, if the game wrote it since it was last read here.
pub fn newer_save() -> Option<Vec<u8>> {
    read_save(true)
}

fn read_save(only_if_written: bool) -> Option<Vec<u8>> {
    let path = KEPT.lock().unwrap().as_ref()?.join(GAME_DATA);
    let written = std::fs::metadata(&path).and_then(|file| file.modified()).ok()?;
    let mut seen = SAVE_SEEN.lock().unwrap();
    if only_if_written && *seen == Some(written) {
        return None;
    }
    // A save being written is not whole yet: it is read again the next time.
    let save = std::fs::read(path).ok().filter(|save| format::why_not_a_save(save).is_none())?;
    *seen = Some(written);
    Some(save)
}

/// The game starts on the host's save, in a copy that nothing of the player's own is ever near.
fn play_guest(save: Option<Vec<u8>>, host: &str) -> Result<(), String> {
    let save = match save {
        Some(save) => furthest_file_first(save),
        None => BLANK.get().cloned().ok_or("The host's save is not ready yet. Try again in a moment.")?,
    };
    remove_left_behind();
    let folder = guest_folder();
    let (saves, backups) = (folder.join("save"), folder.join("backups"));
    let ready = std::fs::create_dir_all(&saves)
        .and_then(|()| std::fs::write(saves.join(GAME_DATA), save))
        .and_then(|()| sb4_hw::keep_saves_in(saves, backups));
    ready.map_err(|e| format!("The host's save cannot be opened: {e}"))?;
    eprintln!("[saves] playing {host}'s save, copied to {}", folder.display());
    GUEST.store(true, Ordering::Relaxed);
    START_ON_SHIP.store(false, Ordering::Relaxed);
    *PLAY.lock().unwrap() = Play { step: Step::Picked, since: Some(Instant::now()) };
    title::cover(host.into());
    Ok(())
}

/// The save with the file that has the most stars as file 1, which is the one the game starts.
fn furthest_file_first(save: Vec<u8>) -> Vec<u8> {
    let Some(files) = format::files(&save) else { return save };
    let mut furthest: Option<(usize, u32)> = None;
    for (n, file) in files.iter().enumerate() {
        if let Some(file) = file
            && furthest.is_none_or(|(_, stars)| file.stars > stars)
        {
            furthest = Some((n, file.stars));
        }
    }
    match furthest {
        Some((n, _)) if n > 0 => format::only_file(&save, n).unwrap_or(save),
        _ => save,
    }
}

fn guest_folder() -> PathBuf {
    std::env::temp_dir().join(format!("{GUEST_FOLDER}{}", std::process::id()))
}

fn remove_left_behind() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|file| file.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > LEFT_BEHIND_AFTER));
        if old && entry.file_name().to_string_lossy().starts_with(GUEST_FOLDER) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Takes the copy of the host's save away, once the game has written all it has to.
pub fn drop_guest_save() {
    let _ = std::fs::remove_dir_all(guest_folder());
}

/// Where the game's sequence is: the three loads `GameSequenceFunction` makes to reach it.
fn game_sequence(c: &Cpu) -> u32 {
    let holder = c.mem.r32(c.r[13].wrapping_add(SEQUENCE_ROOT));
    c.mem.r32(c.mem.r32(holder + SEQUENCE_HOLDER))
}

fn call(c: &mut Cpu, f: fn(&mut Cpu), arguments: [u32; 3]) -> u32 {
    c.r[3..6].copy_from_slice(&arguments);
    f(c);
    c.r[3]
}

fn saving(c: &mut Cpu) -> bool {
    call(c, fn_804d6070, [0; 3]) & 0xff != 0
}

/// One frame of the title while it waits.
pub fn at_title(c: &mut Cpu) {
    if let Some(welcome) = guest::take_welcome() {
        join_host(welcome);
    }
    let mut play = PLAY.lock().unwrap();
    play.step = match play.step {
        Step::Picked => {
            orig_fn_804d5d70(c);
            Step::Loading(0)
        }
        Step::Loading(frames) if frames > 1 && !saving(c) => {
            title::save_open();
            title::start_game();
            Step::FileSelect(0)
        }
        Step::Loading(frames) => Step::Loading(frames + 1),
        step => step,
    };
}

/// The host's welcome has come: the game goes on its save, if it is not at a game of its own already.
fn join_host(welcome: Welcome) {
    if PLAY.lock().unwrap().step != Step::Idle {
        eprintln!("[saves] the host's save came when a game was starting already: not used");
        return;
    }
    if let Err(why) = play_guest(welcome.save, &crate::coop::host_name()) {
        crate::coop::end(why);
    }
}

/// The game loads its save.
#[unsafe(no_mangle)]
pub fn hle_save_load(c: &mut Cpu) {
    if BLANK.get().is_none() {
        let sequence = call(c, fn_804d5a20, [0; 3]);
        let buffer = c.mem.r32(c.mem.r32(sequence + SAVE_HANDLER) + SAVE_BUFFER);
        let mut blank = c.mem.read_bytes(buffer, format::SAVE_SIZE as u32);
        format::seal(&mut blank);
        if format::files(&blank) == Some([None; format::FILE_COUNT]) {
            let _ = BLANK.set(blank);
        } else {
            eprintln!("[saves] the game's own empty save is not as expected");
        }
    }
    orig_fn_804d5d70(c);
}

/// Where the game goes once its file is chosen: a new game that skips the prologue goes to
/// Starship Mario instead.
#[unsafe(no_mangle)]
pub fn hle_stage_after_file_select(c: &mut Cpu) {
    if !START_ON_SHIP.swap(false, Ordering::Relaxed) {
        return orig_fn_804d62c0(c);
    }
    let link = c.lr;
    c.r[3] = game_sequence(c);
    fn_804b3100(c);
    fn_804d7ba0(c);
    c.r[3] = 0;
    c.r[4] = PLAIN_VISIT;
    fn_804d63f0(c);
    c.lr = link;
}

#[unsafe(no_mangle)]
pub fn hle_file_selector(c: &mut Cpu) {
    let (selector, link, stack) = (c.r[3], c.lr, c.r[1]);
    let mut play = PLAY.lock().unwrap();
    if !matches!(play.step, Step::Idle | Step::Picked | Step::Loading(_) | Step::Starting) {
        // The icon is put on the stack.
        c.r[1] -= 32;
        play.step = pick_file(c, selector, play.step);
        if play.step == Step::Idle {
            title::uncover();
        }
    }
    drop(play);
    (c.r[3], c.lr, c.r[1]) = (selector, link, stack);
    orig_fn_8024f5b0(c);
}

/// Has the file select do by itself what its buttons would.
fn pick_file(c: &mut Cpu, selector: u32, step: Step) -> Step {
    let is = |c: &mut Cpu, nerve| call(c, fn_80237990, [selector, nerve, 0]) & 0xff != 0;
    match step {
        Step::FileSelect(frames) if is(c, NERVE_FILE_SELECT) => {
            if frames == 0 {
                return Step::FileSelect(1);
            }
            if guest::waits_for_host(frames) {
                return Step::FileSelect(frames + 1);
            }
            // Its copies of the files are from before the save was loaded again.
            call(c, fn_80250180, [selector, 0, 0]);
            let Some(planet) = planet_of(c, selector, FILE) else {
                eprintln!("[saves] the file select has no planet for file {FILE}");
                return Step::Idle;
            };
            c.mem.w32(selector + CHOSEN, planet);
            let file = c.mem.r32(selector + USER_FILES);
            let created = call(c, fn_804df070, [file, 0, 0]) & 0xff != 0;
            call(c, fn_80250060, [selector, 0, 0]);
            let (nerve, next) = if created { (NERVE_DEMO_START_WAIT, Step::Starting) } else { (NERVE_CREATE, Step::Creating) };
            call(c, fn_80237980, [selector, nerve, 0]);
            next
        }
        Step::Creating if is(c, NERVE_ICON_SELECT_START) => {
            // Mario, as the icon select would store him.
            let icon = c.r[1] + 16;
            c.mem.w32(icon, 0);
            call(c, fn_80250fc0, [selector, FILE, icon]);
            Step::StoringIcon(0)
        }
        Step::Creating if is(c, NERVE_FILE_SELECT) || is(c, NERVE_FILE_SELECT_START) => {
            eprintln!("[saves] the game could not make its file");
            Step::Idle
        }
        Step::StoringIcon(frames) if frames > 0 && !saving(c) => {
            call(c, fn_80237980, [selector, NERVE_DEMO_START_WAIT, 0]);
            Step::Starting
        }
        Step::StoringIcon(frames) => Step::StoringIcon(frames + 1),
        step => step,
    }
}

fn planet_of(c: &Cpu, selector: u32, file: u32) -> Option<u32> {
    let group = c.mem.r32(selector + PLANETS);
    let planets = c.mem.r32(group + GROUP_ITEMS);
    let mut planets = (0..c.mem.r32(group + GROUP_COUNT).min(8)).map(|i| c.mem.r32(planets + 4 * i));
    planets.find(|&planet| planet != 0 && c.mem.r32(planet + PLANET_FILE) == file)
}

/// The choice of an icon is not shown while ours is stored.
#[unsafe(no_mangle)]
pub fn hle_icon_select(c: &mut Cpu) {
    let ours = matches!(PLAY.lock().unwrap().step, Step::StoringIcon(_));
    if !ours {
        orig_fn_80252180(c);
    }
}

/// A stage starts: the game is there to be seen.
#[unsafe(no_mangle)]
pub fn hle_stage_start(c: &mut Cpu) {
    let mut play = PLAY.lock().unwrap();
    if play.step == Step::Starting {
        play.step = Step::Idle;
        title::uncover();
        eprintln!("[saves] in the game after {:.1} s", play.since.map_or(0.0, |since| since.elapsed().as_secs_f32()));
    }
    drop(play);
    orig_fn_804517f0(c);
}
