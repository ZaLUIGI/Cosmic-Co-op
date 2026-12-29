//! The Mods screen: the mods in the mods folder, each turned on or off for the game's next
//! start (`[game] mods`), and GameBanana's list of the game's mods: each with its picture, who
//! made it, its kind, likes, views and when it was last updated, and an Install button; and a
//! mod's own page, with its pictures, words, files and credits. Install downloads the mod's
//! file ([`crate::gamebanana`]: only one GameBanana's scan calls clean, checked by its MD5),
//! unpacks it (zip, 7z or rar: [`crate::mod_install`]), puts it in the mods folder and turns it
//! on. The game reads the mods turned on as Riivolution does (`sb4_hw::riivolution`).
//!
//! Everything slow (the list, a mod's page, its pictures, a download) runs on a thread and talks
//! to the window through a channel, as reading the game's files does.

use crate::gamebanana::{self, Details, File, Listed};
use crate::loadouts;
use crate::loadouts_page::LoadoutsView;
use crate::mod_install;
use crate::state::{Focus, Screen, State};
use crate::ui::text_field::{text_field, type_into};
use crate::ui::theme::{CutKind, Face};
use crate::ui::widgets::{self, Kind, MenuItem, SMALL, TEXT};
use crate::ui::{Cx, NavInput, Sfx, color};
use egui::{self, Align2, Color32, Id, Rect, Rounding, Sense, Stroke, TextureHandle, TextureOptions, Ui, pos2, vec2};
use sb4_look::gamefiles::Check;
use sb4_look::settings::Layout;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    /// The mods in the mods folder.
    #[default]
    Installed,
    /// The loadouts: sets of mods saved by name (`loadouts_page.rs`).
    Loadouts,
    /// GameBanana's list.
    Browse,
    /// One mod's page.
    Mod,
}

/// GameBanana's answer for a page of a list: the game's mods, or what a search found.
type ListAnswer = Result<gamebanana::Page, String>;

/// Downloads a mod's file into a folder, saying how many bytes are in as they come.
/// Downloads a mod's file into a folder, telling the bytes had so far to a callback that says
/// whether to go on (no: the install was cancelled).
type Download = fn(&File, &Path, &dyn Fn(u64) -> bool) -> Result<PathBuf, String>;

/// The pages of the list asked for by themselves, one after another, once the first is in: all
/// of the game's mods (a few dozen) are in one list to scroll. Past them, More asks for more.
const PAGES_BY_THEMSELVES: u32 = 10;

/// How long after the last letter typed GameBanana is asked, in seconds: not at every letter.
const SEARCH_AFTER: f64 = 0.6;

/// The search box at the top of GameBanana's list.
pub(crate) const SEARCH_ID: &str = "gamebanana_search";

/// A list of GameBanana's as it comes in, a page at a time: the game's mods, or what a search
/// for `query` found.
#[derive(Default)]
struct Feed {
    /// What was searched for; empty for the game's own list.
    query: String,
    listed: Vec<Listed>,
    /// How many GameBanana says the list has.
    total: u64,
    /// The last page in; 0 before the first.
    page: u32,
    /// Whether the last page is in.
    complete: bool,
    /// The page asked for, and its answer to come.
    job: Option<(u32, Receiver<ListAnswer>)>,
    /// Why a page could not be had.
    error: Option<String>,
}

impl Feed {
    fn search(query: &str) -> Feed {
        Feed { query: query.to_string(), ..Feed::default() }
    }

    /// Asks GameBanana for page `page` (1: the list anew), on a thread.
    fn ask(&mut self, source: Source, page: u32) {
        let (tx, rx) = channel();
        let query = self.query.clone();
        std::thread::spawn(move || {
            let answer = if query.is_empty() { (source.list)(page) } else { (source.search)(&query, page) };
            let _ = tx.send(answer);
        });
        self.error = None;
        self.job = Some((page, rx));
    }

