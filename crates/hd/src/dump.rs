//! Writing the game's textures to files, for people who make texture packs: each texture once,
//! as a PNG named as a pack in the Dolphin emulator's format must name its file for it (see
//! [`crate::dolphin`]), so a picture painted over a dumped one and put in a pack folder under
//! the same name takes its place.
//!
//! The files are game data: the folder they go to is the player's, never the repository.
//!
//! The game is never held up by it and it never grows without end: pictures wait in memory for
//! the writing threads up to a limit, past which a texture is left out until the game reads it
//! anew (the game's side decodes a texture once, and again only once it has gone unused for a
//! while or its bytes changed); a run writes no more than a set number of files (a texture the game redraws every
//! frame has a new name each time); and the first file that cannot be written (a full disk, a
//! folder taken away) stops the dump for the run, said once.

use crate::community::write_png;
use crate::dolphin::TextureName;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

struct Job {
    file: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// How much a dump may hold and write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of pictures that may wait for the writing threads. A texture that would go over
    /// is left out this time, and written only if the game's side decodes it anew (after it
    /// has gone unused a while, or changed).
    pub waiting_bytes: usize,
    /// Files a run writes at most. The game's files hold under four thousand textures; a
    /// texture whose bytes keep changing would otherwise fill the disk a file at a time.
    pub files: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { waiting_bytes: 256 << 20, files: 20_000 }
    }
}

/// What the game's thread and the writing threads share.
#[derive(Default)]
struct Shared {
    waiting_bytes: AtomicUsize,
    queued: AtomicUsize,
    written: AtomicUsize,
    failed: AtomicUsize,
    left_out: AtomicUsize,
    /// The run has handed over as many files as it may: no more are taken, those handed over
    /// are still written.
    full: AtomicBool,
    /// A file could not be written: nothing more is taken or tried.
    broken: AtomicBool,
}

/// Writes textures to a folder on threads of its own. The thread that hands it a texture never
/// waits for the disk.
pub struct Dumper {
    folder: PathBuf,
    limits: Limits,
    /// The files there already, or on their way: by name, without the folder.
    known: Mutex<HashSet<String>>,
    jobs: Sender<Job>,
    shared: Arc<Shared>,
}

/// Threads writing files.
const THREADS: usize = 2;

impl Dumper {
    /// Dumps into `folder`, made if it is not there. A texture whose file is already there,
    /// in the folder or a folder inside it (a pack maker may sort them), is not written again.
    pub fn start(folder: &Path) -> std::io::Result<Arc<Dumper>> {
        Dumper::start_within(folder, Limits::default())
    }

    /// Dumps into the folder named for the version with game ID `game_id` in `base`, as Dolphin
    /// names the folder of a game's dump. A texture already dumped anywhere in `base` (by another
    /// version, or by an earlier game that dumped into `base` itself) is not written again: one
    /// texture is the same file whichever version shows it.
    pub fn start_for(base: &Path, game_id: &str) -> std::io::Result<Arc<Dumper>> {
        Dumper::start_within_known(&base.join(game_id), base, Limits::default())
    }

    /// The same for a version's folder as `Settings::texture_dump_dir_for` names it (the dump
    /// folder's, with the game ID): what is known is looked for in the folder it is in.
    pub fn start_in_version_folder(folder: &Path) -> std::io::Result<Arc<Dumper>> {
        Dumper::start_within_known(folder, folder.parent().unwrap_or(folder), Limits::default())
    }

    /// The same, with other limits than the usual.
    pub fn start_within(folder: &Path, limits: Limits) -> std::io::Result<Arc<Dumper>> {
        Dumper::start_within_known(folder, folder, limits)
    }

