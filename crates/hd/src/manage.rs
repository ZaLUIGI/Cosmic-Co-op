//! Looking after the HD texture pack of a checkout: what is there, what making it takes, and
//! taking it away again.
//!
//! The launcher's rows read [`inspect`] and [`takes`] to say what is there and what a build asks
//! of the PC before it starts, and [`uninstall`] removes the pack. Everything here stays inside
//! `hd/` of the checkout and never goes through a link: a folder of the player's own (their
//! texture pack, their texture dumps) is nowhere near it, and a link in `hd/` is taken away as a
//! link, never followed.

use crate::choices::{Choices, Part};
use std::path::{Path, PathBuf};

/// The room a pack takes on the drive when it is whole, in gigabytes: a whole recipe 8 pack of
/// the North American version is 1.31 GB, and the version's own textures of Europe, Japan and
/// Asia add 0.07 to 0.13 GB each (measured, see PLAN.md, "HD texture pack"). With the margin for the
/// files the builder keeps beside it, 1.5; and with the maps of the surfaces for the path
/// tracer, which add a quarter (a 1.2 GB pack was 1.5 GB with them), 1.9. While a
/// pack is made anew beside a finished one both are on the drive, so that is the room asked
/// beyond what is there: the new one's. (`sb4 build` asks for it too.)
pub const PACK_ROOM_GB: f64 = 1.9;

/// The room the pack builder's own build takes, in gigabytes, while it has not been built: its
/// `tools/hd-pack/target` (a clean release build: 3.16 GB, 12 minutes) is by far the largest part
/// of making the pack for the first time; 3.3 with a margin. (Cargo's downloaded sources, which
/// the rest of the build shares, are not counted.)
pub const BUILDER_ROOM_GB: f64 = 3.3;

/// Where the built pack builder is in a checkout, if it has been built.
pub fn builder_in_checkout(checkout: &Path) -> PathBuf {
    checkout.join("tools").join("hd-pack").join("target").join("release").join(format!("sb4-hd-pack{}", std::env::consts::EXE_SUFFIX))
}

/// How many texels of the original textures a second the pack builder makes copies of, and the
/// seconds before it makes the first (starting the models), as a build's time is worked out
/// for the launcher to say before it starts. Measured on the Radeon RX 7900 XT, alone on the card
/// and with other programs' work on the processor: a version's own textures were made at 38,000
/// texels a second (Japan, Asia; 35 to 45 s to start), and Europe's, with the recipe 8 copies an
/// older pack lacked beside them, at 15,000. 20,000 and 90 s are between, so that the time said
/// is about what it takes and more than it takes when it is the version's own textures alone;
/// a slower card takes longer, so it is told as about.
pub const TEXELS_A_SECOND: f64 = 20_000.0;
pub const START_SECONDS: f64 = 90.0;

/// The bytes a copy takes in the pack for each texel of the original texture it was made from
/// (measured: 292 MB for the copies of Europe's, Japan's and Asia's own textures, 10.5 million
/// texels, 28 bytes a texel; a whole pack 22), with a margin, and a quarter more for the maps of
/// its surface.
pub const BYTES_A_TEXEL: f64 = 38.0;

/// The recipe the pack builder makes a pack with now (`RECIPE` of `sb4-hd-pack`, which has a
/// test that the two are the same). A finished pack of another recipe is still used by the game,
/// and is offered to be made again.
pub const PACK_RECIPE: u32 = 8;

/// The models a pack is made with, as `hd/models` holds them, with the size of each file (the
/// builder has the table of where each is fetched from and its checksum, and a test that these
/// are the files it uses).
pub const MODELS: &[(&str, u64)] =
    &[("4x-PBRify_UpscalerV4.safetensors", 139_793_020), ("4xHDcube3_500k.pth", 67_020_101), ("4xHDcube-Alpha.pth", 2_500_870), ("4xHDcubeDigital-A.pth", 67_020_037)];

/// The models' folder of a checkout: `<checkout>/hd/models`.
pub fn models_dir_in_checkout(checkout: &Path) -> PathBuf {
    checkout.join("hd").join("models")
}

/// The file the builder keeps how far it has got in, beside the pack's folder (not in it, as
/// the folder is renamed into place when it is finished). `pack` is the pack's folder or the
/// `.next` one beside it.
pub fn progress_file(pack: &Path) -> PathBuf {
    let name = pack.file_name().unwrap_or_default().to_string_lossy();
    let base = name.strip_suffix(".next").map_or_else(|| pack.to_path_buf(), |base| pack.with_file_name(base));
    crate::sibling(&base, "progress")
}

/// How far a build has got: textures done of all the textures there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub of: usize,
}

impl Progress {
    pub fn parse(text: &str) -> Option<Progress> {
        let (mut done, mut of) = (None, None);
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            match key.trim() {
                "done" => done = value.trim().parse().ok(),
                "of" => of = value.trim().parse().ok(),
                _ => {}
            }
        }
        Some(Progress { done: done?, of: of? })
    }

    pub fn to_text(self) -> String {
        format!("done = {}\nof = {}\n", self.done, self.of)
    }
}

/// Keeps how far the build has got, whole or not at all. A failure to keep it is not the build's
/// to stop for.
pub fn write_progress(pack: &Path, progress: Progress) {
    let path = progress_file(pack);
    let part = crate::sibling(&path, "part");
    if std::fs::write(&part, progress.to_text()).and_then(|()| std::fs::rename(&part, &path)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

/// How far the last build got, when it says.
pub fn read_progress(pack: &Path) -> Option<Progress> {
    Progress::parse(&std::fs::read_to_string(progress_file(pack)).ok()?)
}

/// A finished pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub textures: usize,
    pub bytes: u64,
    /// The recipe it was made with, as its `build.txt` says.
    pub recipe: Option<u32>,
    /// The versions of the game (game IDs) it holds the own textures of, as its manifest says; the
    /// North American one for a pack that does not say.
    pub versions: Vec<String>,
    /// A build that added to it, or brought it up to date where it is, was cut off (or is at work):
    /// it is used as it is, and not all done.
    pub adding: bool,
}

impl Finished {
    /// Made the way the builder makes a pack now.
    pub fn up_to_date(&self) -> bool {
        self.recipe == Some(PACK_RECIPE)
    }
}

/// A pack that was begun and not finished (broken off, or still being made).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partial {
    /// How far it got, when the builder said.
    pub progress: Option<Progress>,
    pub bytes: u64,
    /// Made by another version of the program: it is made again from the start.
    pub stale: bool,
}