    /// Takes in the page asked for, if it has come, and asks for the next by itself while
    /// there are more (up to [`PAGES_BY_THEMSELVES`]).
    fn take(&mut self, source: Source) {
        let Some((page, job)) = &self.job else { return };
        let page = *page;
        match job.try_recv() {
            Ok(Ok(answer)) => {
                let empty = answer.listed.is_empty();
                // A next page adds to the list (less what it has already: the list may have
                // moved between pages); the first is the list.
                if page > 1 {
                    let have: Vec<u64> = self.listed.iter().map(|l| l.id).collect();
                    self.listed.extend(answer.listed.into_iter().filter(|l| !have.contains(&l.id)));
                } else {
                    self.listed = answer.listed;
                }
                self.page = page;
                self.total = answer.total;
                self.complete = answer.complete || empty || (answer.total > 0 && self.listed.len() as u64 >= answer.total);
                self.error = None;
                self.job = None;
                if !self.complete && page < PAGES_BY_THEMSELVES {
                    self.ask(source, page + 1);
                }
            }
            Ok(Err(e)) => {
                self.error = Some(e);
                self.job = None;
            }
            Err(TryRecvError::Disconnected) => {
                self.error = Some("the answer stopped coming".into());
                self.job = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Whether GameBanana has more of it than is in.
    fn more(&self) -> bool {
        self.page > 0 && !self.complete
    }
}

/// `text` as it is searched for: its words, one space apart.
fn query_of(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether mod `one`'s name has every one of `words` (lower case) in it.
fn has_words(one: &Listed, words: &[String]) -> bool {
    let name = one.name.to_lowercase();
    words.iter().all(|w| name.contains(w.as_str()))
}

/// Where the screen gets GameBanana's answers and opens its pages: GameBanana and the system's
/// browser, or the tests' own.
#[derive(Clone, Copy)]
pub(crate) struct Source {
    pub list: fn(u32) -> ListAnswer,
    pub search: fn(&str, u32) -> ListAnswer,
    pub profile: fn(u64) -> Result<Details, String>,
    pub picture: fn(&str) -> Result<Vec<u8>, String>,
    pub download: Download,
    pub open_link: fn(&str) -> std::io::Result<()>,
    /// Moves an uninstalled mod's folder to the system's bin.
    pub bin: fn(&Path) -> std::io::Result<()>,
}

impl Default for Source {
    fn default() -> Self {
        Source { list: gamebanana::list, search: gamebanana::search, profile: gamebanana::profile, picture: gamebanana::picture, download: gamebanana::download, open_link, bin: crate::trash::to_bin }
    }
}

/// Opens `url` in the system's browser.
#[cfg(target_os = "android")]
fn open_link(url: &str) -> std::io::Result<()> {
    sb4_sdl::open_url(url).map_err(std::io::Error::other)
}

/// Opens `url` in the system's browser.
#[cfg(not(target_os = "android"))]
fn open_link(url: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program).arg(url).spawn().map(|_| ())
}

/// What an install says as it goes.
enum Progress {
    Bytes(u64, u64),
    Unpacking,
    Done(Result<Vec<String>, String>),
}

/// The id of a mod installed from a file of the player's own: GameBanana's start at 1.
const FROM_A_FILE: u64 = 0;

/// An install under way.
struct Installing {
    /// The mod's GameBanana id and name.
    id: u64,
    name: String,
    rx: Receiver<Progress>,
    done: u64,
    size: u64,
    unpacking: bool,
    /// Set to cancel it: the thread stops at the next chance, leaving nothing behind.
    stop: Arc<AtomicBool>,
}

impl Installing {
    /// Whether it is being cancelled.
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// How far it is, in a few words.
    fn said(&self) -> String {
        if self.stopping() {
            "Cancelling...".into()
        } else if self.unpacking {
            "Unpacking...".into()
        } else if self.size > 0 {
            format!("Downloading: {} of {}", megabytes(self.done, self.size), size_text(self.size))
        } else if self.done > 0 {
            format!("Downloading: {}", size_text(self.done))
        } else {
            "Asking GameBanana...".into()
        }
    }
}

/// A mod's page open, and where to go back to.
struct Open {
    listed: Listed,
    /// The picture shown large.
    picture: usize,
    /// The list's row the keys were on.
    back_row: usize,
}

/// A picture asked for, and what came of it.
enum Shown {
    Asked,
    Ready(TextureHandle),
    /// (When, and how many times by now: it is asked for again once it is wanted some seconds
    /// on, three times at the most. A network gone for a second left its pictures at "No
    /// picture" until the launcher was started anew; one that is not there at all is not asked
    /// for without end.)
    Failed(std::time::Instant, u8),
}

/// GameBanana's pictures, fetched on a few threads and kept as textures.
#[derive(Default)]
struct Pictures {
    shown: HashMap<String, Shown>,
    /// How many times each picture that is being asked for has been asked for.
    tried: HashMap<String, u8>,
    ask: Option<Sender<String>>,
    done: Option<Receiver<(String, Result<egui::ColorImage, String>)>>,
}

impl Pictures {
    /// Lets the pictures go but those `keep` names (each is up to four megabytes on the graphics
    /// card, beside the game's own); one wanted again is asked for again.
    fn forget(&mut self, keep: impl Fn(&str) -> bool) {
        self.shown.retain(|url, shown| !matches!(shown, Shown::Ready(_)) || keep(url));
    }

    const THREADS: usize = 4;
    /// The longest side a picture is kept at.
    const MOST: u32 = 1280;
    /// How long after it could not be had a picture is asked for again, if still wanted, and how
    /// many times it is asked for in all.
    const AGAIN: std::time::Duration = std::time::Duration::from_secs(10);
    const TRIES: u8 = 3;

    /// The picture at `url`, once it is in; asked for the first time it is wanted.
    fn get(&mut self, url: &str, source: Source) -> Option<&TextureHandle> {
        let tried = match self.shown.get(url) {
            Some(Shown::Failed(at, tried)) if *tried < Self::TRIES && at.elapsed() >= Self::AGAIN => Some(*tried),
            _ => None,
        };
        if !self.shown.contains_key(url) || tried.is_some() {
            self.tried.insert(url.to_string(), tried.unwrap_or(0) + 1);
            self.start(source);
            if let Some(ask) = &self.ask {
                let _ = ask.send(url.to_string());
            }
            self.shown.insert(url.to_string(), Shown::Asked);
        }
        match self.shown.get(url) {
            Some(Shown::Ready(texture)) => Some(texture),
            _ => None,
        }
    }

    /// Whether the picture at `url` could not be had.
    fn failed(&self, url: &str) -> bool {
        matches!(self.shown.get(url), Some(Shown::Failed(..)))
    }

    fn start(&mut self, source: Source) {
        if self.ask.is_some() {
            return;
        }
        let (ask, asked) = channel::<String>();
        let (tell, done) = channel();
        let asked = Arc::new(Mutex::new(asked));
        for _ in 0..Self::THREADS {
            let (asked, tell) = (asked.clone(), tell.clone());
            std::thread::spawn(move || {
                // Until the screen is gone.
                while let Ok(url) = asked.lock().map_err(drop).and_then(|asked| asked.recv().map_err(drop)) {
                    let picture = (source.picture)(&url).and_then(|bytes| decode_picture(&bytes));
                    if tell.send((url, picture)).is_err() {
                        break;
                    }
                }
            });
        }
        self.ask = Some(ask);
        self.done = Some(done);
    }

    /// Takes in the pictures fetched since the last frame, as textures.
    fn take(&mut self, ctx: &egui::Context) {
        let Some(done) = &self.done else { return };
        while let Ok((url, picture)) = done.try_recv() {
            let shown = match picture {
                Ok(image) => Shown::Ready(ctx.load_texture(format!("gamebanana {url}"), image, TextureOptions::LINEAR)),
                Err(e) => {
                    eprintln!("[mods] {url}: {e}");
                    Shown::Failed(std::time::Instant::now(), self.tried.get(&url).copied().unwrap_or(1))
                }
            };
            self.shown.insert(url, shown);
        }
    }
}

/// A picture's pixels, no larger than [`Pictures::MOST`] across.
fn decode_picture(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let picture = reader.decode().map_err(|e| e.to_string())?;
    let picture = if picture.width().max(picture.height()) > Pictures::MOST { picture.thumbnail(Pictures::MOST, Pictures::MOST) } else { picture };
    let rgba = picture.to_rgba8();
    Ok(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

/// An uninstall asked about.
struct Ask {
    /// What the question calls it: its folder's name, or its name on GameBanana.
    name: String,
    /// Its folders in the mods folder.
    folders: Vec<String>,
    /// Its GameBanana id, when it is uninstalled from GameBanana's pages.
    id: Option<u64>,
    /// Whether one of its folders keeps a save of its own.
    keeps_save: bool,
}

/// Mod folders being moved to the bin.
struct Removing {
    name: String,
    id: Option<u64>,
    /// Each folder, and its place among the mods turned on (if it was).
    folders: Vec<(String, Option<usize>)>,
    /// What came of each.
    rx: Receiver<Vec<std::io::Result<()>>>,
}

/// The Mods screen's own state.
#[derive(Default)]
pub struct ModsPage {
    pub view: View,
    /// The folders in the mods folder, read when the screen opens and after an install.
    pub(crate) installed: Vec<String>,
    /// The GameBanana mods the mods folder has (by the note each folder installed from there
    /// keeps, [`MARKER`]), and the file of each.
    from_gamebanana: HashMap<u64, u64>,
    /// The mod folders installed from GameBanana: each folder, its mod and its file.
    marked: Vec<(String, u64, u64)>,
    /// The older copies of a mod its last install turned off.
    turned_off: HashMap<u64, Vec<String>>,
    /// GameBanana's list of the game's mods.
    list: Feed,
    /// What the last search found.
    found: Option<Feed>,
    /// What is in the search box.
    search: String,
    /// Whether the search box is being typed into.
    typing: bool,
    /// When the search box was last typed into, while GameBanana is still to be asked.
    search_edited: Option<f64>,
    open: Option<Open>,
    /// The mods' pages read, and those asked for.
    profiles: HashMap<u64, Result<Details, String>>,
    profile_jobs: HashMap<u64, Receiver<Result<Details, String>>>,
    installing: Option<Installing>,
    /// What came of each mod's last install: the folders made, or why none was.
    results: HashMap<u64, Result<Vec<String>, String>>,
    pictures: Pictures,
    /// What the panel's foot says: the last thing done.
    pub(crate) status: String,
    /// Where the rows the panel drew last frame began and ended, for the fades at its edges.
    pub(crate) extent: Option<(f32, f32)>,
    /// When the screen was entered last that the mods folder was read for (`State::screen_changed`).
    read_for: Option<f64>,
    /// The installed list's row whose Uninstall button the keys are on (not its switch).
    uninstall_column: Option<usize>,
    /// A mod page's Install row, when the keys are on its second button (Cancel or Uninstall).
    page_column: Option<usize>,
    /// The row of a mod's page that has Install on it.
    install_row: usize,
    /// The mod whose Uninstall was pressed (its name, folders and GameBanana id), to be asked
    /// about from the next frame: the press (Enter) must not also answer the question.
    ask_next: Option<(String, Vec<String>, Option<u64>)>,
    /// The uninstall asked about.
    ask: Option<Ask>,
    /// The question's button the keys are on.
    ask_focus: usize,
    /// Mod folders being moved to the bin.
    removing: Option<Removing>,
    pub(crate) loadouts: LoadoutsView,
    pub(crate) source: Source,
}

/// The mod folders in `dir`: every folder not starting with `.`, sorted.
pub fn folders(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort_by_cached_key(|n| n.to_lowercase());
    names
}

/// Turns the mod `name` on (after the others: the ones on before it win) or off.
pub fn set_on(mods: &mut Vec<String>, name: &str, on: bool) {
    mods.retain(|m| m != name);
    if on {
        mods.push(name.to_string());
    }
}

/// Whether the mod in `folder` keeps a save of its own (a Riivolution `<savegame>`), which is in
/// its folder.
fn keeps_own_save(folder: &Path) -> bool {
    let files = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten();
    // (The folder's name in any case, as the game finds it.)
    files(folder.to_path_buf())
        .filter(|e| e.file_name().eq_ignore_ascii_case("riivolution"))
        .flat_map(|e| files(e.path()))
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")))
        .any(|e| std::fs::read(e.path()).is_ok_and(|bytes| sb4_disc::text::decode(bytes).to_ascii_lowercase().contains("<savegame")))
}

/// The room an installed mod's Uninstall button takes at its row's right end.
const UNINSTALL_WIDTH: f32 = 170.0;

/// A mod of the installed list: its name, its switch and its Uninstall button. With the keys
/// on the row, Left and Right go between the switch and the button (`on_button`), and Enter
/// presses the one they are on, as on the Controls page's rows. `removing`: this mod's folder
/// is being moved to the bin; `any_removing`: a mod's is (one at a time). Returns whether
/// Uninstall was pressed.
#[allow(clippy::too_many_arguments)]
fn mod_row(ui: &Ui, cx: &Cx, rows: &mut widgets::Rows, name: &str, on: &mut bool, on_button: &mut bool, removing: bool, any_removing: bool) -> bool {
    let s = cx.s;
    let control = rows.labeled(ui, cx, name, !removing);
    let keys = rows.keys();
    if let Some(k) = keys {
        if (k.right && !*on_button) || (k.left && *on_button) {
            *on_button = k.right;
            cx.sfx(Sfx::Hover);
        }
    }
    let gap = 16.0 * s;
    let button = Rect::from_min_max(pos2((control.right() - UNINSTALL_WIDTH * s).max(control.left()), control.top()), control.max);
    let switch = Rect::from_min_max(control.min, pos2((button.left() - gap).max(control.left()), control.bottom()));
    if keys.is_some_and(|k| k.select) && !*on_button && !removing {
        *on = !*on;
        cx.sfx(Sfx::Hover);
    }
    widgets::toggle(ui, cx, switch, Id::new(format!("mod_{name}")), on, !removing);
    let kind = if keys.is_some() && *on_button { Kind::Primary } else { Kind::Normal };
    let label = if removing { "Uninstalling..." } else { "Uninstall" };
    let clicked = widgets::button(ui, cx, button, Id::new(("mod_uninstall", name)), label, kind, !any_removing);
    let pressed = !any_removing && *on_button && keys.is_some_and(|k| k.select);
    if clicked || pressed {
        cx.sfx(Sfx::Select);
    }
    clicked || pressed
}

/// The note a mod folder installed from GameBanana keeps of where it came from.
const MARKER: &str = ".gamebanana";

/// The GameBanana mod and file a mod folder came from, by its [`MARKER`].
fn read_marker(folder: &Path) -> Option<(u64, u64)> {
    let text = std::fs::read_to_string(folder.join(MARKER)).ok()?;
    let value = |key: &str| text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).and_then(|(_, v)| v.trim().parse().ok()));
    Some((value("mod")?, value("file")?))
}

fn write_marker(folder: &Path, mod_id: u64, file: &File) {
    let note = format!(
        "# Installed by Cosmic Co-op's launcher from GameBanana: {}\nmod = {mod_id}\nfile = {}\n",
        gamebanana::page_url(mod_id),
        file.id
    );
    if let Err(e) = std::fs::write(folder.join(MARKER), note) {
        eprintln!("[mods] {}: {e}", folder.join(MARKER).display());
    }
}

/// The file to install of a mod's page, or why there is none.
fn pick(details: &Details) -> Result<&File, String> {
    gamebanana::recommended(&details.files).ok_or_else(|| match details.files.first() {
        None => "It has no file on GameBanana: its page there says where to get it.".into(),
        Some(file) => format!("None of its files can be installed from here: {} ({}).", file.name, file.refusal().unwrap_or_default()),
    })
}

/// Downloads `file` of mod `listed` (none: the one [`gamebanana::recommended`] picks from its
/// page) and installs it in `dir`, each folder made marked with where it came from.
/// `stop` says when the install was cancelled: it stops at the next chance, and nothing is
/// left of it.
fn get(listed: &Listed, file: Option<File>, dir: &Path, source: Source, tell: &dyn Fn(Progress), stop: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
    let file = match file {
        Some(file) => file,
        None => pick(&(source.profile)(listed.id)?)?.clone(),
    };
    if stop() {
        return Err(mod_install::STOPPED.into());
    }
    if let Some(why) = file.refusal() {
        return Err(format!("{} cannot be installed from here: {why}.", file.name));
    }
    let size = file.size;
    let download = mod_install::InstallDir::new(dir)?;
    let archive = (source.download)(&file, &download.files(), &|done| {
        tell(Progress::Bytes(done, size));
        !stop()
    })?;
    if stop() {
        let _ = std::fs::remove_file(&archive);
        return Err(mod_install::STOPPED.into());
    }
    tell(Progress::Unpacking);
    let installed = mod_install::install_or_stop(&archive, &listed.name, dir, stop);
    let _ = std::fs::remove_file(&archive);
    let made = installed.map_err(|e| format!("{} could not be installed: {e}.", file.name))?;
    for folder in &made {
        write_marker(&dir.join(folder), listed.id, &file);
    }
    Ok(made)
}

// ---------------------------------------------------------------------------------------------
// Words for numbers, sizes and dates
// ---------------------------------------------------------------------------------------------

/// `n` with its thousands marked: 47,754.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `n` short: 950, 9.5k, 47k, 1.2M.
fn short_count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1e3),
        10_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// "1 like", "34 likes".
fn counted(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", short_count(n), if n == 1 { one } else { many })
}

/// A file's size: 9 KB, 3.3 MB, 128 MB, 1.20 GB.
fn size_text(bytes: u64) -> String {
    let mb = bytes as f64 / (1u64 << 20) as f64;
    if bytes < 1 << 20 {
        format!("{} KB", bytes.div_ceil(1 << 10))
    } else if mb < 10.0 {
        format!("{mb:.1} MB")
    } else if bytes < 1 << 30 {
        format!("{mb:.0} MB")
    } else {
        format!("{:.2} GB", mb / 1024.0)
    }
}

/// `done` in the unit [`size_text`] gives `size` in, without it.
fn megabytes(done: u64, size: u64) -> String {
    let mb = done as f64 / (1u64 << 20) as f64;
    if size < 1 << 20 {
        format!("{}", done.div_ceil(1 << 10))
    } else if size < 10 << 20 {
        format!("{mb:.1}")
    } else if size < 1 << 30 {
        format!("{mb:.0}")
    } else {
        format!("{:.2}", mb / 1024.0)
    }
}

/// A day, from seconds since 1970: "19 Jan 2026".
fn date(seconds: u64) -> String {
    // Howard Hinnant's days-to-civil.
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{day} {} {year}", MONTHS[(month - 1) as usize])
}

/// "Updated 19 Jan 2026", or when it was put up where it was never updated.
fn when(added: u64, updated: Option<u64>) -> Option<String> {
    match updated.filter(|&u| u > added) {
        Some(updated) => Some(format!("Updated {}", date(updated))),
        None => (added > 0).then(|| format!("Added {}", date(added))),
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

/// Height of a row of GameBanana's list, at scale 1.
const LIST_ROW: f32 = 86.0;

/// `text` as long as fits `width` at `size`, its end cut with "..." if it does not: for text
/// of any length, such as a mod's or a person's name.
fn cut_end(cx: &Cx, text: &str, size: f32, width: f32) -> String {
    let measure = |t: &str| cx.theme.measure(Face::Body, t, size);
    if measure(text) <= width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut low, mut high) = (0usize, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let tried = format!("{}...", chars[..mid].iter().collect::<String>().trim_end());
        if measure(&tried) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}...", chars[..low].iter().collect::<String>().trim_end())
}

/// A line of text at the left of `rect`, its end cut if it must be: noted as `kind` for the
/// tests, which allow a cut only in text whose length cannot be known ahead (a name from
/// GameBanana: [`CutKind::ElidedUnknown`]).
#[track_caller]
pub(crate) fn line(ui: &Ui, cx: &Cx, rect: Rect, text: &str, size: f32, color: Color32, kind: CutKind) {
    // (Said before it is cut: a text with its end gone is not in the table.)
    let text = &*cx.theme.say(text);
    let fitted = cut_end(cx, text, size, rect.width());
    if fitted != text {
        cx.theme.words().keep(&fitted);
        cx.theme.note_cut(kind, text, cx.theme.measure(Face::Body, text, size), rect.width());
    }
    cx.theme.text(ui.painter(), Face::Body, rect.left_center(), Align2::LEFT_CENTER, &fitted, size, color);
}

/// What goes between the parts of a line.
pub(crate) const DOT: &str = "  ·  ";

/// What a mod's author wrote is shown as it was written, in every language: none of it is taken
/// for one of the launcher's sentences with values in them, some of which it may be like. (A text
/// that is one of the launcher's own word for word, such as "Credits", is still said in the
/// language: keeping it here would leave the launcher's own in English too.)
fn keep_as_written(cx: &Cx, one: &Listed, details: Option<&Details>) {
    let words = cx.theme.words();
    for text in [&one.name, &one.version] {
        words.keep(text);
    }
    let Some(details) = details else { return };
    for text in [&details.description, &details.text].into_iter().chain(details.files.iter().flat_map(|file| [&file.name, &file.description])) {
        words.keep(text);
    }
}

/// The parts of a line joined, as many as fit `width`: the one least needed (the lowest
/// number; of two alike, the later) goes first, so that what shows is whole. Empty parts are
/// left out. Each is said in the look's language, which the line whole would not be.
fn parts(cx: &Cx, parts: &[(String, u8)], size: f32, width: f32) -> String {
    let said: Vec<(String, u8)> = parts.iter().filter(|(text, _)| !text.is_empty()).map(|(text, need)| (cx.theme.say(text).into_owned(), *need)).collect();
    let mut kept: Vec<&(String, u8)> = said.iter().collect();
    loop {
        let text = kept.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>().join(DOT);
        cx.theme.words().keep(&text);
        if kept.len() <= 1 || cx.theme.measure(Face::Body, &text, size) <= width {
            return text;
        }
        let least = kept.iter().enumerate().min_by_key(|(i, (_, need))| (*need, std::cmp::Reverse(*i))).map_or(0, |(i, _)| i);
        kept.remove(least);
    }
}

/// Draws `texture` in `rect`, its corners rounded: filling it (cut to fit) when `fill`, else
/// whole inside it on a dark ground. A quiet plate while it is coming, or where there is none.
fn draw_picture(ui: &Ui, cx: &Cx, rect: Rect, texture: Option<&TextureHandle>, fill: bool, missing: bool) {
    let s = cx.s;
    let corner = Rounding::same(8.0 * s);
    let painter = ui.painter();
    match texture {
        Some(texture) => {
            let [w, h] = texture.size();
            let aspect = w as f32 / h.max(1) as f32;
            let room = rect.width() / rect.height().max(1.0);
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let (at, uv) = if fill {
                let uv = if aspect > room {
                    let f = room / aspect;
                    Rect::from_min_max(pos2(0.5 - f * 0.5, 0.0), pos2(0.5 + f * 0.5, 1.0))
                } else {
                    let f = aspect / room;
                    Rect::from_min_max(pos2(0.0, 0.5 - f * 0.5), pos2(1.0, 0.5 + f * 0.5))
                };
                (rect, uv)
            } else {
                painter.rect_filled(rect, corner, Color32::from_rgb(22, 26, 44));
                let size = if aspect > room { vec2(rect.width(), rect.width() / aspect) } else { vec2(rect.height() * aspect, rect.height()) };
                (Rect::from_center_size(rect.center(), size), whole)
            };
            let mut shape = egui::epaint::RectShape::filled(at, corner, Color32::WHITE);
            shape.fill_texture_id = texture.id();
            shape.uv = uv;
            painter.add(shape);
        }
        None => {
            painter.rect_filled(rect, corner, color::FIELD);
            if missing {
                widgets::centered_text(ui, cx, rect, "No picture", SMALL * s, color::FAINT);
            }
        }
    }
    painter.rect_stroke(rect, corner, Stroke::new(1.0 * s, color::FIELD_EDGE));
}

/// The colour of a [`widgets::panel`]'s sheet at height `y`.
fn sheet_color(panel: Rect, s: f32, y: f32) -> Color32 {
    let (top, bottom) = (panel.top() + widgets::BAND_TOP * s, panel.bottom() - widgets::BAND_BOTTOM * s);
    let t = ((y - top) / (bottom - top).max(1.0)).clamp(0.0, 1.0);
    let (a, b) = (color::PANEL_TOP, color::PANEL);
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// The search box, the first row of GameBanana's list: typed into once chosen (a click, or
/// Enter on its row), with Clear beside it once it has something in it. The box is its row's
/// mark: lit while the keys are on it, the pointer is over it or it is typed into.
fn search_box(ui: &Ui, cx: &Cx, rows: &mut widgets::Rows, text: &str, typing: &mut bool, clear: &mut bool) {
    let s = cx.s;
    let rect = rows.box_row(44.0);
    let on_it = rows.keys().is_some();
    let chosen = rows.keys().is_some_and(|k| k.select);
    let clear_width = if text.is_empty() { 0.0 } else { 126.0 * s };
    let field = Rect::from_min_max(rect.min, pos2(rect.right() - clear_width, rect.bottom()));
    text_field(ui, cx, field, Id::new(SEARCH_ID), text, "Search GameBanana", typing, on_it, chosen);
    if !text.is_empty() {
        let button = Rect::from_min_max(pos2(field.right() + 8.0 * s, rect.top()), rect.max);
        if widgets::button(ui, cx, button, Id::new("gamebanana_search_clear"), "Clear", Kind::Normal, true) {
            cx.sfx(Sfx::Back);
            *clear = true;
        }
    }
}

/// Fades the rows at the bottom of `content` (and at its top, when it is scrolled) into the
/// panel's sheet, where there are more that way: a row cut by the edge goes soft instead of
/// being cut off.
fn fade_edges(ui: &Ui, cx: &Cx, panel: Rect, content: Rect, extent: (f32, f32)) {
    let s = cx.s;
    // Short of the scroll bar at the right.
    let (left, right) = (content.left(), content.right() - 24.0 * s);
    // The scroll view shows its rows a little past its edges (egui's clip margin): the fades
    // cover that too.
    let past = ui.visuals().clip_rect_margin + 1.0;
    let (first, last) = extent;
    if last > content.bottom() + 1.0 {
        let fade = Rect::from_min_max(pos2(left, content.bottom() - 26.0 * s), pos2(right, content.bottom()));
        let solid = sheet_color(panel, s, fade.bottom());
        cx.theme.fill4(ui.painter(), fade, [Color32::TRANSPARENT, Color32::TRANSPARENT, solid, solid]);
        cx.theme.fill(ui.painter(), Rect::from_min_max(fade.left_bottom(), pos2(right, fade.bottom() + past)), solid);
    }
    if first < content.top() + 3.0 * s {
        let fade = Rect::from_min_max(pos2(left, content.top()), pos2(right, content.top() + 18.0 * s));
        let solid = sheet_color(panel, s, fade.top());
        cx.theme.fill4(ui.painter(), fade, [solid, solid, Color32::TRANSPARENT, Color32::TRANSPARENT]);
        cx.theme.fill(ui.painter(), Rect::from_min_max(pos2(left, fade.top() - past), fade.right_top()), solid);
    }
}

/// Narrows the Mods screen's rows to leave the scroll marker its room: the plate that marks the
/// row the keys are on reaches 12 past a row's right end, and the marker's arrows are 22 wide at
/// the right of the scrolling area, where the rows end 18 short of it.
pub(crate) fn clear_of_marker(rows: &mut widgets::Rows) {
    rows.right -= (12.0 + 22.0 + 2.0 - 18.0) * rows.s;
}

impl ModsPage {
    /// A mod is being installed, or moved to the bin.
    pub fn busy(&self) -> bool {
        self.installing.is_some() || self.removing.is_some()
    }

    /// A mod is being installed.
    pub fn is_installing(&self) -> bool {
        self.installing.is_some()
    }

    /// Lets go of every picture of GameBanana's, for a game that starts.
    pub fn forget_pictures(&mut self) {
        self.pictures.forget(|_| false);
    }

    /// Whether anything asked of GameBanana is still to come: the list, a page, a picture.
    pub(crate) fn loading(&self) -> bool {
        self.list.job.is_some() || self.found.as_ref().is_some_and(|f| f.job.is_some()) || !self.profile_jobs.is_empty() || self.pictures.shown.values().any(|p| matches!(p, Shown::Asked))
    }
}

impl State {
    /// Opens the Mods screen on GameBanana's list, or (`Some(id)`) on mod `id`'s page there.
    pub(crate) fn show_gamebanana(&mut self, open: Option<u64>) {
        self.screen = Screen::Mods;
        self.mods.view = View::Browse;
        self.focus = Focus::Panel;
        self.ask_list(1);
        if let Some(id) = open {
            self.open_mod(Listed { id, ..Listed::default() }, 0);
        }
    }

    /// Searches GameBanana's list for `words`, as if they had been typed into the box.
    pub(crate) fn search_gamebanana(&mut self, words: &str) {
        self.mods.search = words.chars().take(gamebanana::SEARCH_MOST).collect();
        self.search_now();
    }

    /// Asks whether to uninstall the mod in folder `name`, unless the game runs: it reads the
    /// mods' files while it does.
    pub(crate) fn ask_uninstall(&mut self, name: &str) {
        self.ask_uninstall_of(name.to_string(), vec![name.to_string()], None);
    }

    /// Asks whether to uninstall `name`, which is `folders` in the mods folder (and GameBanana's
    /// mod `id`), unless the game runs.
    fn ask_uninstall_of(&mut self, name: String, folders: Vec<String>, id: Option<u64>) {
        if self.mods.removing.is_some() || folders.is_empty() {
            return;
        }
        if self.game_running || self.game_process_up() {
            self.mods.status = "Close the game to uninstall a mod: it reads the mods' files while it runs.".into();
            return;
        }
        let dir = self.mods_dir();
        let keeps_save = folders.iter().any(|f| keeps_own_save(&dir.join(f)));
        self.mods.ask = Some(Ask { name, folders, id, keeps_save });
        // Keep It first: Enter pressed twice by mistake removes nothing.
        self.mods.ask_focus = 1;
    }

    /// Uninstall pressed for GameBanana's mod `id` (`name`): all the folders it was installed
    /// as are asked about, from the next frame.
    fn uninstall_gamebanana(&mut self, id: u64, name: &str) {
        let folders: Vec<String> = self.mods.marked.iter().filter(|(_, m, _)| *m == id).map(|(folder, ..)| folder.clone()).collect();
        if !folders.is_empty() {
            self.mods.ask_next = Some((name.to_string(), folders, Some(id)));
        }
    }

    /// Whether the question about uninstalling a mod is up (the keys are its).
    pub(crate) fn mods_question_up(&self) -> bool {
        self.mods.ask.is_some()
    }

    /// The question about uninstalling a mod, over the screen.
    pub(crate) fn draw_mods_overlays(&mut self, ctx: &egui::Context, cx: &Cx) {
        self.draw_loadout_question(ctx, cx);
        let Some(ask) = &self.mods.ask else { return };
        let bin = crate::trash::bin_name();
        let mut lines = vec![ask.name.clone()];
        lines.push(match ask.folders.as_slice() {
            _ if !crate::trash::HAS_BIN => "It is deleted for good.".into(),
            [one] if *one == ask.name => format!("Its folder is moved to the {bin}, where it can be got back from."),
            [one] => format!("Its folder, {one}, is moved to the {bin}, where it can be got back from."),
            many => format!("Its {} folders ({}) are moved to the {bin}, where they can be got back from.", many.len(), many.join(", ")),
        });
        if ask.keeps_save {
            lines.push("The save it keeps of its own, in its folder, goes with it. Your own save is not touched.".into());
        }
        let below = crate::app::below_title(ctx, cx);
        let Some(yes) = sb4_look::settings::question(ctx, cx, below, "mods_uninstall", "Uninstall this mod?", &lines, ["Uninstall", "Keep It"], &mut self.mods.ask_focus) else { return };
        let Some(Ask { name, folders, id, .. }) = self.mods.ask.take() else { return };
        if yes {
            self.uninstall_mods(name, folders, id);
        }
    }

    /// Moves mod `name`'s `folders` to the system's bin, on a thread of their own (a mod can be
    /// thousands of files); they are off from now on.
    fn uninstall_mods(&mut self, name: String, folders: Vec<String>, id: Option<u64>) {
        let dir = self.mods_dir();
        // Only folders of the mods folder itself, listed in it.
        let folders: Vec<String> = folders.into_iter().filter(|f| self.mods.installed.contains(f)
            && dir.join(f).parent() == Some(dir.as_path()) && dir.join(f).is_dir()
            && (self.settings.game.mods_dir.is_none() || mod_install::is_mod_folder(&dir.join(f)))).collect();
        if folders.is_empty() {
            self.mods.status = format!("{name} is not in the mods folder any more.");
            self.refresh_mods();
            return;
        }
        let places: Vec<(String, Option<usize>)> = folders.iter().map(|f| (f.clone(), self.settings.game.mods.iter().position(|n| n == f))).collect();
        for f in &folders {
            set_on(&mut self.settings.game.mods, f, false);
        }
        let paths: Vec<PathBuf> = folders.iter().map(|f| dir.join(f)).collect();
        let bin = self.mods.source.bin;
        let (tx, rx) = channel();
        self.mods.removing = Some(Removing { name, id, folders: places, rx });
        std::thread::spawn(move || {
            let _ = tx.send(paths.iter().map(|p| bin(p)).collect());
        });
    }

    /// What came of moving mod `name`'s `folders` to the bin: those that could not be are on
    /// again as they were, in their places (the first turned on wins where two replace the same
    /// file).
    fn mods_removed(&mut self, name: &str, id: Option<u64>, folders: Vec<(String, Option<usize>)>, results: Vec<std::io::Result<()>>) {
        let dir = self.mods_dir();
        let many = folders.len() > 1;
        let (mut gone, mut failed) = (Vec::new(), Vec::new());
        for ((folder, place), result) in folders.into_iter().zip(results) {
            match result {
                Ok(()) => gone.extend(place),
                Err(e) => {
                    eprintln!("[mods] {folder} was not uninstalled: {e}");
                    failed.push((folder, place, e));
                }
            }
        }
        let mut back: Vec<(usize, String)> = failed
            .iter()
            .filter(|(f, ..)| dir.join(f).is_dir())
            .filter_map(|(f, place, _)| place.map(|p| (p - gone.iter().filter(|&&g| g < p).count(), f.clone())))
            .collect();
        back.sort();
        let mods = &mut self.settings.game.mods;
        for (at, f) in back {
            if !mods.contains(&f) {
                mods.insert(at.min(mods.len()), f);
            }
        }
        self.mods.status = match failed.first() {
            None => {
                if let Some(id) = id {
                    self.mods.results.remove(&id);
                    self.mods.turned_off.remove(&id);
                }
                let its = if many { "its folders are" } else { "its folder is" };
                if crate::trash::HAS_BIN { format!("{name} is uninstalled: {its} in the {}.", crate::trash::bin_name()) } else { format!("{name} is uninstalled.") }
            }
            Some((.., e)) => format!("{} could not be uninstalled: {e}.", failed.iter().map(|(f, ..)| f.as_str()).collect::<Vec<_>>().join(", ")),
        };
        self.mods.uninstall_column = None;
        self.mods.page_column = None;
        self.refresh_mods();
    }

    fn installing_mod(&self) -> bool {
        self.mods.installing.is_some()
    }

    pub(crate) fn mods_dir(&self) -> PathBuf {
        self.settings.selected_mods_dir(&self.settings_path)
    }

    /// Reads the mods folder again.
    pub(crate) fn refresh_mods(&mut self) {
        let dir = self.mods_dir();
        self.mods.installed = folders(&dir);
        // A player could select a shared folder or even a drive root. Never offer
        // unrelated directories there for removal as if they were mods.
        if self.settings.game.mods_dir.is_some() {
            self.mods.installed.retain(|name| mod_install::is_mod_folder(&dir.join(name)));
        }
        self.mods.marked = self.mods.installed.iter().filter_map(|name| read_marker(&dir.join(name)).map(|(m, f)| (name.clone(), m, f))).collect();
        // Where a mod is there twice (Install Again), the copy the game plays: the one turned
        // on first.
        let rank = |name: &str| self.settings.game.mods.iter().position(|m| m == name).unwrap_or(usize::MAX);
        let mut best: HashMap<u64, (usize, u64)> = HashMap::new();
        for (name, m, f) in &self.mods.marked {
            let r = rank(name);
            let e = best.entry(*m).or_insert((r, *f));
            // (Of two alike, the later folder: "X (2)" was installed after "X".)
            if r <= e.0 {
                *e = (r, *f);
            }
        }
        self.mods.from_gamebanana = best.into_iter().map(|(m, (_, f))| (m, f)).collect();
    }

    /// Takes in what the list, a mod's page and an install have said: every frame, on any
    /// screen, so that a mod installed while the player is elsewhere is still turned on.
    pub(crate) fn poll_mods(&mut self) {
        let source = self.mods.source;
        self.mods.list.take(source);
        if let Some(found) = &mut self.mods.found {
            found.take(source);
        }
        let mut read = Vec::new();
        for (id, job) in &self.mods.profile_jobs {
            match job.try_recv() {
                Ok(details) => read.push((*id, Some(details))),
                Err(TryRecvError::Disconnected) => read.push((*id, None)),
                Err(TryRecvError::Empty) => {}
            }
        }
        for (id, details) in read {
            self.mods.profile_jobs.remove(&id);
            if let Some(details) = details {
                self.mods.profiles.insert(id, details);
            }
        }
        let removed = self.mods.removing.as_ref().and_then(|job| match job.rx.try_recv() {
            Ok(results) => Some(results),
            Err(TryRecvError::Disconnected) => Some(job.folders.iter().map(|_| Err(std::io::Error::other("it stopped part way"))).collect()),
            Err(TryRecvError::Empty) => None,
        });
        if let Some(results) = removed {
            let Removing { name, id, folders, .. } = self.mods.removing.take().expect("being removed");
            self.mods_removed(&name, id, folders, results);
        }
        while let Some(job) = &mut self.mods.installing {
            match job.rx.try_recv() {
                Ok(Progress::Bytes(done, size)) => (job.done, job.size) = (done, size),
                Ok(Progress::Unpacking) => job.unpacking = true,
                Ok(Progress::Done(result)) => {
                    let (id, name, stopped) = (job.id, job.name.clone(), job.stopping());
                    self.mods.installing = None;
                    // (One that ended before the Cancel could stop it is installed.)
                    if stopped && result.is_err() {
                        self.mods.status = format!("The install of {name} was cancelled.");
                        self.refresh_mods();
                        continue;
                    }
                    match &result {
                        Ok(made) => {
                            // What was installed of the mod before (this file again, or another
                            // of its files: an older version, another variant) is turned off, and
                            // kept (it may hold the mod's saves), so that the one just chosen is
                            // the one played.
                            let older: Vec<String> = self
                                .mods
                                .marked
                                .iter()
                                .filter(|(folder, m, _)| *m == id && !made.contains(folder) && self.settings.game.mods.contains(folder))
                                .map(|(folder, ..)| folder.clone())
                                .collect();
                            for folder in &older {
                                set_on(&mut self.settings.game.mods, folder, false);
                            }
                            for folder in made {
                                set_on(&mut self.settings.game.mods, folder, true);
                            }
                            let copies: Vec<String> = self.mods.marked.iter().filter(|(folder, m, _)| *m == id && !made.contains(folder)).map(|(folder, ..)| folder.clone()).collect();
                            loadouts::follow_reinstall(&mut self.settings.launcher.loadouts, &copies, made);
                            self.mods.status = if older.is_empty() { "Installed and turned on." } else { "Installed; the copy before it is turned off." }.into();
                            self.mods.turned_off.insert(id, older);
                        }
                        Err(e) => {
                            eprintln!("[mods] {name} was not installed: {e}");
                            self.mods.status = "Not installed: its page says why.".into();
                        }
                    }
                    self.mods.results.insert(id, result);
                    self.refresh_mods();
                }
                Err(TryRecvError::Disconnected) => self.mods.installing = None,
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    /// Asks GameBanana for a page of its list (1: the list anew).
    fn ask_list(&mut self, page: u32) {
        let source = self.mods.source;
        self.mods.list.ask(source, page);
    }

    /// Whether the search box is being typed into: the keys are its, not the menus'.
    pub(crate) fn typing_search(&self) -> bool {
        self.mods.typing && self.screen == Screen::Mods && self.mods.view == View::Browse && !self.game_running
    }

    /// Whether a box is typed into: the search box, or a loadout's name.
    pub(crate) fn typing_text(&self) -> bool {
        self.typing_search() || self.renaming_loadout()
    }

    /// Nothing more is typed into the search box, nor into a loadout's name (left as it was).
    #[cfg(any(target_os = "android", feature = "sdl-window"))]
    pub(crate) fn stop_typing(&mut self) {
        self.mods.typing = false;
        self.mods.loadouts.renaming = None;
    }

    /// Asks GameBanana for what is in the search box, unless that is asked already. Fewer
    /// letters than GameBanana answers to search only the list's names (as they are typed).
    fn search_now(&mut self) {
        self.mods.search_edited = None;
        let query = query_of(&self.mods.search);
        if query.chars().count() < gamebanana::SEARCH_LEAST {
            self.mods.found = None;
            return;
        }
        if self.mods.found.as_ref().is_some_and(|f| f.query == query && f.error.is_none()) {
            return;
        }
        let mut found = Feed::search(&query);
        found.ask(self.mods.source, 1);
        self.mods.found = Some(found);
    }

    /// What was typed this frame into the search box, while it is typed into: letters, pasted
    /// text, Backspace (Ctrl: a word), Enter (search at once), Escape and Down (leave it).
    fn type_search(&mut self, ctx: &egui::Context, now: f64) {
        if !self.mods.typing {
            return;
        }
        let before = self.mods.search.clone();
        let typed = type_into(ctx, &mut self.mods.search, gamebanana::SEARCH_MOST);
        if self.mods.search != before {
            self.mods.search_edited = Some(now);
        }
        if typed.left() {
            self.mods.typing = false;
        }
        if typed.enter {
            self.search_now();
        }
        if typed.down {
            self.row = 1;
            self.row_moved = true;
        }
    }

    /// Asks GameBanana for mod `id`'s page, unless it is read or asked for already.
    fn ask_profile(&mut self, id: u64) {
        if self.mods.profiles.get(&id).is_some_and(Result::is_ok) || self.mods.profile_jobs.contains_key(&id) {
            return;
        }
        let (tx, rx) = channel();
        let profile = self.mods.source.profile;
        std::thread::spawn(move || {
            let _ = tx.send(profile(id));
        });
        self.mods.profile_jobs.insert(id, rx);
    }

    /// Opens a mod's page, from row `back_row` of the list (the search box is row 0).
    fn open_mod(&mut self, listed: Listed, back_row: usize) {
        self.ask_profile(listed.id);
        self.mods.open = Some(Open { listed, picture: 0, back_row });
        self.mods.view = View::Mod;
        // The keys start on Install, whatever another page's row was left on.
        self.mods.page_column = None;
        self.focus = Focus::Panel;
        self.row = 0;
        self.row_moved = true;
    }

    /// Back from a mod's page to the list, on the row it was opened from.
    fn close_mod(&mut self) {
        self.mods.view = View::Browse;
        self.mods.page_column = None;
        let open = self.mods.open.take();
        if let Some(Ok(details)) = open.as_ref().and_then(|open| self.mods.profiles.get(&open.listed.id)) {
            // Its large pictures go; the small ones, and the list's own, stay.
            let large: Vec<&str> = details.pictures.iter().filter(|p| p.large != p.small).map(|p| p.large.as_str()).collect();
            let listed: Vec<&str> = [Some(&self.mods.list), self.mods.found.as_ref()].into_iter().flatten().flat_map(|feed| &feed.listed).filter_map(|one| one.thumbnail.as_deref()).collect();
            self.mods.pictures.forget(|url| !large.contains(&url) || listed.contains(&url));
        }
        let back = open.map_or(0, |o| o.back_row);
        self.row = back;
        self.row_moved = true;
    }

    /// Installs mod `listed`'s `file` (none: the one its page recommends), on a thread.
    fn install_mod(&mut self, listed: Listed, file: Option<File>) {
        if self.mods.installing.is_some() {
            return;
        }
        let dir = self.mods_dir();
        let source = self.mods.source;
        let (tx, rx) = channel();
        self.mods.results.remove(&listed.id);
        let stop = Arc::new(AtomicBool::new(false));
        self.mods.installing = Some(Installing { id: listed.id, name: listed.name.clone(), rx, done: 0, size: file.as_ref().map_or(0, |f| f.size), unpacking: false, stop: stop.clone() });
        std::thread::spawn(move || {
            let progress = tx.clone();
            let stopped = move || stop.load(Ordering::Relaxed);
            let result = get(
                &listed,
                file,
                &dir,
                source,
                &move |p| {
                    let _ = progress.send(p);
                },
                &stopped,
            );
            let _ = tx.send(Progress::Done(result));
        });
    }

    /// Installs the mod in the archive at `archive`, a copy of one the player picked, which goes
    /// once it is unpacked.
    pub(crate) fn install_mod_file(&mut self, archive: PathBuf) {
        if self.mods.installing.is_some() {
            self.mods.status = "Another mod is being installed.".into();
            return;
        }
        let dir = self.mods_dir();
        let file = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let name = archive.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.mods.results.remove(&FROM_A_FILE);
        self.mods.installing = Some(Installing { id: FROM_A_FILE, name: name.clone(), rx, done: 0, size: 0, unpacking: true, stop: stop.clone() });
        std::thread::spawn(move || {
            let installed = mod_install::install_or_stop(&archive, &name, &dir, &|| stop.load(Ordering::Relaxed));
            let _ = std::fs::remove_file(&archive);
            let _ = tx.send(Progress::Done(installed.map_err(|e| format!("{file} could not be installed: {e}."))));
        });
    }

    /// For scripted screenshots (`--mods-state`): `installing:<id>`, an install of GameBanana's
    /// mod `id` under way, 40% in, which never ends. Whether `name` is one.
    pub(crate) fn pretend_mods(&mut self, name: &str) -> bool {
        let Some(id) = name.strip_prefix("installing:").and_then(|id| id.parse().ok()) else { return false };
        let (tx, rx) = channel();
        // Its end never comes.
        std::mem::forget(tx);
        self.mods.installing = Some(Installing { id, name: String::new(), rx, done: 35_200_000, size: 88_000_000, unpacking: false, stop: Arc::default() });
        true
    }

    /// Stops the install under way, and waits up to `patience` for it to have cleared away what it
    /// had fetched and unpacked: for a launcher that is closed.
    pub(crate) fn stop_install_and_wait(&mut self, patience: std::time::Duration) {
        self.cancel_install();
        let Some(job) = self.mods.installing.take() else { return };
        let until = std::time::Instant::now() + patience;
        while let Ok(progress) = job.rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
            if matches!(progress, Progress::Done(_)) {
                break;
            }
        }
    }

    /// Cancels the install under way: it stops at its next chance, leaving nothing behind.
    fn cancel_install(&mut self) {
        if let Some(job) = &self.mods.installing {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    /// What the panel's foot says: an install's progress, the last thing done, or what the
    /// panel is.
    fn mods_foot(&self) -> String {
        if let Some(job) = &self.mods.installing {
            return job.said();
        }
        if !self.mods.status.is_empty() {
            return self.mods.status.clone();
        }
        match self.mods.view {
            View::Installed => "Turned on, a mod plays from the game's next start.".into(),
            View::Loadouts => "Used, a loadout plays from the game's next start.".into(),
            View::Browse | View::Mod if !query_of(&self.mods.search).is_empty() => match &self.mods.found {
                Some(found) if found.page > 0 && found.query == query_of(&self.mods.search) => {
                    // (GameBanana's count may have others' mods in it, left out here.)
                    let count = if found.complete { found.listed.len() as u64 } else { found.total.max(found.listed.len() as u64) };
                    format!("{} on GameBanana", counted(count, "mod found", "mods found"))
                }
                _ => "Searching GameBanana's mods".into(),
            },
            View::Browse | View::Mod if self.mods.list.total > 0 => format!("{} mods on GameBanana", self.mods.list.total),
            View::Browse | View::Mod => "Mods from GameBanana".into(),
        }
    }

    pub(crate) fn draw_mods(&mut self, ui: &mut Ui, cx: &Cx, l: &Layout, nav: NavInput) {
        const BACK: usize = 4;
        if self.mods.read_for != Some(self.screen_changed) {
            self.mods.read_for = Some(self.screen_changed);
            self.refresh_mods();
        }
        if let Some((name, folders, id)) = self.mods.ask_next.take() {
            self.ask_uninstall_of(name, folders, id);
        }
        self.ask_remove_loadout_now();
        self.mods.pictures.take(ui.ctx());
        let mut nav = nav;
        // While the search box is typed into only the gamepad moves: a press of it leaves the
        // box, and does nothing else.
        if self.mods.typing && (nav.any() || self.mods.view != View::Browse || self.focus != Focus::Panel) {
            self.mods.typing = false;
            nav = NavInput::default();
        }
        self.loadout_name_keys(&mut nav);
        // Back on a mod's page goes back to the list, to the row it was opened from.
        if self.focus == Focus::Panel && nav.back && self.mods.view == View::Mod {
            nav.back = false;
            cx.sfx(Sfx::Back);
            self.close_mod();
        }
        let items = [
            MenuItem::new("Installed"),
            MenuItem::new("Loadouts"),
            MenuItem::new("GameBanana"),
            // (An app has no folder to open: a file is picked instead.)
            if self.host.is_some() { MenuItem::new("Install from a File").enabled(!self.installing_mod()) } else { MenuItem::new("Open Mods Folder") },
            MenuItem::new("Back").back(),
        ];
        let in_panel = self.focus == Focus::Panel;
        // What is up on a small phone's screen, where the menu and the window take turns.
        let shown = self.focus;
        let nav_menu = self.panel_keys(nav);
        if !in_panel {
            if nav.back {
                cx.sfx(Sfx::Back);
                self.go(Screen::Home, cx.time);
                return;
            }
            if nav.right && l.whole.is_none() {
                cx.sfx(Sfx::Select);
                self.enter_panel();
            }
        }
        let picked = if l.menu_up(shown) { self.screen_menu(ui, cx, l, "mods_menu", &items, nav_menu) } else { None };
        match picked {
            Some(0) => {
                self.mods.view = View::Installed;
                self.mods.open = None;
                self.mods.status.clear();
                self.refresh_mods();
                self.enter_panel();
            }
            Some(1) => self.open_loadouts(),
            Some(2) => {
                self.mods.view = View::Browse;
                self.mods.open = None;
                self.mods.status.clear();
                if self.mods.list.listed.is_empty() && self.mods.list.job.is_none() {
                    self.ask_list(1);
                }
                self.enter_panel();
            }
            Some(3) if self.host.is_some() => {
                if let Some(host) = self.host.clone() {
                    self.pick_mod(&host);
                }
            }
            Some(3) => {
                let dir = self.mods_dir();
                if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| crate::saves::open_folder(&dir)) {
                    eprintln!("[mods] {} could not be opened: {e}", dir.display());
                    self.mods.status = "The mods folder could not be opened.".into();
                }
            }
            Some(BACK) => {
                self.go(Screen::Home, cx.time);
                return;
            }
            _ => {}
        }

        let s = cx.s;
        let Some(panel) = l.page(shown) else {
            // The window is up from the next frame on, if it was just opened.
            ui.ctx().request_repaint();
            return;
        };
        widgets::panel(ui, cx, panel);
        let title = match self.mods.view {
            View::Installed => "Mods",
            View::Loadouts => "Loadouts",
            View::Browse | View::Mod => "GameBanana",
        };
        widgets::panel_title(ui, cx, panel, title);
        if l.whole.is_some() && widgets::panel_back(ui, cx, panel) {
            if self.mods.view == View::Mod {
                self.close_mod();
            } else {
                self.mods.typing = false;
                self.focus = Focus::Menu;
            }
        }
        widgets::panel_foot(ui, cx, panel, &self.mods_foot());
        let content = Rect::from_min_max(
            pos2(panel.left() + 12.0 * s, panel.top() + (widgets::BAND_TOP + 10.0) * s),
            pos2(panel.right() - 24.0 * s, panel.bottom() - (widgets::BAND_BOTTOM + 8.0) * s),
        );
        let keys = if in_panel && self.focus == Focus::Panel { nav } else { NavInput::default() };
        self.mods.extent = None;
        match self.mods.view {
            View::Installed => self.draw_installed(ui, cx, content, keys),
            View::Loadouts => self.draw_loadouts(ui, cx, content, keys),
            View::Browse => self.draw_browse(ui, cx, content, keys),
            View::Mod => self.draw_mod(ui, cx, content, keys),
        }
        if let Some(extent) = self.mods.extent {
            fade_edges(ui, cx, panel, content, extent);
        }
    }

    fn draw_installed(&mut self, ui: &mut Ui, cx: &Cx, content: Rect, keys: NavInput) {
        let dir = self.mods_dir();
        self.scrolled_rows(ui, cx, content, "mods_installed", keys, |state, ui, rows| {
            clear_of_marker(rows);
            let first = rows.y;
            state.loadout_line(ui, cx, rows);
            if state.mods.installed.is_empty() {
                rows.note(ui, cx, "No mods yet. Install one from GameBanana, or unpack one into the mods folder: a mod is a folder with a riivolution folder in it.", color::FAINT);
                rows.note(ui, cx, &dir.display().to_string(), color::FAINT);
            } else {
                let mut uninstall = None;
                for name in state.mods.installed.clone() {
                    let mut on = state.settings.game.mods.contains(&name);
                    let index = rows.count;
                    let mut on_button = state.mods.uninstall_column == Some(index);
                    let removing = state.mods.removing.as_ref().is_some_and(|r| r.folders.iter().any(|(n, _)| *n == name));
                    if mod_row(ui, cx, rows, &name, &mut on, &mut on_button, removing, state.mods.removing.is_some()) {
                        uninstall = Some(name.clone());
                    }
                    if rows.keys().is_some() {
                        state.mods.uninstall_column = on_button.then_some(index);
                    }
                    if on != state.settings.game.mods.contains(&name) {
                        set_on(&mut state.settings.game.mods, &name, on);
                    }
                }
                rows.space(8.0);
                rows.note(ui, cx, "Where two mods replace the same file, the one turned on first wins.", color::FAINT);
                rows.note(ui, cx, &format!("Uninstall moves a mod's folder to the {}, where it can be got back from.", crate::trash::bin_name()), color::FAINT);
                if let Some(name) = uninstall {
                    state.mods.ask_next = Some((name.clone(), vec![name], None));
                }
            }
            state.mods.extent = Some((first, rows.y));
        });
    }

    fn draw_browse(&mut self, ui: &mut Ui, cx: &Cx, content: Rect, keys: NavInput) {
        let s = cx.s;
        self.type_search(ui.ctx(), cx.time);
        // GameBanana is asked a moment after the last letter typed.
        if let Some(at) = self.mods.search_edited {
            let wait = SEARCH_AFTER - (cx.time - at);
            if wait <= 0.0 {
                self.search_now();
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
            }
        }
        if self.mods.typing {
            // The caret blinks.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let mut open = None;
        let mut install = None;
        let mut cancel = false;
        let mut uninstall: Option<(u64, String)> = None;
        // The page of the list (false) or of the search (true) to ask for.
        let mut next_page: Option<(bool, u32)> = None;
        let mut typing = self.mods.typing;
        let mut clear = false;
        self.scrolled_rows(ui, cx, content, "mods_browse", keys, |state, ui, rows| {
            clear_of_marker(rows);
            let first = rows.y;
            search_box(ui, cx, rows, &state.mods.search, &mut typing, &mut clear);
            let query = query_of(&state.mods.search);
            let ModsPage { list, found, pictures, installing, from_gamebanana, source, removing, .. } = &mut state.mods;
            let searching = query.chars().count() >= gamebanana::SEARCH_LEAST;
            let asked = found.as_ref().filter(|f| searching && f.query == query);
            let answered = asked.filter(|f| f.page > 0);
            if query.is_empty() && list.listed.is_empty() {
                if list.job.is_none() && (list.error.is_some() || list.page > 0) {
                    let said = match &list.error {
                        Some(error) => Check::Bad(format!("GameBanana could not be reached: {error}")),
                        None => Check::Warn("GameBanana lists no mods for the game.".into()),
                    };
                    rows.status(ui, cx, &said);
                    rows.space(4.0);
                    let rect = rows.row(ui, cx, 40.0);
                    let pressed = rows.keys().is_some_and(|k| k.select);
                    if widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(200.0 * s, rect.height())), Id::new("gamebanana_again"), "Try Again", Kind::Normal, true) || pressed {
                        next_page = Some((false, 1));
                    }
                } else {
                    rows.note(ui, cx, "Asking GameBanana...", color::FAINT);
                }
                state.mods.extent = Some((first, rows.y));
                return;
            }
            // What is shown: GameBanana's answer to the search; until it is in (and for fewer
            // letters than it answers to), the list's mods with the words in their names.
            let words: Vec<String> = query.to_lowercase().split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect();
            let shown: Vec<&Listed> = match answered {
                Some(f) => f.listed.iter().collect(),
                None => list.listed.iter().filter(|l| has_words(l, &words)).collect(),
            };
            if !query.is_empty() && answered.is_none() {
                if !searching {
                    rows.note(ui, cx, "Type 3 letters or more to search GameBanana. Until then, the list's mods with these letters in their names are shown.", color::FAINT);
                } else if let Some(error) = asked.and_then(|f| f.error.as_ref()) {
                    rows.status(ui, cx, &Check::Bad(format!("GameBanana could not search: {error}")));
                    let rect = rows.row(ui, cx, 40.0);
                    let pressed = rows.keys().is_some_and(|k| k.select);
                    if widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(200.0 * s, rect.height())), Id::new("gamebanana_search_again"), "Try Again", Kind::Normal, true) || pressed {
                        next_page = Some((true, 1));
                    }
                } else {
                    rows.note(ui, cx, "Searching GameBanana...", color::FAINT);
                }
            }
            if shown.is_empty() && !query.is_empty() && (answered.is_some() || !searching) {
                let said = if answered.is_some() { format!("GameBanana has no mods for the game that match \u{201c}{query}\u{201d}.") } else { format!("No mod in the list has \u{201c}{query}\u{201d} in its name.") };
                rows.status(ui, cx, &Check::Warn(said));
            }
            let busy = installing.is_some();
            for (i, one) in shown.iter().enumerate() {
                let rect = rows.row(ui, cx, LIST_ROW);
                let pressed = rows.keys().is_some_and(|k| k.select);
                let id = Id::new(("gamebanana_mod", one.id));
                let response = ui.interact(rect.expand2(vec2(12.0 * s, 3.0 * s)), id, Sense::click());
                if response.hovered() {
                    cx.hover_tick(id);
                }
                // The picture, as wide as a 16:9 one as tall as the row.
                let thumb = Rect::from_min_size(rect.min + vec2(2.0 * s, 3.0 * s), vec2(142.0 * s, 80.0 * s));
                let texture = one.thumbnail.as_deref().and_then(|url| pictures.get(url, *source)).cloned();
                let missing = one.thumbnail.as_deref().is_none_or(|url| pictures.failed(url));
                draw_picture(ui, cx, thumb, texture.as_ref(), true, missing);
                // Install, or how it is going and Cancel, or Installed and Uninstall, at the right.
                let side = Rect::from_min_size(pos2(rect.right() - 134.0 * s, rect.center().y - 20.0 * s), vec2(126.0 * s, 40.0 * s));
                let above = Rect::from_min_size(pos2(side.left(), rect.top() + 4.0 * s), vec2(side.width(), 26.0 * s));
                let below = Rect::from_min_size(pos2(side.left(), rect.top() + 34.0 * s), vec2(side.width(), 40.0 * s));
                let this_one = installing.as_ref().filter(|j| j.id == one.id);
                let removing_this = removing.as_ref().is_some_and(|r| r.id == Some(one.id));
                if let Some(job) = this_one {
                    let said = if job.stopping() {
                        "Cancelling...".to_string()
                    } else if job.unpacking {
                        "Unpacking...".to_string()
                    } else if job.size > 0 {
                        format!("{}%", job.done * 100 / job.size.max(1))
                    } else {
                        "Starting...".into()
                    };
                    widgets::centered_text(ui, cx, above, &said, SMALL * s, color::CHOSEN);
                    if widgets::button(ui, cx, below, Id::new(("gamebanana_cancel", one.id)), "Cancel", Kind::Normal, !job.stopping()) {
                        cx.sfx(Sfx::Back);
                        cancel = true;
                    }
                } else if from_gamebanana.contains_key(&one.id) {
                    widgets::centered_text(ui, cx, above, if removing_this { "Uninstalling..." } else { "Installed" }, SMALL * s, color::GOOD);
                    if widgets::button(ui, cx, below, Id::new(("gamebanana_uninstall", one.id)), "Uninstall", Kind::Normal, removing.is_none()) {
                        cx.sfx(Sfx::Select);
                        uninstall = Some((one.id, one.name.clone()));
                    }
                } else if widgets::button(ui, cx, side, Id::new(("gamebanana_install", one.id)), "Install", Kind::Normal, !busy) {
                    cx.sfx(Sfx::Select);
                    install = Some((*one).clone());
                }
                // What it is.
                let left = thumb.right() + 16.0 * s;
                let right = side.left() - 16.0 * s;
                let strip = |top: f32, height: f32| Rect::from_min_max(pos2(left, rect.top() + top * s), pos2(right, rect.top() + (top + height) * s));
                keep_as_written(cx, one, None);
                line(ui, cx, strip(4.0, 30.0), &one.name, TEXT * s, color::TEXT, CutKind::ElidedUnknown);
                let room = right - left;
                let kind = parts(cx, &[(format!("by {}", one.author), 3), (one.category.clone(), 2), (one.version.clone(), 1)], SMALL * s, room);
                line(ui, cx, strip(34.0, 24.0), &kind, SMALL * s, color::DIM, CutKind::ElidedUnknown);
                let numbers = [
                    (counted(one.likes, "like", "likes"), 2),
                    (counted(one.views, "view", "views"), 1),
                    (when(one.added, one.updated).unwrap_or_default(), 3),
                ];
                line(ui, cx, strip(58.0, 24.0), &parts(cx, &numbers, SMALL * s, room), SMALL * s, color::FAINT, CutKind::Elided);
                // A click on the buttons at the right (greyed out ones too) is theirs, not the
                // row's.
                let on_buttons = ui.ctx().pointer_interact_pos().is_some_and(|at| at.x >= side.left() - 8.0 * s);
                if (response.clicked() && !on_buttons) || pressed {
                    cx.sfx(Sfx::Select);
                    // (Row 0 is the search box.)
                    open = Some(((*one).clone(), i + 1));
                }
            }
            // The rest of the list shown, or of what the search found.
            let feed = match answered {
                Some(f) => Some((true, f)),
                None if query.is_empty() => Some((false, &*list)),
                None => None,
            };
            if let Some((of_search, feed)) = feed {
                if feed.more() && feed.job.is_none() && (feed.page >= PAGES_BY_THEMSELVES || feed.error.is_some()) {
                    rows.space(6.0);
                    if let Some(error) = &feed.error {
                        rows.status(ui, cx, &Check::Bad(format!("The rest of the list could not be had: {error}")));
                    }
                    let rect = rows.row(ui, cx, 40.0);
                    let pressed = rows.keys().is_some_and(|k| k.select);
                    let label = if feed.error.is_some() { "Try Again" } else { "More" };
                    if widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(200.0 * s, rect.height())), Id::new("gamebanana_next"), label, Kind::Normal, true) || pressed {
                        next_page = Some((of_search, feed.page + 1));
                    }
                } else if feed.job.is_some() {
                    rows.note(ui, cx, "Asking GameBanana for more...", color::FAINT);
                }
            }
            rows.space(8.0);
            rows.note(
                ui,
                cx,
                "Install downloads the mod from GameBanana, if GameBanana's own scan of it is clean, checks it, unpacks it into the mods folder and turns it on.",
                color::FAINT,
            );
            state.mods.extent = Some((first, rows.y));
        });
        if clear {
            self.mods.search.clear();
            self.mods.found = None;
            self.mods.search_edited = None;
            typing = false;
        }
        if typing && !self.mods.typing {
            // Typing starts on the box's row.
            self.row = 0;
        }
        self.mods.typing = typing;
        if let Some((of_search, page)) = next_page {
            let source = self.mods.source;
            let feed = if of_search { self.mods.found.as_mut() } else { Some(&mut self.mods.list) };
            if let Some(feed) = feed.filter(|f| f.job.is_none()) {
                feed.ask(source, page);
            }
        }
        if cancel {
            self.cancel_install();
        } else if let Some((id, name)) = uninstall {
            self.uninstall_gamebanana(id, &name);
        } else if let Some(listed) = install {
            self.install_mod(listed, None);
        } else if let Some((listed, row)) = open {
            self.open_mod(listed, row);
        }
    }

    fn draw_mod(&mut self, ui: &mut Ui, cx: &Cx, content: Rect, keys: NavInput) {
        let s = cx.s;
        let Some(id) = self.mods.open.as_ref().map(|o| o.listed.id) else {
            self.mods.view = View::Browse;
            return;
        };
        let mut install: Option<Option<File>> = None;
        let mut visit = false;
        let mut again = false;
        let mut back = false;
        let mut cancel = false;
        let mut uninstall = false;
        self.scrolled_rows(ui, cx, content, ("mods_mod", id), keys, |state, ui, rows| {
            clear_of_marker(rows);
            let first = rows.y;
            let ModsPage { open, profiles, profile_jobs, pictures, installing, results, from_gamebanana, source, turned_off, removing, page_column, install_row, .. } = &mut state.mods;
            let Some(open) = open.as_mut() else { return };
            let read = profiles.get(&id);
            let details = read.and_then(|d| d.as_ref().ok());
            let one = details.map(Details::listed).unwrap_or_else(|| open.listed.clone());
            keep_as_written(cx, &one, details);
            let busy = installing.is_some();
            let width = rows.width();

            // At the top: its picture, and what it is beside it.
            let picture_width = (width * 0.5).min(600.0 * s);
            let picture_height = picture_width * 9.0 / 16.0;
            let name_size = TEXT * 1.25 * s;
            let info_left = picture_width + 22.0 * s;
            let info_width = (width - info_left).max(40.0 * s);
            let name_lines = cx.theme.wrap(Face::Body, &one.name, name_size, info_width);
            let fact_size = SMALL * s;
            let mut facts: Vec<(String, CutKind)> = vec![(format!("by {}", one.author), CutKind::ElidedUnknown)];
            let version = if one.version.is_empty() { String::new() } else { format!("Version {}", one.version) };
            let kind = parts(cx, &[(one.category.clone(), 2), (version, 1)], fact_size, info_width);
            if !kind.is_empty() {
                facts.push((kind, CutKind::ElidedUnknown));
            }
            facts.extend(when(one.added, one.updated).map(|w| (w, CutKind::Elided)));
            let numbers = [
                (details.map(|d| format!("{} downloads", thousands(d.downloads))).unwrap_or_default(), 3),
                (counted(one.likes, "like", "likes"), 2),
                (counted(one.views, "view", "views"), 1),
            ];
            facts.push((parts(cx, &numbers, fact_size, info_width), CutKind::Elided));
            let summary = details.map(|d| cx.theme.wrap(Face::Body, &d.description, SMALL * s, info_width)).unwrap_or_default();
            let info_height = name_lines.len() as f32 * 30.0 + 6.0 + facts.len() as f32 * 23.0 + if summary.is_empty() { 0.0 } else { 8.0 + summary.len() as f32 * 20.0 };
            let header = rows.strip(info_height.max(picture_height / s));
            let picture_rect = Rect::from_min_size(header.min, vec2(picture_width, picture_height));
            let pictures_of_it: Vec<gamebanana::Picture> = details.map(|d| d.pictures.clone()).unwrap_or_default();
            open.picture = open.picture.min(pictures_of_it.len().saturating_sub(1));
            let large = pictures_of_it.get(open.picture).map(|p| p.large.clone()).or_else(|| one.thumbnail.clone());
            let texture = large.as_deref().and_then(|url| pictures.get(url, *source)).cloned();
            // While the large copy comes, the small one the list had.
            let texture = texture.or_else(|| one.thumbnail.as_deref().and_then(|url| pictures.get(url, *source)).cloned());
            let missing = large.as_deref().is_none_or(|url| pictures.failed(url));
            draw_picture(ui, cx, picture_rect, texture.as_ref(), false, missing);
            let mut y = header.top();
            let x = header.left() + info_left;
            for name_line in &name_lines {
                cx.theme.text(ui.painter(), Face::Body, pos2(x, y + 15.0 * s), Align2::LEFT_CENTER, name_line, name_size, color::TEXT);
                y += 30.0 * s;
            }
            y += 6.0 * s;
            for (fact, kind) in &facts {
                line(ui, cx, Rect::from_min_size(pos2(x, y), vec2(info_width, 22.0 * s)), fact, fact_size, color::DIM, *kind);
                y += 23.0 * s;
            }
            y += 8.0 * s;
            for summary_line in &summary {
                line(ui, cx, Rect::from_min_size(pos2(x, y), vec2(info_width, 20.0 * s)), summary_line, fact_size, color::TEXT, CutKind::ElidedUnknown);
                y += 20.0 * s;
            }

            // Its other pictures, small: the keys move along them, a click shows one large.
            if pictures_of_it.len() > 1 {
                let rect = rows.row(ui, cx, 62.0);
                if let Some(k) = rows.keys() {
                    if k.left && open.picture > 0 {
                        open.picture -= 1;
                        cx.sfx(Sfx::Select);
                    }
                    if k.right && open.picture + 1 < pictures_of_it.len() {
                        open.picture += 1;
                        cx.sfx(Sfx::Select);
                    }
                }
                let (w, gap) = (100.0 * s, 8.0 * s);
                let fit = (((rect.width() + gap) / (w + gap)) as usize).max(1);
                let start = open.picture.saturating_sub(fit / 2).min(pictures_of_it.len().saturating_sub(fit));
                for (n, picture) in pictures_of_it.iter().enumerate().skip(start).take(fit) {
                    let at = Rect::from_min_size(pos2(rect.left() + (n - start) as f32 * (w + gap), rect.top() + 3.0 * s), vec2(w, 56.0 * s));
                    let texture = pictures.get(&picture.small, *source).cloned();
                    draw_picture(ui, cx, at, texture.as_ref(), true, pictures.failed(&picture.small));
                    if n == open.picture {
                        ui.painter().rect_stroke(at.expand(2.0 * s), Rounding::same(9.0 * s), Stroke::new(3.0 * s, color::CHOSEN));
                    }
                    let thumb_id = Id::new(("gamebanana_picture", id, n));
                    if ui.interact(at, thumb_id, Sense::click()).clicked() {
                        open.picture = n;
                        cx.sfx(Sfx::Select);
                    }
                }
                let caption = pictures_of_it.get(open.picture).map(|p| p.caption.as_str()).unwrap_or("");
                let count = format!("Picture {} of {}", open.picture + 1, pictures_of_it.len());
                // (The author's caption is put in once the rest is said.)
                let said = if caption.is_empty() { count } else { cx.theme.say(&format!("{count}: \u{fffc}")).replace('\u{fffc}', caption) };
                if !caption.is_empty() {
                    cx.theme.words().keep(&said);
                }
                rows.note(ui, cx, &said, color::FAINT);
            }

            // Install, and its page on GameBanana.
            rows.space(4.0);
            let file = details.map(pick);
            let installed_file = from_gamebanana.get(&id).copied();
            let this_one = installing.as_ref().filter(|j| j.id == id);
            let removing_this = removing.as_ref().is_some_and(|r| r.id == Some(id));
            let index = rows.count;
            *install_row = index;
            let rect = rows.row(ui, cx, 44.0);
            let keys = rows.keys();
            // Beside Install: Cancel while it installs, Uninstall once it is installed. The
            // keys go between the two with Left and Right, as on the Controls page's rows.
            let second = if let Some(job) = this_one {
                Some(("gamebanana_cancel_page", "Cancel", !job.stopping()))
            } else if installed_file.is_some() {
                Some(("gamebanana_uninstall_page", if removing_this { "Uninstalling..." } else { "Uninstall" }, removing.is_none()))
            } else {
                None
            };
            let mut on_second = second.is_some() && *page_column == Some(index);
            if let (Some(k), Some(_)) = (keys, second) {
                if (k.right && !on_second) || (k.left && on_second) {
                    on_second = k.right;
                    cx.sfx(Sfx::Hover);
                }
            }
            if keys.is_some() {
                *page_column = on_second.then_some(index);
            }
            let pressed = keys.is_some_and(|k| k.select);
            let label = if this_one.is_some() {
                "Installing..."
            } else if installed_file.is_some() {
                "Install Again"
            } else {
                "Install"
            };
            let can = !busy && !removing_this && file.as_ref().is_none_or(Result::is_ok);
            let button = Rect::from_min_size(rect.min, vec2(260.0 * s, rect.height()));
            let kind = if keys.is_some() && on_second { Kind::Normal } else { Kind::Primary };
            if (widgets::button(ui, cx, button, Id::new(("gamebanana_install_page", id)), label, kind, can) || (pressed && !on_second && can)) && install.is_none() {
                cx.sfx(Sfx::Select);
                install = Some(file.as_ref().and_then(|f| f.as_ref().ok()).map(|f| (*f).clone()));
            }
            let mut beside_left = button.right() + 16.0 * s;
            if let Some((key, word, enabled)) = second {
                let other = Rect::from_min_size(pos2(beside_left, rect.top()), vec2(200.0 * s, rect.height()));
                let kind = if keys.is_some() && on_second { Kind::Primary } else { Kind::Normal };
                if widgets::button(ui, cx, other, Id::new((key, id)), word, kind, enabled) || (pressed && on_second && enabled) {
                    if this_one.is_some() {
                        cx.sfx(Sfx::Back);
                        cancel = true;
                    } else {
                        cx.sfx(Sfx::Select);
                        uninstall = true;
                    }
                }
                beside_left = other.right() + 16.0 * s;
            }
            let beside = Rect::from_min_max(pos2(beside_left, rect.top()), rect.max);
            if let Some(Ok(f)) = &file {
                if beside.width() > 48.0 * s {
                    line(ui, cx, beside, &parts(cx, &[(f.name.clone(), 2), (size_text(f.size), 1)], SMALL * s, beside.width()), SMALL * s, color::DIM, CutKind::ElidedUnknown);
                }
            }
            let rect = rows.row(ui, cx, 44.0);
            let pressed = rows.keys().is_some_and(|k| k.select);
            if widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(260.0 * s, rect.height())), Id::new(("gamebanana_visit", id)), "GameBanana Page", Kind::Normal, true) || pressed {
                cx.sfx(Sfx::Select);
                visit = true;
            }
            line(ui, cx, Rect::from_min_max(pos2(rect.left() + 276.0 * s, rect.top()), rect.max), "Opens in your browser", SMALL * s, color::FAINT, CutKind::Elided);
            let rect = rows.row(ui, cx, 44.0);
            let pressed = rows.keys().is_some_and(|k| k.select);
            if widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(260.0 * s, rect.height())), Id::new(("gamebanana_back", id)), "Back to the List", Kind::Quiet, true) || pressed {
                cx.sfx(Sfx::Back);
                back = true;
            }

            // How the install went, or why there is none.
            let said = if let Some(job) = this_one {
                Some(Check::Note(job.said()))
            } else if let Some(result) = results.get(&id) {
                Some(match result {
                    Ok(made) => {
                        let mut said = format!("Installed and turned on as {}: it plays from the game's next start.", made.join(", "));
                        if let Some(older) = turned_off.get(&id).filter(|o| !o.is_empty()) {
                            said += &format!(" What was installed of it before ({}) is turned off and kept in the mods folder: it can be turned on again under Installed.", older.join(", "));
                        }
                        Check::Good(said)
                    }
                    Err(e) => Check::Bad(e.clone()),
                })
            } else if let Some(Err(e)) = read {
                Some(Check::Bad(format!("GameBanana's page of it could not be read: {e}")))
            } else if let Some(Err(why)) = &file {
                Some(Check::Warn(why.clone()))
            } else if installed_file.is_some() {
                Some(Check::Good("Installed. Turn it on or off under Installed.".into()))
            } else if busy {
                Some(Check::Note("Another mod is being installed.".into()))
            } else {
                None
            };
            if let Some(check) = said {
                rows.space(2.0);
                rows.status(ui, cx, &check);
            }
            if matches!(read, Some(Err(_))) && !profile_jobs.contains_key(&id) {
                let rect = rows.row(ui, cx, 40.0);
                let pressed = rows.keys().is_some_and(|k| k.select);
                if widgets::button(ui, cx, Rect::from_min_size(rect.min, vec2(200.0 * s, rect.height())), Id::new(("gamebanana_reread", id)), "Try Again", Kind::Normal, true) || pressed {
                    again = true;
                }
            }

            let Some(details) = details else {
                if read.is_none() {
                    rows.space(6.0);
                    rows.note(ui, cx, "Reading its page on GameBanana...", color::FAINT);
                }
                state.mods.extent = Some((first, rows.y));
                return;
            };

            // Its files: the first that can be is the one Install takes; a click takes another.
            if !details.files.is_empty() {
                rows.space(6.0);
                rows.heading(ui, cx, "Files");
                for file in &details.files {
                    let rect = rows.row(ui, cx, 52.0);
                    let pressed = rows.keys().is_some_and(|k| k.select);
                    let refusal = file.refusal();
                    let file_id = Id::new(("gamebanana_file", file.id));
                    let response = ui.interact(rect.expand2(vec2(12.0 * s, 3.0 * s)), file_id, if refusal.is_none() && !busy && !removing_this { Sense::click() } else { Sense::hover() });
                    if response.hovered() {
                        cx.hover_tick(file_id);
                    }
                    let added = if file.added > 0 { date(file.added) } else { String::new() };
                    let facts = [(size_text(file.size), 3), (added, 2), (counted(file.downloads, "download", "downloads"), 1)];
                    let facts = parts(cx, &facts, SMALL * s, rect.width() * 0.45);
                    let facts_width = cx.theme.measure(Face::Body, &facts, SMALL * s);
                    let top = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + 28.0 * s));
                    cx.theme.text(ui.painter(), Face::Body, top.right_center() - vec2(8.0 * s, 0.0), Align2::RIGHT_CENTER, &facts, SMALL * s, color::DIM);
                    let name_room = Rect::from_min_max(top.min + vec2(8.0 * s, 0.0), pos2(top.right() - facts_width - 24.0 * s, top.bottom()));
                    line(ui, cx, name_room, &file.name, TEXT * s, if refusal.is_none() { color::TEXT } else { color::FAINT }, CutKind::ElidedUnknown);
                    let under = Rect::from_min_max(pos2(rect.left() + 8.0 * s, rect.top() + 28.0 * s), pos2(rect.right() - 8.0 * s, rect.bottom()));
                    let (note, tint) = match (&refusal, installed_file == Some(file.id)) {
                        (Some(why), _) => (format!("Not installed from here: {why}"), color::WARN),
                        (None, true) => ("Installed".to_string(), color::GOOD),
                        (None, false) if file.description.is_empty() => ("Install this one".to_string(), color::FAINT),
                        (None, false) => (file.description.clone(), color::FAINT),
                    };
                    line(ui, cx, under, &note, SMALL * s, tint, CutKind::ElidedUnknown);
                    if refusal.is_none() && !busy && !removing_this && (response.clicked() || pressed) && install.is_none() {
                        cx.sfx(Sfx::Select);
                        install = Some(Some(file.clone()));
                    }
                }
            }
            if !details.elsewhere.is_empty() {
                rows.space(4.0);
                rows.note(ui, cx, &format!("Also on {}: its GameBanana page has the links.", details.elsewhere.join(", ")), color::FAINT);
            }
            if !details.text.is_empty() {
                rows.space(6.0);
                rows.heading(ui, cx, "About");
                rows.note(ui, cx, &details.text, color::TEXT);
            }
            if !details.credits.is_empty() {
                rows.space(6.0);
                rows.heading(ui, cx, "Credits");
                for (group, names) in &details.credits {
                    let text = if group.is_empty() { names.join(", ") } else { format!("{group}: {}", names.join(", ")) };
                    cx.theme.words().keep(&text);
                    rows.note(ui, cx, &text, color::DIM);
                }
            }
            state.mods.extent = Some((first, rows.y));
        });
        let Some(listed) = self.mods.open.as_ref().map(|o| o.listed.clone()) else { return };
        if again {
            self.mods.profiles.remove(&id);
            self.ask_profile(id);
        }
        if cancel {
            self.cancel_install();
        }
        if uninstall {
            let name = self.mods.profiles.get(&id).and_then(|d| d.as_ref().ok()).map_or(listed.name.clone(), |d| d.name.clone());
            self.uninstall_gamebanana(id, &name);
        }
        if let Some(file) = install {
            let listed = self.mods.profiles.get(&id).and_then(|d| d.as_ref().ok()).map(Details::listed).unwrap_or(listed);
            self.install_mod(listed, file);
        }
        if visit && let Err(e) = (self.mods.source.open_link)(&gamebanana::page_url(id)) {
            eprintln!("[mods] the browser could not be opened: {e}");
            self.mods.status = "The browser could not be opened.".into();
        }
        if back {
            self.close_mod();
        }
    }
}