    /// Dumps into `folder`; the files in `known_in` (and the folders inside it) are there already.
    fn start_within_known(folder: &Path, known_in: &Path, limits: Limits) -> std::io::Result<Arc<Dumper>> {
        std::fs::create_dir_all(folder)?;
        let mut known = HashSet::new();
        list(known_in, 0, &mut known);
        let (jobs, queue) = channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        let shared = Arc::new(Shared::default());
        for i in 0..THREADS {
            let (queue, folder, shared) = (Arc::clone(&queue), folder.to_path_buf(), Arc::clone(&shared));
            std::thread::Builder::new().name(format!("texture-dump-{i}")).spawn(move || write_jobs(&queue, &folder, &shared))?;
        }
        Ok(Arc::new(Dumper { folder: folder.to_path_buf(), limits, known: Mutex::new(known), jobs, shared }))
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Files there before this run, and those handed over in it.
    pub fn known(&self) -> usize {
        self.known.lock().map_or(0, |known| known.len())
    }

    /// Files written in this run, and files that could not be written.
    pub fn counts(&self) -> (usize, usize) {
        (self.shared.written.load(Ordering::Relaxed), self.shared.failed.load(Ordering::Relaxed))
    }

    /// Pictures left out because too much was waiting to be written (they are written if the
    /// game's side decodes their textures anew).
    pub fn left_out(&self) -> usize {
        self.shared.left_out.load(Ordering::Relaxed)
    }

    /// The dump has stopped for this run: a file could not be written, or the run has written
    /// as many files as it may.
    pub fn stopped(&self) -> bool {
        self.shared.full.load(Ordering::Relaxed) || self.shared.broken.load(Ordering::Relaxed)
    }

    /// Dumps a texture, unless it has been: `rgba` holds its `levels` mip levels back to back,
    /// the first `width` by `height`. The largest level is written; the smaller ones too when
    /// they are painted (`arbitrary_mips`: not plain smaller copies), named `_arb` and
    /// `_mip<n>` as Dolphin names them. Returns at once: the writing is another thread's.
    pub fn texture(&self, name: &TextureName, width: u32, height: u32, levels: u32, arbitrary_mips: bool, rgba: &[u8]) {
        if self.stopped() {
            return;
        }
        let mut at = 0usize;
        for level in 0..if arbitrary_mips { levels.max(1) } else { 1 } {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let size = w as usize * h as usize * 4;
            let Some(texels) = rgba.get(at..at + size) else { return };
            at += size;
            // Each file by itself, as Dolphin does: a level that was deleted is written again.
            let file = name.dump_file(level, arbitrary_mips);
            let Ok(mut known) = self.known.lock() else { return };
            if known.contains(&file) {
                continue;
            }
            if self.shared.queued.load(Ordering::Relaxed) >= self.limits.files {
                if !self.shared.full.swap(true, Ordering::Relaxed) {
                    let _ = writeln!(
                        std::io::stderr(),
                        "[textures] the texture dump has written {} files in this run and stops here: the game keeps making new textures (one it redraws every frame is a new file each time). Start the game again to go on.",
                        self.limits.files
                    );
                }
                return;
            }
            // Too much waiting for the disk: this one is left out unless it is decoded anew.
            if self.shared.waiting_bytes.load(Ordering::Relaxed) + size > self.limits.waiting_bytes {
                if self.shared.left_out.fetch_add(1, Ordering::Relaxed) == 0 {
                    let _ = writeln!(std::io::stderr(), "[textures] textures come faster than they can be written: some are left out of the dump (a texture is offered again only once the game reads it anew)");
                }
                continue;
            }
            known.insert(file.clone());
            drop(known);
            self.shared.queued.fetch_add(1, Ordering::Relaxed);
            self.shared.waiting_bytes.fetch_add(size, Ordering::Relaxed);
            if self.jobs.send(Job { file, width: w, height: h, rgba: texels.to_vec() }).is_err() {
                return;
            }
        }
    }
}

fn write_jobs(queue: &Mutex<Receiver<Job>>, folder: &Path, shared: &Shared) {
    loop {
        let Ok(job) = queue.lock().map_err(|_| ()).and_then(|queue| queue.recv().map_err(|_| ())) else { return };
        shared.waiting_bytes.fetch_sub(job.rgba.len(), Ordering::Relaxed);
        // After a file that could not be written nothing more is tried: a full disk stays full.
        if shared.broken.load(Ordering::Relaxed) {
            continue;
        }
        match write_png(&folder.join(&job.file), job.width, job.height, &job.rgba) {
            Ok(()) => {
                shared.written.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                shared.failed.fetch_add(1, Ordering::Relaxed);
                if !shared.broken.swap(true, Ordering::Relaxed) {
                    let _ = writeln!(std::io::stderr(), "[textures] the texture dump stops: {} could not be written ({e})", folder.join(&job.file).display());
                }
            }
        }
    }
}

/// The names of the PNG files in a folder and the folders inside it, in small letters as the dump
/// names them: a paint program may have saved one as `.PNG`, which is the same file to Windows.
fn list(dir: &Path, depth: usize, out: &mut HashSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if depth < 16 {
                list(&entry.path(), depth + 1, out);
            }
        } else if let Some(name) = entry.file_name().to_str().map(str::to_ascii_lowercase).filter(|name| name.ends_with(".png")) {
            out.insert(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::community;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-dump-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Waits until the writing threads have nothing left to do.
    fn settle(dumper: &Dumper) {
        for _ in 0..1000 {
            let (written, failed) = dumper.counts();
            let done = dumper.shared.waiting_bytes.load(Ordering::Relaxed) == 0;
            if done && (dumper.shared.broken.load(Ordering::Relaxed) || written + failed >= dumper.shared.queued.load(Ordering::Relaxed)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the dump did not settle: {:?} of {}", dumper.counts(), dumper.shared.queued.load(Ordering::Relaxed));
    }

    fn name(texture: u64) -> TextureName {
        TextureName { width: 2, height: 2, mipmapped: true, texture, tlut: None, format: 6 }
    }

    #[test]
    fn a_picture_the_player_saved_in_capitals_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("sb4-dump-capitals-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mine = dir.join("tex1_2x2_m_0000000000001234_6.PNG");
        std::fs::write(&mine, "painted over").unwrap();
        let name = TextureName { width: 2, height: 2, mipmapped: true, texture: 0x1234, tlut: None, format: 6 };
        let dumper = Dumper::start(&dir).unwrap();
        dumper.texture(&name, 2, 2, 1, false, &[7; 16]);
        dumper.texture(&TextureName { texture: 0x5678, ..name }, 2, 2, 1, false, &[7; 16]);
        settle(&dumper);
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "painted over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_texture_is_written_once_under_its_dolphin_name() {
        let dir = temp("once");
        let (plain_name, painted) = (name(0x1234), name(0x5678));
        // 2x2 and 1x1.
        let rgba: Vec<u8> = (0..20).collect();
        {
            let dumper = Dumper::start(&dir).unwrap();
            dumper.texture(&plain_name, 2, 2, 2, false, &rgba);
            dumper.texture(&plain_name, 2, 2, 2, false, &rgba);
            dumper.texture(&painted, 2, 2, 2, true, &rgba);
            settle(&dumper);
            assert_eq!((dumper.counts(), dumper.left_out(), dumper.stopped()), ((3, 0), 0, false));
        }
        let read = |file: &str| community::read_png(&std::fs::read(dir.join(file)).unwrap()).unwrap();
        // The largest level alone for a plain texture; every level for a painted one.
        let plain = read("tex1_2x2_m_0000000000001234_6.png");
        assert_eq!((plain.width, plain.height, &plain.levels[0]), (2, 2, &rgba[..16].to_vec()));
        assert!(!dir.join("tex1_2x2_m_0000000000001234_6_mip1.png").exists());
        assert_eq!(read("tex1_2x2_m_0000000000005678_6_arb.png").levels[0], rgba[..16]);
        assert_eq!(read("tex1_2x2_m_0000000000005678_6_arb_mip1.png").levels[0], rgba[16..]);
        // Nothing is left half written.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        // A later run leaves what is there alone, wherever the maker moved it inside the folder;
        // a level that was deleted is written again.
        std::fs::create_dir_all(dir.join("sorted")).unwrap();
        std::fs::rename(dir.join("tex1_2x2_m_0000000000001234_6.png"), dir.join("sorted").join("tex1_2x2_m_0000000000001234_6.png")).unwrap();
        std::fs::remove_file(dir.join("tex1_2x2_m_0000000000005678_6_arb_mip1.png")).unwrap();
        let dumper = Dumper::start(&dir).unwrap();
        assert_eq!(dumper.known(), 2);
        dumper.texture(&plain_name, 2, 2, 2, false, &rgba);
        dumper.texture(&painted, 2, 2, 2, true, &rgba);
        let other = name(0x9999);
        dumper.texture(&other, 2, 2, 2, false, &rgba);
        settle(&dumper);
        assert_eq!(dumper.counts(), (2, 0));
        assert!(!dir.join("tex1_2x2_m_0000000000001234_6.png").exists());
        assert!(dir.join("tex1_2x2_m_0000000000005678_6_arb_mip1.png").exists());
        // What it wrote reads back as a pack's file would.
        let pack = community::Pack::scan(&dir);
        assert_eq!(pack.len(), 3);
        assert!(pack.find(&other).is_some() && pack.find(&painted).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_version_dumps_into_a_folder_named_for_it_and_never_what_another_dumped() {
        let base = temp("versions");
        std::fs::create_dir_all(&base).unwrap();
        // A dump an earlier game made into the base folder itself stays where it is, and counts.
        std::fs::write(base.join("tex1_2x2_m_0000000000000001_6.png"), "from before").unwrap();
        let rgba: Vec<u8> = (0..16).collect();
        for (id, textures) in [("SB4P01", [1u64, 2]), ("SB4J01", [2, 3])] {
            let dumper = Dumper::start_for(&base, id).unwrap();
            assert_eq!(dumper.folder(), base.join(id));
            for texture in textures {
                dumper.texture(&name(texture), 2, 2, 1, false, &rgba);
            }
            settle(&dumper);
        }
        let files = |folder: PathBuf| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(folder).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
            names.sort();
            names
        };
        // Europe's folder has the texture the earlier dump lacks (2), Japan's only the one nobody had (3).
        assert_eq!(files(base.join("SB4P01")), ["tex1_2x2_m_0000000000000002_6.png"]);
        assert_eq!(files(base.join("SB4J01")), ["tex1_2x2_m_0000000000000003_6.png"]);
        assert_eq!(std::fs::read_to_string(base.join("tex1_2x2_m_0000000000000001_6.png")).unwrap(), "from before");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_run_writes_no_more_files_than_it_may() {
        let dir = temp("cap");
        let dumper = Dumper::start_within(&dir, Limits { files: 3, ..Limits::default() }).unwrap();
        // A texture whose bytes change every frame: a new name each time.
        for texture in 0..10 {
            dumper.texture(&name(texture), 2, 2, 1, false, &[7; 16]);
        }
        settle(&dumper);
        assert!(dumper.stopped());
        assert_eq!((dumper.counts(), dumper.known()), ((3, 0), 3));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_cannot_wait_is_left_for_the_next_time_and_nothing_holds_the_caller_up() {
        let dir = temp("waiting");
        // Room for one 2x2 picture to wait and no more.
        let dumper = Dumper::start_within(&dir, Limits { waiting_bytes: 16, ..Limits::default() }).unwrap();
        // The writing threads are kept from the queue, as a slow disk would keep them.
        let held = dumper.shared.waiting_bytes.fetch_add(16, Ordering::Relaxed);
        assert_eq!(held, 0);
        let started = std::time::Instant::now();
        for texture in 0..200 {
            dumper.texture(&name(texture), 2, 2, 1, false, &[7; 16]);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "handing textures over waits for nothing");
        assert_eq!((dumper.left_out(), dumper.known(), dumper.stopped()), (200, 0, false));
        // With room again, a texture shown again is written.
        dumper.shared.waiting_bytes.fetch_sub(16, Ordering::Relaxed);
        dumper.texture(&name(5), 2, 2, 1, false, &[7; 16]);
        settle(&dumper);
        assert_eq!(dumper.counts(), (1, 0));
        assert!(dir.join("tex1_2x2_m_0000000000000005_6.png").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_written_stops_the_dump() {
        let dir = temp("stops");
        let dumper = Dumper::start(&dir).unwrap();
        // The folder is taken away: nothing can be written into it any more.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"a file where the folder was").unwrap();
        for texture in 0..50 {
            dumper.texture(&name(texture), 2, 2, 1, false, &[7; 16]);
        }
        settle(&dumper);
        let (written, failed) = dumper.counts();
        assert!(dumper.stopped());
        assert_eq!(written, 0);
        // One failure a writing thread at most: the rest was not tried.
        assert!((1..=THREADS).contains(&failed), "{failed}");
        // Nothing more is taken once it has stopped.
        let before = dumper.known();
        dumper.texture(&name(999), 2, 2, 1, false, &[7; 16]);
        assert_eq!(dumper.known(), before);
        std::fs::remove_file(&dir).unwrap();
    }
}