/// What of the pack is in a checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inspection {
    pub finished: Option<Finished>,
    /// A pack begun: beside the finished one when there is one (it stays in use until the new
    /// one is whole), else in the pack's place.
    pub partial: Option<Partial>,
    /// The models the builder fetched, and how many bytes they are.
    pub models_bytes: u64,
}

impl Inspection {
    /// Nothing of a pack is there.
    pub fn is_absent(&self) -> bool {
        self.finished.is_none() && self.partial.is_none()
    }

    /// What taking the pack away would free, without the models.
    pub fn pack_bytes(&self) -> u64 {
        self.finished.as_ref().map_or(0, |f| f.bytes) + self.partial.as_ref().map_or(0, |p| p.bytes)
    }
}

/// The recipe a pack folder's `build.txt` names.
pub fn recipe_of(pack: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(pack.join(crate::BUILD_NOTE)).ok()?;
    text.lines().find_map(|line| line.strip_prefix("recipe = ")?.trim().parse().ok())
}

/// How many picture files a folder holds, and how many bytes the files the builder made in it
/// are (the player's own files there are not the pack's). Links are not followed.
pub fn measure(dir: &Path) -> (usize, u64) {
    let (mut files, mut bytes) = (0, 0);
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().is_ok_and(|kind| kind.is_file()) && is_builders(&name) {
            files += usize::from(name.ends_with(".dds") && !is_map(&name));
            bytes += entry.metadata().map_or(0, |m| m.len());
        }
    }
    (files, bytes)
}

/// Whether a folder holds anything a build made (pictures, or the builder's own note).
fn begun(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.any(|e| e.is_ok_and(|e| is_builders(&e.file_name().to_string_lossy()))))
}

/// What of the pack is in a checkout: the finished one, a begun one, and the models. Reads the
/// folder's files, so it is for a thread of its own.
pub fn inspect(checkout: &Path) -> Inspection {
    let pack = crate::pack_dir_in_checkout(checkout);
    let next = crate::sibling(&pack, "next");
    let finished = crate::read_manifest(&pack).map(|manifest| Finished { textures: manifest.textures, bytes: measure(&pack).1, recipe: recipe_of(&pack), versions: manifest.made_for(), adding: pack.join(ADDING_NOTE).is_file() });
    // A new pack is made beside a finished one; with none, the begun one is in the pack's place.
    let beginning = if finished.is_some() { next } else { pack.clone() };
    let partial = begun(&beginning).then(|| {
        let manifest_of_other_version = finished.is_none() && beginning.join(crate::MANIFEST).is_file();
        Partial { progress: read_progress(&pack), bytes: measure(&beginning).1, stale: manifest_of_other_version }
    });
    let models = models_dir_in_checkout(checkout);
    let models_bytes = MODELS.iter().filter_map(|(file, _)| std::fs::symlink_metadata(models.join(file)).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
    Inspection { finished, partial, models_bytes }
}

/// What making the pack asks of the PC.
#[derive(Clone, Debug, PartialEq)]
pub struct Takes {
    /// The room the drive must have free, in gigabytes: the pack, less what a begun one holds
    /// already.
    pub room_gb: f64,
    /// The models that are not on the drive yet: file and bytes. They are downloaded.
    pub downloads: Vec<(&'static str, u64)>,
}

impl Takes {
    pub fn download_bytes(&self) -> u64 {
        self.downloads.iter().map(|(_, bytes)| bytes).sum()
    }
}

/// What a finished pack lacks of one version's own textures (see [`parse_missing`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lack {
    /// The version's game ID.
    pub game_id: String,
    /// How many textures a build from its files would make; not known when only the pack's
    /// manifest was read (the builder tells it).
    pub textures: Option<usize>,
    /// Their texels, in the originals.
    pub texels: Option<u64>,
}

/// Reads what `sb4-hd-pack missing` prints: `missing 165 of 3682 textures, 4.63 M texels, SB4P01`.
pub fn parse_missing(output: &str) -> Option<(usize, u64, String)> {
    let line = output.lines().find_map(|line| line.trim().strip_prefix("missing "))?;
    let (count, rest) = line.split_once(" of ")?;
    let (_, rest) = rest.split_once(" textures, ")?;
    let (texels, id) = rest.split_once(" M texels, ")?;
    Some((count.trim().parse().ok()?, (texels.trim().parse::<f64>().ok()? * 1e6).round() as u64, id.trim().to_string()))
}

/// What a finished pack that is of the recipe the builder makes now lacks of the version of the
/// files in `extracted` (of game ID `game_id`): asks the built pack builder, which reads the
/// files and compares them with the pack (a few seconds). When the builder has not been built,
/// or says nothing, the pack's manifest alone: a version it was not made for lacks something,
/// how much is not known. `None` when nothing is lacking.
pub fn lacking(checkout: &Path, extracted: &Path, game_id: &str, finished: &Finished) -> Option<Lack> {
    let builder = builder_in_checkout(checkout);
    if builder.is_file() { lacking_with(&builder, checkout, extracted, game_id, finished) } else { lacking_by_manifest(game_id, finished) }
}

/// [`lacking`] with the program that answers (`program missing <files> --pack <pack>`) given.
pub fn lacking_with(program: &Path, checkout: &Path, extracted: &Path, game_id: &str, finished: &Finished) -> Option<Lack> {
    told_lacking(program, checkout, extracted).unwrap_or_else(|| lacking_by_manifest(game_id, finished))
}

/// What `program` itself says is lacking; `None` when it says nothing.
pub fn told_lacking(program: &Path, checkout: &Path, extracted: &Path) -> Option<Option<Lack>> {
    let mut command = std::process::Command::new(program);
    command.arg("missing").arg(extracted).arg("--pack").arg(crate::pack_dir_in_checkout(checkout)).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000 | 0x0000_4000);
    }
    let out = command.output().ok().filter(|out| out.status.success())?;
    let (count, texels, id) = parse_missing(&String::from_utf8_lossy(&out.stdout))?;
    Some((count > 0).then_some(Lack { game_id: id, textures: Some(count), texels: Some(texels) }))
}

/// What is lacking by the pack's list alone (see [`lacking`]).
pub fn lacking_by_manifest(game_id: &str, finished: &Finished) -> Option<Lack> {
    (!finished.versions.iter().any(|id| id == game_id)).then(|| Lack { game_id: game_id.to_string(), textures: None, texels: None })
}

/// What making (or finishing) the pack takes, given what is there.
pub fn takes(checkout: &Path, there: &Inspection) -> Takes {
    if there.partial.is_none() && there.finished.as_ref().is_some_and(|f| f.adding) {
        // (How much is left to add is not known; it is little beside a pack.)
        return takes_adding(checkout, 0);
    }
    let held = there.partial.as_ref().map_or(0.0, |p| p.bytes as f64 / 1e9);
    room(checkout, (PACK_ROOM_GB - held).max(0.2))
}