/// What the tests look at and set up.
#[cfg(test)]
impl ModsPage {
    /// The mod whose uninstall is asked about, and whether the question says it keeps a save.
    pub(crate) fn asking_uninstall(&self) -> Option<(&str, bool)> {
        self.ask.as_ref().map(|a| (a.name.as_str(), a.keeps_save))
    }

    /// What the panel's foot says now.
    pub(crate) fn foot_for_tests(&self) -> String {
        self.installing.as_ref().map(Installing::said).unwrap_or_else(|| self.status.clone())
    }

    /// The folders the question asks about.
    pub(crate) fn asked_folders(&self) -> Vec<String> {
        self.ask.as_ref().map(|a| a.folders.clone()).unwrap_or_default()
    }

    /// The row of a mod's page that has Install on it.
    pub(crate) fn install_row(&self) -> usize {
        self.install_row
    }

    /// Whether the keys are on the second button of a mod's page's Install row.
    pub(crate) fn on_second_button(&self) -> bool {
        self.page_column.is_some()
    }

    pub(crate) fn removing(&self) -> bool {
        self.removing.is_some()
    }

    /// Takes down the question about uninstalling a mod, unanswered.
    pub(crate) fn close_question_for_tests(&mut self) {
        self.ask = None;
    }

    /// The installed list's row whose Uninstall button the keys are on.
    pub(crate) fn uninstall_column(&self) -> Option<usize> {
        self.uninstall_column
    }

    /// What the panel's foot says.
    pub(crate) fn status_text(&self) -> &str {
        &self.status
    }

    /// GameBanana's list, and the pages of `details`, as if they had come.
    pub(crate) fn fill_for_tests(&mut self, listed: Vec<Listed>, details: Vec<Details>) {
        self.list = Feed { total: listed.len() as u64, page: 1, complete: true, listed, ..Feed::default() };
        for d in details {
            self.profiles.insert(d.id, Ok(d));
        }
    }

    pub(crate) fn result_of(&self, id: u64) -> Option<&Result<Vec<String>, String>> {
        self.results.get(&id)
    }

    pub(crate) fn installing(&self) -> bool {
        self.installing.is_some()
    }

    pub(crate) fn page_read(&self, id: u64) -> bool {
        self.profiles.get(&id).is_some_and(Result::is_ok)
    }

    /// How many pictures are in, as textures.
    pub(crate) fn pictures_in(&self) -> usize {
        self.pictures.shown.values().filter(|p| matches!(p, Shown::Ready(_))).count()
    }

    pub(crate) fn listed_count(&self) -> usize {
        self.list.listed.len()
    }

    pub(crate) fn list_failed(&self) -> bool {
        self.list.error.is_some() && self.list.job.is_none()
    }

    /// What the search box has, and the mods its search found (once in).
    pub(crate) fn search_text(&self) -> &str {
        &self.search
    }