/// What adding the textures of one more version to a finished pack takes: `texels` of original
/// textures to make copies of. The time is for the caller to work out ([`adding_seconds`]).
pub fn takes_adding(checkout: &Path, texels: u64) -> Takes {
    room(checkout, texels as f64 * BYTES_A_TEXEL / 1e9 + 0.05)
}

/// A pack's room, `pack_gb`, with the models still to be downloaded and the builder still to be
/// built.
fn room(checkout: &Path, pack_gb: f64) -> Takes {
    let models = models_dir_in_checkout(checkout);
    let downloads: Vec<(&'static str, u64)> =
        MODELS.iter().filter(|(file, size)| !std::fs::metadata(models.join(file)).is_ok_and(|m| m.is_file() && m.len() == *size)).copied().collect();
    let download_gb = downloads.iter().map(|(_, bytes)| *bytes as f64).sum::<f64>() / 1e9;
    let builder_gb = if builder_in_checkout(checkout).is_file() { 0.0 } else { BUILDER_ROOM_GB };
    Takes { room_gb: pack_gb + download_gb + builder_gb, downloads }
}

/// The seconds making copies of `texels` of original textures takes, starting the models
/// included.
pub fn adding_seconds(texels: u64) -> u64 {
    (START_SECONDS + texels as f64 / TEXELS_A_SECOND).round() as u64
}

/// Where the finished pack is moved to while the new one takes its place.
pub fn old_dir(pack: &Path) -> PathBuf {
    crate::sibling(pack, "old")
}

/// Puts a finished `<pack>.next` in the place of `pack`, and finishes or repairs what a build
/// that was killed in the middle of that left. Returns what is in the way when the new pack must
/// wait: a running game or launcher with a file of the old one open refuses the rename, and the
/// next build tries again before anything else, without making anything again.
/// The steps are: `pack` becomes `<pack>.old`, `<pack>.next` becomes `pack`, `<pack>.old` is
/// deleted. Cut off after the first, `pack` is missing and the old pack and the finished new one
/// are both there: this puts the new one in place. Cut off after the second, `pack` is the new
/// one and the old one is deleted. The old pack is not deleted before the new one is in place.
pub fn settle(pack: &Path) -> Result<Option<String>, String> {
    settle_with(pack, &|from, to| std::fs::rename(from, to))
}

pub fn settle_with(pack: &Path, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<Option<String>, String> {
    let (next, old) = (crate::sibling(pack, "next"), old_dir(pack));
    let next_done = crate::is_complete(&next);
    if !pack.exists() && old.exists() && !next_done {
        rename(&old, pack).map_err(|e| format!("{}: {e}", old.display()))?;
    }
    if next_done {
        return swap_with(pack, rename);
    }
    if pack.exists() && old.exists() {
        // What is left of the old pack after a swap.
        if let Err(e) = delete_old(&old, pack) {
            eprintln!("[hd-pack] could not delete {}: {e}; the next build will", old.display());
        }
    }
    Ok(None)
}

/// Deletes what is left of an old pack at `old`, now that another is in place at `pack`: the files
/// the builder made. What the player kept in the folder (notes, pictures of their own) goes over
/// into the pack in place; where that has something of the same name, it stays, out of the way of
/// the next swap, in a folder beside it (`pack.kept-1`).
fn delete_old(old: &Path, pack: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(old)?.file_type().is_symlink() {
        return if delete_link(old) { Ok(()) } else { Err(std::io::Error::other("the link could not be removed")) };
    }
    let theirs = |entry: &std::fs::DirEntry| !entry.file_type().is_ok_and(|kind| kind.is_file()) || !is_builders(&entry.file_name().to_string_lossy());
    let mut stay = false;
    for entry in std::fs::read_dir(old)?.flatten().filter(theirs) {
        let to = pack.join(entry.file_name());
        stay |= std::fs::symlink_metadata(&to).is_ok() || std::fs::rename(entry.path(), &to).is_err();
    }
    let (mut freed, mut stuck) = (0, 0);
    delete_below(old, &mut freed, &mut stuck);
    match std::fs::remove_dir(old) {
        Err(_) if stay && stuck == 0 => {
            let kept = (1..).map(|n| crate::sibling(pack, &format!("kept-{n}"))).find(|place| !place.exists()).expect("a free name");
            std::fs::rename(old, &kept)?;
            eprintln!("[hd-pack] files of your own that were in {} are in {}", old.display(), kept.display());
            Ok(())
        }
        done => done,
    }
}

fn swap_with(pack: &Path, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<Option<String>, String> {
    let (next, old) = (crate::sibling(pack, "next"), old_dir(pack));
    let waiting = |why: &dyn std::fmt::Display| {
        Ok(Some(format!(
            "the new HD texture pack is finished in {} but cannot take the place of {} yet ({why}); close the game and the launcher and build again, \
             which puts it in place without making anything again",
            next.display(),
            pack.display()
        )))
    };
    if pack.exists() {
        // Whatever is at `.old` while `pack` is there is left over from before.
        if old.exists() {
            if let Err(e) = delete_old(&old, pack) {
                return waiting(&e);
            }
        }
        if let Err(e) = rename(pack, &old) {
            return waiting(&e);
        }
    }
    if let Err(e) = rename(&next, pack) {
        // The old one back; if that fails too, the next build finds it at `.old` and puts the new one in place.
        let _ = rename(&old, pack);
        return waiting(&e);
    }
    if old.exists() {
        if let Err(e) = delete_old(&old, pack) {
            eprintln!("[hd-pack] could not delete {}: {e}; the next build will", old.display());
        }
    }
    Ok(None)
}

/// Finishes a swap of the pack that was cut off (the power went, the program was ended) between
/// `pack` becoming `pack.old` and `pack.next` becoming `pack`, so that the pack there is and
/// the rows that tell about it are not a missing one: a launcher that looks at the folders puts
/// it right first (a build does the same at its start). Does nothing while a build holds the
/// pack's lock, or when no swap is under way. What stands in the way (a program with a file of the
/// old pack open), in words, when it does.
pub fn finish_swap(checkout: &Path) -> Option<String> {
    let pack = crate::pack_dir_in_checkout(checkout);
    let (next, old) = (crate::sibling(&pack, "next"), old_dir(&pack));
    if !old.exists() && !crate::is_complete(&next) {
        return None;
    }
    let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(crate::sibling(&pack, "lock")).ok()?;
    lock.try_lock().ok()?;
    let lock = Held(lock);
    let said = settle(&pack);
    drop(lock);
    match said {
        Ok(waiting) => waiting,
        Err(why) => Some(why),
    }
}

/// The pack's lock, held by this program until it is dropped. It is let go by word, not only by
/// closing the file: on Linux and macOS a program that another thread is starting at that moment has
/// a copy of every open file until it is under way, and would keep the lock that much longer.
struct Held(std::fs::File);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Ends this program when its standard input is closed, saying `why`: for a build that the
/// launcher starts with a pipe on its input, which the system closes when the launcher ends,
/// however abruptly, so that the build does not go on as a program nobody sees. (A program
/// given no pipe has its input at its end at once, and this is for the one that asks for it.)
pub fn exit_when_stdin_closes(why: &'static str) {
    let _ = std::thread::Builder::new().name("watch-stdin".into()).spawn(move || {
        use std::io::Read;
        let mut sink = [0u8; 64];
        let mut stdin = std::io::stdin();
        while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
        eprintln!("[hd-pack] {why}: ending");
        std::process::exit(3);
    });
}

/// What taking the pack away did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// Bytes freed: the pack, what was left of an unfinished one, and the models when asked.
    pub bytes: u64,
    /// Of those, the models'.
    pub models_bytes: u64,
    /// Files that could not be deleted now because a program has them open (the game, say). The
    /// pack no longer counts as one; they go with the next removal or the next build.
    pub left_in_use: usize,
    /// Why the choice that updates keep it away could not be kept, when so.
    pub choice_error: Option<String>,
}

/// The folders a removal takes, in `hd/`: the pack, a pack being made beside it, one being put in
/// its place, one set aside by an earlier removal.
fn pack_folders(checkout: &Path) -> Vec<PathBuf> {
    let pack = crate::pack_dir_in_checkout(checkout);
    ["removing", "next", "old"].iter().map(|suffix| crate::sibling(&pack, suffix)).chain([pack.clone()]).collect()
}

/// Deletes one file, even a read-only one; false when it could not be. A program that looks
/// at a file for a moment (the game reading a texture, a virus scanner) can make a delete fail
/// once, so a few more tries are made.
fn delete_file(path: &Path) -> bool {
    for attempt in 0..4 {
        match std::fs::remove_file(path) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => {}
        }
        if let Ok(meta) = std::fs::metadata(path) {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(path, permissions);
        }
        if attempt < 3 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
    }
    false
}

/// Takes away a link as a link: what it points at is not touched. A link to a folder is a folder
/// to Windows' `remove_dir` and a file to Unix's `remove_file`; either is tried.
fn delete_link(path: &Path) -> bool {
    std::fs::remove_file(path).is_ok() || std::fs::remove_dir(path).is_ok()
}

/// The name of the list the builder keeps of how each copy was made, in the pack's folder.
pub const MADE_NOTE: &str = "made.txt";

/// The name of the note that says a build is adding to the pack: there until all it does is done, so
/// that one cut off in its last steps, with a copy of every texture there, is not taken for finished.
pub const ADDING_NOTE: &str = "adding.txt";

/// Whether a file in the pack's folder is one the builder makes: a copy (a sixteen-digit key and
/// `.dds`), the marker beside one (`.original`), the maps of a copy's surface for the path tracer
/// (`.n.dds` and `.m.dds` after the key, see [`crate::materials`]) with the list of them, and its
/// notes; each with `.tmp` while it is written. Anything else there is the player's own and stays, as
/// the builder itself leaves it.
pub fn is_builders(name: &str) -> bool {
    let name = name.strip_suffix(".tmp").unwrap_or(name);
    let keyed = |stem: &str| stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let stem = name.strip_suffix(".dds").map(|stem| stem.strip_suffix(".n").or_else(|| stem.strip_suffix(".m")).unwrap_or(stem));
    let stem = stem.or_else(|| name.strip_suffix(".original"));
    stem.is_some_and(keyed) || [crate::MANIFEST, crate::BUILD_NOTE, MADE_NOTE, ADDING_NOTE, crate::materials::INDEX].contains(&name)
}

/// Whether a file of the builder's is a map of a copy's surface, not a copy.
fn is_map(name: &str) -> bool {
    name.ends_with(".n.dds") || name.ends_with(".m.dds")
}

/// Deletes the files the builder made in `dir` (a folder of the pack's has no folders in it, and
/// a link or a folder in it is the player's), counting the bytes freed and the files that stay.
fn delete_below(dir: &Path, freed: &mut u64, stuck: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) || !is_builders(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let size = entry.metadata().map_or(0, |m| m.len());
        if delete_file(&path) {
            *freed += size;
        } else {
            *stuck += 1;
        }
    }
}