    pub(crate) fn found_ids(&self) -> Option<Vec<u64>> {
        self.found.as_ref().filter(|f| f.page > 0).map(|f| f.listed.iter().map(|l| l.id).collect())
    }

    pub(crate) fn typing(&self) -> bool {
        self.typing
    }

    /// The search box as if `text` had been typed into it (the list's names searched only).
    pub(crate) fn search_for_tests(&mut self, text: &str) {
        self.search = text.to_string();
        self.found = None;
    }

    /// The mod whose page is open.
    pub(crate) fn open_id(&self) -> Option<u64> {
        self.open.as_ref().map(|o| o.listed.id)
    }
}

#[cfg(test)]
impl State {
    /// Asks whether to uninstall `name`, which is `folders`.
    pub(crate) fn ask_uninstall_of_for_tests(&mut self, name: &str, folders: &[&str]) {
        self.ask_uninstall_of(name.to_string(), folders.iter().map(|f| f.to_string()).collect(), None);
    }

    /// Cancel pressed on the install under way.
    pub(crate) fn cancel_for_tests(&mut self) {
        self.cancel_install();
    }

    /// No install under way (one pretended ends).
    pub(crate) fn stop_pretending_for_tests(&mut self) {
        self.mods.installing = None;
    }

    /// Opens mod `id`'s page, from the list.
    pub(crate) fn open_mod_for_tests(&mut self, id: u64) {
        let (row, listed) = self.mods.list.listed.iter().enumerate().find(|(_, l)| l.id == id).map(|(i, l)| (i + 1, l.clone())).expect("the mod is listed");
        self.open_mod(listed, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_turned_on_go_after_the_others() {
        let mut mods = vec!["a".to_string(), "b".to_string()];
        set_on(&mut mods, "c", true);
        set_on(&mut mods, "a", false);
        set_on(&mut mods, "b", true);
        assert_eq!(mods, ["c", "b"]);
    }

    #[test]
    fn numbers_sizes_and_dates_in_words() {
        assert_eq!(thousands(47_754), "47,754");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000_000), "1,000,000");
        assert_eq!(short_count(950), "950");
        assert_eq!(short_count(9_500), "9.5k");
        assert_eq!(short_count(47_754), "47k");
        assert_eq!(counted(1, "like", "likes"), "1 like");
        assert_eq!(counted(34, "like", "likes"), "34 likes");
        assert_eq!(size_text(9_579), "10 KB");
        assert_eq!(size_text(3_338_887), "3.2 MB");
        assert_eq!(size_text(128_401_502), "122 MB");
        assert_eq!(size_text(1_288_490_189), "1.20 GB");
        assert_eq!(megabytes(64 << 20, 128_401_502), "64");
        assert_eq!(date(0), "1 Jan 1970");
        assert_eq!(date(1_768_821_062), "19 Jan 2026");
        assert_eq!(date(951_782_400), "29 Feb 2000");
        assert_eq!(when(1_656_961_982, Some(1_768_821_062)).as_deref(), Some("Updated 19 Jan 2026"));
        assert_eq!(when(1_656_961_982, None).as_deref(), Some("Added 4 Jul 2022"));
    }