/// Whether everything in `dir` is the builder's, so that the folder can be moved as a whole.
fn only_builders(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| entries.flatten().all(|e| e.file_type().is_ok_and(|kind| kind.is_file()) && is_builders(&e.file_name().to_string_lossy())))
}

/// Removes a folder of the pack's: first what makes it a finished pack (its manifest), so that
/// it stops being used at once even if files in it are held open, then the folder is moved out
/// of the pack's place when it can be, then every file. Returns the bytes freed and the files
/// left.
fn remove_pack_folder(dir: &Path) -> (u64, usize) {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return (0, 0) };
    if meta.file_type().is_symlink() {
        return (0, usize::from(!delete_link(dir)));
    }
    if !meta.is_dir() {
        return (0, usize::from(!delete_file(dir)));
    }
    let _ = std::fs::remove_file(dir.join(crate::MANIFEST));
    let _ = std::fs::remove_file(dir.join(crate::BUILD_NOTE));
    // Out of the way of the game and of a build, which look at the pack's own name (only a folder
    // with nothing of the player's in it: that stays where it is).
    let gone = if dir.extension().is_some_and(|e| e == "removing") { dir.to_path_buf() } else { crate::sibling(dir, "removing") };
    let target = if gone == dir || (only_builders(dir) && !gone.exists() && std::fs::rename(dir, &gone).is_ok()) { gone } else { dir.to_path_buf() };
    let (mut freed, mut stuck) = (0, 0);
    delete_below(&target, &mut freed, &mut stuck);
    // (Only when empty: a folder with the player's files in it stays.)
    if stuck == 0 {
        let _ = std::fs::remove_dir(&target);
    }
    (freed, stuck)
}

/// Removes what was set aside by an earlier removal, and could not go then.
pub fn sweep(checkout: &Path) {
    let Ok(entries) = std::fs::read_dir(checkout.join("hd")) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("pack.") && name.ends_with(".removing") {
            remove_pack_folder(&entry.path());
        }
    }
}

/// Takes the pack away: the finished one, what is left of an unfinished one, and with `models`
/// the models too (only the files the builder fetches; anything else in `hd/models` is left).
/// Sets the choice so that an update does not make the pack again. Nothing outside `hd/` of the
/// checkout is touched, and a link in it is removed, not followed.
///
/// A file a program has open (the game reading its textures) is not a reason to stop: the pack
/// stops counting as a pack first, and what could not be deleted is counted in the answer.
/// Fails, changing nothing, while a build holds the pack's lock.
pub fn uninstall(checkout: &Path, models: bool) -> Result<Removed, String> {
    let hd = checkout.join("hd");
    match std::fs::symlink_metadata(&hd) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => return Err(format!("{} is not a plain folder, so nothing in it is removed", hd.display())),
        Err(_) => return Ok(Removed::default()),
    }
    let pack = crate::pack_dir_in_checkout(checkout);
    // A build at work holds the lock for as long as it runs; nothing is removed under it. (Made
    // here when it is not there yet, so that a build that starts meanwhile finds it held.)
    let lock_path = crate::sibling(&pack, "lock");
    let lock = match std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&lock_path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => Some(Held(file)),
            Err(std::fs::TryLockError::WouldBlock) => return Err("A build of the HD texture pack is at work. Stop it first.".to_string()),
            Err(std::fs::TryLockError::Error(_)) => None,
        },
        Err(_) => None,
    };
    let mut removed = Removed::default();
    // The choice first, so that an update that starts meanwhile does not make the pack again.
    let mut choices = Choices::read(checkout);
    choices.set(Part::Hd, false);
    removed.choice_error = choices.write(checkout).err().map(|e| format!("Could not keep the choice in {}: {e}", Choices::path(checkout).display()));
    for folder in pack_folders(checkout) {
        let (freed, stuck) = remove_pack_folder(&folder);
        removed.bytes += freed;
        removed.left_in_use += stuck;
    }
    let _ = std::fs::remove_file(progress_file(&pack));
    if models {
        let dir = models_dir_in_checkout(checkout);
        let mut stuck = 0;
        for (file, _) in MODELS {
            for name in [file.to_string(), format!("{file}.part")] {
                let path = dir.join(&name);
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
                if meta.file_type().is_symlink() {
                    stuck += usize::from(!delete_link(&path));
                } else if meta.is_file() {
                    if delete_file(&path) {
                        removed.models_bytes += meta.len();
                    } else {
                        stuck += 1;
                    }
                }
            }
        }
        removed.bytes += removed.models_bytes;
        removed.left_in_use += stuck;
        // (Only when nothing else is in it.)
        let _ = std::fs::remove_dir(&dir);
    }
    drop(lock);
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turns between the tests that start a program and those that lock a pack: a program being
    /// started holds, until it runs, a copy of every file the test program has open, so a lock
    /// another test let go of a moment before can still be held by it, and a test that locks the
    /// same pack again finds a build "at work". The tests that lock go together; one that starts a
    /// program goes alone.
    static TURNS: std::sync::RwLock<()> = std::sync::RwLock::new(());

    fn locking() -> std::sync::RwLockReadGuard<'static, ()> {
        TURNS.read().unwrap_or_else(|e| e.into_inner())
    }

    fn starting_a_program() -> std::sync::RwLockWriteGuard<'static, ()> {
        TURNS.write().unwrap_or_else(|e| e.into_inner())
    }

    fn checkout(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-manage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("hd")).unwrap();
        dir
    }

    /// A link to a folder: a symbolic link, or on Windows, where making one may need a privilege,
    /// a junction. False where neither can be made.
    fn link(at: &Path, to: &Path) -> bool {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(to, at).is_ok();
        #[cfg(windows)]
        return std::os::windows::fs::symlink_dir(to, at).is_ok()
            || std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(to).output().is_ok_and(|out| out.status.success());
    }

    fn finished_pack(dir: &Path, files: usize, recipe: u32) {
        std::fs::create_dir_all(dir).unwrap();
        for i in 0..files {
            std::fs::write(dir.join(crate::file_name(i as u64)), vec![0u8; 1000]).unwrap();
        }
        std::fs::write(dir.join(crate::BUILD_NOTE), format!("version = {}\nrecipe = {recipe}\n", crate::PACK_VERSION)).unwrap();
        std::fs::write(dir.join(crate::MANIFEST), crate::Manifest { version: crate::PACK_VERSION, model: "m".into(), textures: files, versions: Vec::new() }.to_text()).unwrap();
    }

    #[test]
    fn what_is_there_is_told_from_the_folders() {
        let dir = checkout("inspect");
        let pack = crate::pack_dir_in_checkout(&dir);
        assert!(inspect(&dir).is_absent());
        // Begun in the pack's place.
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join(crate::file_name(1)), vec![0u8; 500]).unwrap();
        write_progress(&pack, Progress { done: 7, of: 40 });
        let there = inspect(&dir);
        assert_eq!(there.finished, None);
        assert_eq!(there.partial, Some(Partial { progress: Some(Progress { done: 7, of: 40 }), bytes: 500, stale: false }));
        // Finished, of an older recipe.
        std::fs::remove_dir_all(&pack).unwrap();
        finished_pack(&pack, 3, 7);
        let there = inspect(&dir);
        let finished = there.finished.clone().unwrap();
        assert_eq!((finished.textures, finished.recipe, finished.up_to_date()), (3, Some(7), false));
        assert!(finished.bytes >= 3000);
        assert_eq!(there.partial, None);
        // A new one begun beside it.
        let next = crate::sibling(&pack, "next");
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join(crate::BUILD_NOTE), b"x").unwrap();
        assert!(inspect(&dir).partial.is_some() && inspect(&dir).finished.is_some());
        // A pack of another layout is not a finished one.
        std::fs::remove_dir_all(&next).unwrap();
        std::fs::write(pack.join(crate::MANIFEST), "version = 1\nmodel = \"m\"\ntextures = 3\n").unwrap();
        let there = inspect(&dir);
        assert_eq!(there.finished, None);
        assert!(there.partial.is_some_and(|p| p.stale));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script that prints what `sb4-hd-pack missing` does, as a program of this system.
    fn fake_missing(dir: &Path, line: &str, exit: i32) -> PathBuf {
        let path = dir.join(if cfg!(windows) { "fake-missing.cmd" } else { "fake-missing.sh" });
        let text = if cfg!(windows) { format!("@echo off\r\necho {line}\r\nexit /b {exit}\r\n") } else { format!("#!/bin/sh\necho '{line}'\nexit {exit}\n") };
        std::fs::write(&path, text).unwrap();
        // (Elsewhere a script runs as a program only with its first line naming its shell and
        // with leave to run.)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn what_a_pack_lacks_of_a_version_is_read_from_the_builders_count() {
        let _turn = starting_a_program();
        assert_eq!(parse_missing("missing 165 of 3682 textures, 4.63 M texels, SB4P01\n"), Some((165, 4_630_000, "SB4P01".to_string())));
        assert_eq!(parse_missing("noise\nmissing 0 of 3553 textures, 0.00 M texels, SB4E01"), Some((0, 0, "SB4E01".to_string())));
        assert_eq!(parse_missing("error: no game files"), None);
        let dir = checkout("lacking");
        let finished = |versions: &[&str]| Finished { textures: 3, bytes: 1, recipe: Some(PACK_RECIPE), versions: versions.iter().map(|v| v.to_string()).collect(), adding: false };
        // With no builder built, the manifest's word: a version the pack was not made for lacks something (how many is not known)...
        let lack = lacking(&dir, Path::new("x"), "SB4P01", &finished(&["SB4E01"])).unwrap();
        assert_eq!((lack.game_id.as_str(), lack.textures, lack.texels), ("SB4P01", None, None));
        // ...and one it was made for lacks nothing.
        assert_eq!(lacking(&dir, Path::new("x"), "SB4P01", &finished(&["SB4E01", "SB4P01"])), None);
        // A builder that says how many is believed, whatever the manifest says.
        let builder = builder_in_checkout(&dir);
        std::fs::create_dir_all(builder.parent().unwrap()).unwrap();
        let script = fake_missing(&dir, "missing 114 of 3524 textures, 2.66 M texels, SB4J01", 0);
        let found = lacking_with(&script, &dir, Path::new("x"), "SB4J01", &finished(&["SB4E01", "SB4J01"])).unwrap();
        assert_eq!((found.textures, found.texels), (Some(114), Some(2_660_000)));
        let none = fake_missing(&dir, "missing 0 of 3553 textures, 0.00 M texels, SB4E01", 0);
        assert_eq!(lacking_with(&none, &dir, Path::new("x"), "SB4E01", &finished(&[])), None);
        // A builder that fails is not believed: the manifest is.
        let broken = fake_missing(&dir, "error: no game files", 1);
        assert_eq!(lacking_with(&broken, &dir, Path::new("x"), "SB4W01", &finished(&["SB4E01"])).map(|l| l.textures), Some(None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_players_own_files_go_over_into_the_pack_made_again() {
        let dir = checkout("own-swap");
        let pack = crate::pack_dir_in_checkout(&dir);
        let (next, old) = (crate::sibling(&pack, "next"), old_dir(&pack));
        let kept = |n: u32| crate::sibling(&pack, &format!("kept-{n}"));
        finished_pack(&pack, 3, PACK_RECIPE);
        std::fs::write(pack.join("notes.txt"), "mine").unwrap();
        std::fs::write(pack.join("0123456789abcdef.original.tmp"), "cut off").unwrap();
        std::fs::create_dir_all(pack.join("mine")).unwrap();
        std::fs::write(pack.join("mine").join("a.dds"), "mine").unwrap();
        finished_pack(&next, 5, PACK_RECIPE);
        assert_eq!(settle(&pack), Ok(None));
        assert!(!old.exists() && !next.exists() && !kept(1).exists());
        assert_eq!(inspect(&dir).finished.map(|f| f.textures), Some(5));
        assert_eq!(std::fs::read_to_string(pack.join("notes.txt")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(pack.join("mine").join("a.dds")).unwrap(), "mine");
        assert!(!pack.join("0123456789abcdef.original.tmp").exists());
        // The new one has something by the same name: neither is lost, and the next swap goes through.
        for n in 1..=2 {
            finished_pack(&next, 5 + n as usize, PACK_RECIPE);
            std::fs::write(next.join("notes.txt"), format!("newer {n}")).unwrap();
            assert_eq!(settle(&pack), Ok(None));
            assert!(!old.exists() && kept(n).join("notes.txt").is_file());
            assert_eq!(std::fs::read_to_string(pack.join("notes.txt")).unwrap(), format!("newer {n}"));
        }
        assert_eq!(std::fs::read_to_string(kept(1).join("notes.txt")).unwrap(), "mine");
        assert!(!only_builders(&kept(1)) && std::fs::read_dir(kept(1)).unwrap().count() == 1, "only what is theirs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_swap_cut_off_by_a_power_cut_is_finished_instead_of_offering_a_whole_build() {
        let _turn = locking();
        let dir = checkout("swap");
        let pack = crate::pack_dir_in_checkout(&dir);
        let (next, old) = (crate::sibling(&pack, "next"), old_dir(&pack));
        // The old pack moved aside, the new one finished beside it, and `hd/pack` is missing.
        finished_pack(&old, 3, PACK_RECIPE);
        finished_pack(&next, 5, PACK_RECIPE);
        let before = inspect(&dir);
        assert!(before.is_absent(), "as the rows saw it: not installed, and a whole build to offer");
        assert_eq!(finish_swap(&dir), None);
        let after = inspect(&dir);
        assert_eq!((after.finished.as_ref().map(|f| f.textures), after.partial), (Some(5), None));
        assert!(!old.exists() && !next.exists());
        // Cut off with the new pack not finished: the old one comes back.
        finished_pack(&old, 3, PACK_RECIPE);
        std::fs::remove_dir_all(&pack).unwrap();
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join(crate::file_name(1)), b"half").unwrap();
        assert_eq!(finish_swap(&dir), None);
        assert_eq!(inspect(&dir).finished.map(|f| f.textures), Some(3));
        assert!(next.exists(), "the half made pack is left to be gone on with");
        // Nothing under way: nothing is touched.
        std::fs::remove_dir_all(&next).unwrap();
        assert_eq!(finish_swap(&dir), None);
        assert_eq!(inspect(&dir).finished.map(|f| f.textures), Some(3));
        // While a build holds the lock it is left alone.
        finished_pack(&old, 1, PACK_RECIPE);
        std::fs::remove_dir_all(&pack).unwrap();
        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(crate::sibling(&pack, "lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(finish_swap(&dir), None);
        assert!(old.exists() && !pack.exists(), "a build at work does its own swap");
        drop(lock);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_builder_ends_when_its_input_is_closed() {
        // The test program starts itself again as the "builder", with a pipe for its input.
        if std::env::var_os("SB4_HD_LEASH_CHILD").is_some() {
            exit_when_stdin_closes("test");
            std::thread::sleep(std::time::Duration::from_secs(60));
            std::process::exit(9);
        }
        let _turn = starting_a_program();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "manage::tests::a_builder_ends_when_its_input_is_closed", "--nocapture"])
            .env("SB4_HD_LEASH_CHILD", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none(), "it goes on while the pipe is open");
        let started = std::time::Instant::now();
        drop(child.stdin.take());
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(3), "it ended by itself, saying why");
        assert!(started.elapsed().as_secs() < 20);
    }

    #[test]
    fn the_room_asked_for_is_what_was_measured() {
        let dir = checkout("room");
        let nothing = takes(&dir, &inspect(&dir));
        let models_gb = MODELS.iter().map(|(_, bytes)| *bytes as f64).sum::<f64>() / 1e9;
        // First time: the pack, the models and the builder's own build.
        assert!((nothing.room_gb - (PACK_ROOM_GB + models_gb + BUILDER_ROOM_GB)).abs() < 1e-9, "{}", nothing.room_gb);
        // The builder built: the pack and the models, which are still to be fetched.
        let builder = builder_in_checkout(&dir);
        std::fs::create_dir_all(builder.parent().unwrap()).unwrap();
        std::fs::write(&builder, b"x").unwrap();
        let built = takes(&dir, &inspect(&dir));
        assert!((built.room_gb - (PACK_ROOM_GB + models_gb)).abs() < 1e-9, "{}", built.room_gb);
        // Adding one version's textures is a small part of it, and its time a few minutes for a few million texels.
        let adding = takes_adding(&dir, 4_631_040);
        assert!(adding.room_gb - models_gb < 0.25, "{}", adding.room_gb);
        assert!((240..600).contains(&adding_seconds(4_631_040)), "{}", adding_seconds(4_631_040));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn making_it_takes_the_room_and_the_models_that_are_not_there() {
        let dir = checkout("takes");
        let empty = inspect(&dir);
        let all = takes(&dir, &empty);
        assert_eq!(all.downloads.len(), MODELS.len());
        assert_eq!(all.download_bytes(), MODELS.iter().map(|(_, bytes)| bytes).sum::<u64>());
        assert!(all.room_gb > PACK_ROOM_GB);
        // A model that is there whole is not fetched again; a cut-off one is.
        let models = models_dir_in_checkout(&dir);
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join(MODELS[2].0), vec![0u8; MODELS[2].1 as usize]).unwrap();
        std::fs::write(models.join(MODELS[0].0), b"cut off").unwrap();
        let some = takes(&dir, &inspect(&dir));
        assert_eq!(some.downloads.len(), MODELS.len() - 1);
        assert!(some.downloads.iter().all(|(file, _)| *file != MODELS[2].0));
        assert!(some.room_gb < all.room_gb);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn taking_it_away_leaves_the_players_own_things_and_the_other_kits() {
        let _turn = locking();
        let dir = checkout("uninstall");
        let pack = crate::pack_dir_in_checkout(&dir);
        finished_pack(&pack, 4, 8);
        let next = crate::sibling(&pack, "next");
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join(crate::file_name(9)), vec![0u8; 100]).unwrap();
        std::fs::write(next.join(crate::BUILD_NOTE), b"x").unwrap();
        write_progress(&pack, Progress { done: 1, of: 2 });
        let kits = dir.join("hd").join("kits").join("fsr");
        std::fs::create_dir_all(&kits).unwrap();
        std::fs::write(kits.join("kit.txt"), b"x").unwrap();
        let models = models_dir_in_checkout(&dir);
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join(MODELS[2].0), vec![0u8; 10]).unwrap();
        std::fs::write(models.join("mine.pth"), b"a model of the player's").unwrap();
        // Their own folders, beside the checkout's hd/ (never inside it).
        let theirs = dir.join("textures");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("tex1_64x64_abc_9.png"), b"x").unwrap();
        let mut choices = Choices::default();
        choices.set(Part::Hd, true);
        choices.set(Part::Fsr, true);
        choices.write(&dir).unwrap();

        let removed = uninstall(&dir, false).unwrap();
        assert_eq!(removed.left_in_use, 0);
        assert!(removed.bytes >= 4100, "{removed:?}");
        assert!(inspect(&dir).is_absent());
        assert!(!pack.exists() && !next.exists() && !progress_file(&pack).exists());
        assert!(!crate::sibling(&pack, "removing").exists());
        assert!(models.join(MODELS[2].0).is_file(), "the models stay unless asked");
        assert!(kits.join("kit.txt").is_file() && theirs.join("tex1_64x64_abc_9.png").is_file());
        let after = Choices::read(&dir);
        assert_eq!((after.hd, after.fsr), (Some(false), Some(true)), "updates are told not to bring it back; the rest is as it was");

        // With the models: only the files the builder fetches.
        let removed = uninstall(&dir, true).unwrap();
        assert_eq!(removed.models_bytes, 10);
        assert!(!models.join(MODELS[2].0).exists());
        assert!(models.join("mine.pth").is_file());
        // Nothing to remove is not an error.
        assert_eq!(uninstall(&dir, true).unwrap().bytes, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_is_taken_away_as_a_link_and_never_followed() {
        let _turn = locking();
        let dir = checkout("link");
        let elsewhere = std::env::temp_dir().join(format!("sb4-manage-elsewhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&elsewhere);
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.txt"), b"mine").unwrap();
        let pack = crate::pack_dir_in_checkout(&dir);
        let linked = link(&pack, &elsewhere);
        if linked {
            let removed = uninstall(&dir, false).unwrap();
            assert_eq!(removed.bytes, 0);
            assert!(!pack.exists());
            assert!(elsewhere.join("keep.txt").is_file(), "what the link pointed at is untouched");
        }
        // A link inside the pack is not the builder's: it and what it points at stay.
        finished_pack(&pack, 1, 8);
        let linked = link(&pack.join("inner"), &elsewhere);
        uninstall(&dir, false).unwrap();
        assert!(inspect(&dir).is_absent());
        if linked {
            assert!(elsewhere.join("keep.txt").is_file() && pack.join("inner").exists());
            let _ = std::fs::remove_dir(pack.join("inner"));
        }
        let _ = std::fs::remove_dir_all(&pack);
        // hd/ itself a link: nothing is removed through it.
        let _ = std::fs::remove_dir_all(dir.join("hd"));
        let linked = link(&dir.join("hd"), &elsewhere);
        if linked {
            assert!(uninstall(&dir, true).is_err());
            assert!(elsewhere.join("keep.txt").is_file());
            let _ = std::fs::remove_dir(dir.join("hd"));
        }
        let _ = std::fs::remove_dir_all(&elsewhere);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file another program holds open so that it cannot be deleted (the game does not: it
    /// reads a texture and lets go, in the way that allows deleting): the pack stops counting as
    /// one all the same, the file is counted, and a second removal takes it when it is let go.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_is_left_and_counted_and_the_pack_stops_counting_at_once() {
        let _turn = locking();
        use std::os::windows::fs::OpenOptionsExt;
        let dir = checkout("held");
        let pack = crate::pack_dir_in_checkout(&dir);
        finished_pack(&pack, 3, 8);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(pack.join(crate::file_name(1))).unwrap();
        let removed = uninstall(&dir, false).unwrap();
        assert_eq!(removed.left_in_use, 1, "{removed:?}");
        assert!(!crate::is_complete(&pack) && inspect(&dir).finished.is_none(), "it no longer counts as a pack");
        drop(held);
        let removed = uninstall(&dir, false).unwrap();
        assert_eq!(removed.left_in_use, 0);
        assert!(inspect(&dir).is_absent());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file opened the way the game opens its textures does not stop the delete.
    #[cfg(windows)]
    #[test]
    fn a_file_the_game_is_reading_does_not_stop_the_removal() {
        let _turn = locking();
        let dir = checkout("reading");
        let pack = crate::pack_dir_in_checkout(&dir);
        finished_pack(&pack, 3, 8);
        let reading = std::fs::File::open(pack.join(crate::file_name(1))).unwrap();
        let removed = uninstall(&dir, false).unwrap();
        assert_eq!(removed.left_in_use, 0, "{removed:?}");
        assert!(!crate::is_complete(&pack));
        drop(reading);
        sweep(&dir);
        assert!(inspect(&dir).is_absent());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The maps the builder makes beside its copies for the path tracer, and the list of them,
    /// are the builder's: they are no pictures of the pack's count, and go with the pack.
    #[test]
    fn the_maps_of_the_copies_are_the_builders_and_are_not_counted_as_pictures() {
        for name in ["0123456789abcdef.n.dds", "0123456789abcdef.m.dds", "0123456789abcdef.n.dds.tmp", "materials.txt", "materials.txt.tmp"] {
            assert!(is_builders(name), "{name}");
        }
        for name in ["0123456789abcdef.x.dds", "0123456789abcde.n.dds", "materials.txt.bak", "my.n.dds", "notes.txt"] {
            assert!(!is_builders(name), "{name}");
        }
        let dir = std::env::temp_dir().join(format!("sb4-hd-maps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in [("0123456789abcdef.dds", 100), ("0123456789abcdef.n.dds", 30), ("0123456789abcdef.m.dds", 20), ("materials.txt", 5)] {
            std::fs::write(dir.join(name), vec![0u8; bytes]).unwrap();
        }
        assert_eq!(measure(&dir), (1, 155));
        assert!(only_builders(&dir));
        assert_eq!(remove_pack_folder(&dir), (155, 0));
        assert!(!dir.exists() && !crate::sibling(&dir, "removing").exists());
    }

    /// Only what the builder made goes, also from a pack folder the player has put their own
    /// files in; the folder stays where it is, and a later sweep does not take them either.
    #[test]
    fn the_players_own_files_in_the_pack_folder_stay() {
        let _turn = locking();
        let dir = checkout("own");
        let pack = crate::pack_dir_in_checkout(&dir);
        finished_pack(&pack, 3, 8);
        std::fs::write(pack.join("made.txt"), b"x").unwrap();
        std::fs::write(pack.join(format!("{}.original", &crate::file_name(2)[..16])), b"x").unwrap();
        let own = ["notes.txt", "tex1_64x64_abc_9.dds", "0123456789abcdef.png", "0123456789abcdeg.dds"];
        for name in own {
            std::fs::write(pack.join(name), b"mine").unwrap();
        }
        std::fs::create_dir_all(pack.join("mine")).unwrap();
        std::fs::write(pack.join("mine").join("a.dds"), b"mine").unwrap();
        let removed = uninstall(&dir, false).unwrap();
        assert_eq!(removed.left_in_use, 0);
        let left: Vec<String> = std::fs::read_dir(&pack).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), own.len() + 1, "{left:?}");
        assert!(own.iter().all(|name| pack.join(name).is_file()) && pack.join("mine").join("a.dds").is_file());
        assert!(!crate::sibling(&pack, "removing").exists(), "their files are not moved either");
        assert!(inspect(&dir).is_absent() && !crate::is_complete(&pack));
        sweep(&dir);
        assert!(pack.join("notes.txt").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files that are read-only go, and a path past the 260 characters old Windows programs stop at
    /// is no hindrance.
    #[test]
    fn read_only_files_and_long_paths_are_no_hindrance() {
        let _turn = locking();
        let mut dir = checkout("long");
        for _ in 0..4 {
            dir = dir.join("a-folder-with-a-rather-long-name-to-pass-two-hundred-and-sixty-characters");
        }
        std::fs::create_dir_all(dir.join("hd")).unwrap();
        let pack = crate::pack_dir_in_checkout(&dir);
        finished_pack(&pack, 3, 8);
        for i in 0..2 {
            let path = pack.join(crate::file_name(i));
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            permissions.set_readonly(true);
            std::fs::set_permissions(&path, permissions).unwrap();
        }
        assert!(pack.join(crate::file_name(0)).to_string_lossy().len() > 260);
        let removed = uninstall(&dir, false).unwrap();
        assert_eq!((removed.left_in_use, removed.bytes >= 3000), (0, true), "{removed:?}");
        assert!(inspect(&dir).is_absent() && !pack.exists());
        let mut top = dir.clone();
        for _ in 0..4 {
            top = top.parent().unwrap().to_path_buf();
        }
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn a_build_at_work_is_not_taken_from_under() {
        let _turn = locking();
        let dir = checkout("locked");
        let pack = crate::pack_dir_in_checkout(&dir);
        finished_pack(&pack, 2, 8);
        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(crate::sibling(&pack, "lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(uninstall(&dir, true).unwrap_err().contains("at work"));
        assert!(crate::is_complete(&pack), "nothing was changed");
        drop(lock);
        assert!(uninstall(&dir, false).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_is_kept_beside_the_pack_whichever_folder_is_named() {
        let pack = Path::new("/x/hd/pack");
        assert_eq!(progress_file(pack), Path::new("/x/hd/pack.progress"));
        assert_eq!(progress_file(&crate::sibling(pack, "next")), Path::new("/x/hd/pack.progress"));
        assert_eq!(Progress::parse("done = 3\nof = 9\n"), Some(Progress { done: 3, of: 9 }));
        assert_eq!(Progress::parse("done = 3\n"), None);
    }
}