    #[test]
    fn a_mod_folder_keeps_where_it_came_from() {
        let dir = std::env::temp_dir().join(format!("sb4-mods-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_marker(&dir, 388863, &File { id: 961239, ..File::default() });
        assert_eq!(read_marker(&dir), Some((388863, 961239)));
        assert_eq!(read_marker(&dir.join("none")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_is_kept_no_larger_than_it_needs() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(2000, 1000, image::Rgba([10, 20, 30, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let picture = decode_picture(&png).unwrap();
        assert_eq!(picture.size, [1280, 640]);
        assert!(decode_picture(b"not a picture").is_err());
    }

    /// Talks to GameBanana: `cargo test -p sb4-launcher -- --ignored gamebanana_mod`.
    #[test]
    #[ignore = "downloads a mod from GameBanana"]
    fn a_gamebanana_mod_is_downloaded_and_installed() {
        let dir = std::env::temp_dir().join(format!("sb4-mods-gamebanana-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gamebanana::Page { listed, total, .. } = gamebanana::list(1).expect("the list");
        assert!(total > 0 && !listed.is_empty());
        let mut tried = Vec::new();
        // The smallest of the first page first.
        for one in &listed {
            match get(one, None, &dir, Source::default(), &|_| {}, &|| false) {
                Ok(made) => {
                    eprintln!("installed {} ({}) as {made:?}", one.name, one.id);
                    for name in &made {
                        let riivolution = std::fs::read_dir(dir.join(name)).unwrap().flatten().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("riivolution"));
                        assert!(riivolution, "{name} has no riivolution folder");
                        assert_eq!(read_marker(&dir.join(name)).map(|(m, _)| m), Some(one.id));
                    }
                    assert_eq!(folders(&dir), made);
                    let _ = std::fs::remove_dir_all(&dir);
                    return;
                }
                Err(e) => tried.push(format!("{}: {e}", one.name)),
            }
        }
        panic!("no mod of the first page installed: {tried:#?}");
    }

    #[test]
    fn the_folders_are_the_mods() {
        let dir = std::env::temp_dir().join(format!("sb4-mods-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for name in ["Luigi", ".downloads", "beta"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("readme.txt"), "").unwrap();
        assert_eq!(folders(&dir), ["beta", "Luigi"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
