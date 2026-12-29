//! Larger copies of the game's textures, from the HD texture pack and from the player's own
//! texture pack, read from disk and decoded on threads of their own, so a level's textures show
//! at once in their original form and become sharper as they arrive.

use sb4_gx::frame::HdCopy;
use sb4_hd::community::{Format, Limits, Pack, Picture};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// A copy that finished loading: `None` when its file could not be read.
pub struct Loaded {
    pub id: u64,
    /// Which asking for the texture's copy this answers (see [`HdLoader::request`]): a texture
    /// uploaded anew while its copy loads asks again, and the first answer is not for it.
    pub ask: u32,
    pub picture: Option<Picture>,
    /// The size of the texture it is a copy of.
    pub original: (u32, u32),
    /// For a picture of the player's pack: the built pack's key for the same texture, when the
    /// built pack has a copy. Should the GPU not take the picture, that copy is asked for.
    pub fallback: Option<u64>,
}

impl Loaded {
    /// The bytes the copy holds while it waits to be put in place.
    pub fn bytes(&self) -> usize {
        self.picture.as_ref().map_or(0, |picture| picture.levels.iter().map(Vec::len).sum())
    }
}

/// Bytes the loading threads may hold between them: copies being read, and copies read and not
/// yet put in place (or let go). They read far faster than a frame takes copies in (a few
/// megabytes a frame, so the frame never stalls), and a pack of large pictures would otherwise
/// pile up in memory. A thread sets aside what a copy will take before it reads it (see
/// [`bytes_to_read`]) and waits while that does not fit, the threads in turn, so a large copy is
/// not passed by small ones; a copy larger than all of this is read once nothing else is held.
pub const WAITING_BYTES: usize = 128 << 20;

/// What the loading threads hold ahead of the renderer: set aside for copies being read, and
/// copies read and handed over.
struct Ahead {
    limit: usize,
    held: Mutex<Held>,
    room: Condvar,
    closed: AtomicBool,
}

#[derive(Default)]
struct Held {
    bytes: usize,
    /// The turn the next thread to ask for room is given, and the turn being served: room is
    /// given in the order it was asked for.
    next: u64,
    serving: u64,
}

impl Ahead {
    fn new(limit: usize) -> Ahead {
        Ahead { limit, held: Mutex::default(), room: Condvar::new(), closed: AtomicBool::new(false) }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until it is this thread's turn and `bytes` more fit beside what is held (or nothing
    /// is held), then holds them; false when the loader is gone.
    fn set_aside(&self, bytes: usize) -> bool {
        let mut held = self.held();
        let turn = held.next;
        held.next += 1;
        while held.serving != turn || (held.bytes > 0 && held.bytes.saturating_add(bytes) > self.limit) {
            if self.closed.load(Ordering::Relaxed) {
                return false;
            }
            held = self.room.wait_timeout(held, Duration::from_millis(200)).unwrap_or_else(|e| e.into_inner()).0;
        }
        if self.closed.load(Ordering::Relaxed) {
            return false;
        }
        held.bytes += bytes;
        held.serving += 1;
        self.room.notify_all();
        true
    }

    /// A copy `set_aside` held room for came out holding `bytes`.
    fn read(&self, set_aside: usize, bytes: usize) {
        let mut held = self.held();
        held.bytes = held.bytes.saturating_sub(set_aside) + bytes;
        if bytes < set_aside {
            self.room.notify_all();
        }
    }

    fn take(&self, bytes: usize) {
        let mut held = self.held();
        held.bytes = held.bytes.saturating_sub(bytes);
        self.room.notify_all();
    }
}

/// Room a loading thread set aside for a copy it reads: given back, all of it, should the reading
/// not come to an end (a decoder that panics; in the game a panic ends it anyway).
struct Room<'a> {
    ahead: &'a Ahead,
    bytes: usize,
}

impl Room<'_> {
    /// The copy came out holding `bytes`: those wait for the renderer in place of the room.
    fn holding(self, bytes: usize) {
        let room = std::mem::ManuallyDrop::new(self);
        room.ahead.read(room.bytes, bytes);
    }
}

impl Drop for Room<'_> {
    fn drop(&mut self) {
        self.ahead.read(self.bytes, 0);
    }
}

struct Request {
    id: u64,
    ask: u32,
    copy: HdCopy,
    original: (u32, u32),
    /// The player's pack the copy was decided with (its file numbers are that pack's).
    pack: Option<Arc<Pack>>,
}

pub struct HdLoader {
    requests: Sender<Request>,
    finished: Receiver<Loaded>,
    ahead: Arc<Ahead>,
}

impl Drop for HdLoader {
    fn drop(&mut self) {
        self.ahead.closed.store(true, Ordering::Relaxed);
        self.ahead.room.notify_all();
    }
}

/// Threads reading the packs.
const THREADS: usize = 4;

impl HdLoader {
    /// Reads copies from the HD pack's folder `built` and from the player's own pack each
    /// request names, whichever a texture's copy is in. Without `bc` (a GPU that cannot sample
    /// block-compressed textures), compressed copies are decoded to RGBA8 first. `max_side` is
    /// the largest side the GPU holds: a picture of the player's pack larger than that, or
    /// than a pack's picture may be for its texture, is not decoded.
    pub fn new(built: Option<PathBuf>, bc: bool, max_side: u32) -> HdLoader {
        let (requests, queue) = channel::<Request>();
        let (done, finished) = channel();
        let queue = Arc::new(Mutex::new(queue));
        let ahead = Arc::new(Ahead::new(WAITING_BYTES));
        for i in 0..THREADS {
            let (queue, done, built, ahead) = (Arc::clone(&queue), done.clone(), built.clone(), Arc::clone(&ahead));
            let spawned = std::thread::Builder::new().name(format!("hd-textures-{i}")).spawn(move || {
                loop {
                    // Read from the pack the request names, whichever is in use by now: the
                    // VR room keeps the pack it was made with when the game's changes, and a
                    // copy for a texture let go of with its pack is passed over when it comes.
                    let Ok(Request { id, ask, copy, original, pack: community }) = queue.lock().unwrap_or_else(|e| e.into_inner()).recv() else { return };
                    let limits = Limits { original: Some(original), max_side };
                    let bytes = bytes_to_read(built.as_deref(), community.as_deref(), copy, bc, &limits);
                    if !ahead.set_aside(bytes) {
                        return;
                    }
                    let room = Room { ahead: &ahead, bytes };
                    let (picture, fallback) = load(built.as_deref(), community.as_deref(), copy, bc, &limits);
                    let loaded = Loaded { id, ask, picture, original, fallback };
                    room.holding(loaded.bytes());
                    if done.send(loaded).is_err() {
                        return;
                    }
                }
            });
            if spawned.is_err() {
                eprintln!("[hd] could not start a texture loading thread");
            }
        }
        HdLoader { requests, finished, ahead }
    }

    /// A copy the loader handed over has been put in place or let go: its bytes no longer wait.
    pub fn taken(&self, loaded_bytes: usize) {
        self.ahead.take(loaded_bytes);
    }

    /// Starts loading `copy` for texture `id`, which is `original` texels wide and high; a copy
    /// of the player's from `pack`, the one the copy was decided with. `ask` comes back with it.
    pub fn request(&self, id: u64, ask: u32, copy: HdCopy, original: (u32, u32), pack: Option<Arc<Pack>>) {
        let _ = self.requests.send(Request { id, ask, copy, original, pack });
    }

    /// The copies loaded since last asked.
    pub fn finished(&self) -> impl Iterator<Item = Loaded> + '_ {
        self.finished.try_iter()
    }
}

/// How many mip levels further up a copy's largest level is than the texture's own, in eighths
/// of a level: 16 for a copy four times the size, 8 for twice, 24 for eight times, 13 for three
/// times. Of a copy enlarged more one way than the other, the larger way counts, as it does
/// when the GPU picks a level.
pub fn lod_shift(original: (u32, u32), copy: (u32, u32)) -> i8 {
    let ratio = |copy: u32, original: u32| copy.max(1) as f32 / original.max(1) as f32;
    let scale = ratio(copy.0, original.0).max(ratio(copy.1, original.1));
    (scale.log2() * 8.0).round().clamp(-64.0, 64.0) as i8
}

/// The most bytes reading `copy` holds, from its file's size and header alone: a built copy's
/// BC7 file, read and then its levels (and decoded to RGBA8, four bytes a texel for its one,
/// for a GPU without block compression); a picture of the player's pack, see
/// [`sb4_hd::community::bytes_to_read`]. A picture of the player's that is refused or cannot be
/// read gives way to the built copy where it may: that copy is counted for it instead.
fn bytes_to_read(built: Option<&Path>, community: Option<&Pack>, copy: HdCopy, bc: bool, limits: &Limits) -> usize {
    match copy {
        HdCopy::Built(key) => {
            let Some(path) = built.map(|built| built.join(sb4_hd::file_name(key))) else { return 0 };
            let painted = crate::prompts::current().is_some_and(|prompts| prompts.paints(key));
            built_bytes(&path, bc, painted)
        }
        HdCopy::Community { file, content, fall_back } => {
            let theirs = community.and_then(|pack| pack.file(file)).map_or(0, |file| sb4_hd::community::bytes_to_read(&file.path, limits));
            match content.filter(|_| fall_back && theirs == 0) {
                Some(key) => bytes_to_read(built, None, HdCopy::Built(key), bc, limits),
                None => theirs,
            }
        }
    }
}

/// What reading the built pack's copy at `path` holds: its file, then its levels as the file has
/// them, and decoded to RGBA8 at every level for a GPU without block compression (four bytes a
/// texel for the file's one: `6 ×` the file in all), or for a copy the buttons are `painted` on,
/// painted a level at a time beside the file's (see `prompts::repaint_hd`).
fn built_bytes(path: &Path, bc: bool, painted: bool) -> usize {
    let size = std::fs::metadata(path).map_or(0, |m| m.len() as usize);
    match (bc, painted) {
        (true, false) => 2 * size,
        (true, true) => 2 * size + rgba_bytes(path, size),
        (false, _) => 6 * size,
    }
}

/// The bytes of the DDS file at `path`, `size` bytes long, as RGBA8 at every level down to one
/// texel, from its header: at most eight times the file (BC1's four bits a texel), whatever a
/// damaged header claims.
fn rgba_bytes(path: &Path, size: usize) -> usize {
    let mut head = [0u8; 24];
    let read = std::fs::File::open(path).and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head));
    match read.ok().and_then(|()| sb4_hd::community::header_size(&head)) {
        Some((width, height)) => (0..sb4_hd::mip_chain_length(width, height))
            .map(|level| (width >> level).max(1) as usize * (height >> level).max(1) as usize * 4)
            .sum::<usize>()
            .min(8 * size),
        None => 0,
    }
}

/// Reads a copy: the picture, and for one of the player's pack the built pack's key to fall
/// back on (see [`Loaded::fallback`]).
fn load(built: Option<&Path>, community: Option<&Pack>, copy: HdCopy, bc: bool, limits: &Limits) -> (Option<Picture>, Option<u64>) {
    let read_built = |key: u64| {
        let path = built?.join(sb4_hd::file_name(key));
        std::fs::read(path).ok().and_then(|bytes| sb4_hd::dds::read(&bytes)).map(Picture::from)
    };
    let (picture, content, fallback) = match copy {
        HdCopy::Built(key) => match read_built(key) {
            Some(picture) => (picture, Some(key), None),
            None => {
                if let Some(built) = built {
                    eprintln!("[hd] could not read {}", built.join(sb4_hd::file_name(key)).display());
                }
                return (None, None);
            }
        },
        HdCopy::Community { file, content, fall_back } => {
            let Some(pack) = community else { return (None, None) };
            match pack.load(file, limits) {
                Ok(picture) => {
                    let fallback = content
                        .filter(|key| fall_back && built.is_some_and(|built| built.join(sb4_hd::file_name(*key)).is_file()));
                    (picture, content, fallback)
                }
                Err(why) => {
                    let path = pack.file(file).map(|f| f.path.display().to_string()).unwrap_or_default();
                    eprintln!("[textures] {path} is not used: {why}");
                    // A picture that cannot be read, or is larger than a picture may be, is as
                    // good as not in the pack: the texture keeps the built pack's copy, when
                    // that has one and may stand in.
                    match content.filter(|_| fall_back).and_then(read_built) {
                        Some(picture) => (picture, content, None),
                        None => return (None, None),
                    }
                }
            }
        }
    };
    // A texture that shows buttons has the buttons of the controller in use painted on it.
    let picture = match (crate::prompts::current(), content) {
        (Some(prompts), Some(key)) => crate::prompts::repaint_hd(prompts.as_ref(), key, picture),
        _ => picture,
    };
    if picture.format == Format::Rgba8 || bc {
        return (Some(picture), fallback);
    }
    (picture.into_rgba(), fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_any_size_says_how_many_levels_it_adds() {
        assert_eq!(lod_shift((64, 64), (256, 256)), 16);
        assert_eq!(lod_shift((64, 64), (128, 128)), 8);
        assert_eq!(lod_shift((64, 32), (512, 256)), 24);
        assert_eq!(lod_shift((64, 64), (192, 192)), 13);
        assert_eq!(lod_shift((64, 64), (64, 64)), 0);
        // Enlarged more one way than the other: the larger way counts.
        assert_eq!(lod_shift((64, 64), (128, 256)), 16);
        // A copy that is smaller takes levels away.
        assert_eq!(lod_shift((64, 64), (32, 32)), -8);
    }

    #[test]
    fn copies_come_from_the_pack_they_are_in() {
        let dir = std::env::temp_dir().join(format!("sb4-hd-loader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (built, theirs) = (dir.join("built"), dir.join("theirs"));
        std::fs::create_dir_all(&built).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        // The built pack's copy of texture 7: a BC7 file with one block a level.
        let copy = sb4_hd::dds::Texture { format: sb4_hd::dds::Format::Bc7, width: 4, height: 4, levels: vec![vec![0; 16], vec![0; 16], vec![0; 16]] };
        std::fs::write(built.join(sb4_hd::file_name(7)), sb4_hd::dds::write(&copy)).unwrap();
        // The player's pack: one 2x2 PNG.
        sb4_hd::community::write_png(&theirs.join("tex1_1x1_0000000000000001_6.png"), 2, 2, &[50; 16]).unwrap();
        let pack = Pack::scan(&theirs);
        assert_eq!(pack.len(), 1);
        // For a 1x1 texture, on a GPU that holds 4096 a side.
        let limits = Limits { original: Some((1, 1)), max_side: 4096 };
        let load = |built: Option<&Path>, pack: Option<&Pack>, copy: HdCopy, bc: bool| load(built, pack, copy, bc, &limits);
        // What reading each takes, set aside before: the built file and its levels (and their
        // texels as RGBA8 without block compression); see `community::bytes_to_read` for theirs.
        let file = std::fs::metadata(built.join(sb4_hd::file_name(7))).unwrap().len() as usize;
        assert_eq!(bytes_to_read(Some(&built), None, HdCopy::Built(7), true, &limits), 2 * file);
        assert_eq!(bytes_to_read(Some(&built), None, HdCopy::Built(7), false, &limits), 6 * file);
        assert_eq!(bytes_to_read(Some(&built), None, HdCopy::Built(8), true, &limits), 0);
        let theirs_png = std::fs::metadata(theirs.join("tex1_1x1_0000000000000001_6.png")).unwrap().len() as usize;
        let decoder = sb4_hd::community::PNG_DECODER_BYTES;
        assert_eq!(bytes_to_read(None, Some(&pack), HdCopy::Community { file: 0, content: None, fall_back: true }, true, &limits), 2 * theirs_png + 16 + 4 + decoder);
        assert_eq!(bytes_to_read(None, Some(&pack), HdCopy::Community { file: 9, content: None, fall_back: true }, true, &limits), 0);
        // A picture of the player's that is not there (or refused) gives way to the built copy,
        // where it may: that is counted for it.
        let missing = |fall_back| HdCopy::Community { file: 9, content: Some(7), fall_back };
        assert_eq!(bytes_to_read(Some(&built), Some(&pack), missing(true), true, &limits), 2 * file);
        assert_eq!(bytes_to_read(Some(&built), Some(&pack), missing(false), true, &limits), 0);
        // A copy the buttons are painted on: besides the file, all of its levels as RGBA8
        // (4x4, 2x2 and 1x1 here).
        let path = built.join(sb4_hd::file_name(7));
        assert_eq!(built_bytes(&path, true, true), 2 * file + (16 + 4 + 1) * 4);
        assert_eq!(built_bytes(&path, false, true), 6 * file);
        let (from_built, fallback) = load(Some(&built), Some(&pack), HdCopy::Built(7), true);
        let from_built = from_built.unwrap();
        assert_eq!((from_built.format, from_built.width, from_built.levels.len(), fallback), (Format::Bc7, 4, 3, None));
        // A GPU without block compression gets it decoded.
        assert_eq!(load(Some(&built), None, HdCopy::Built(7), false).0.unwrap().format, Format::Rgba8);
        let from_theirs = load(None, Some(&pack), HdCopy::Community { file: 0, content: None, fall_back: true }, true).0.unwrap();
        assert_eq!((from_theirs.format, from_theirs.width, from_theirs.levels.len()), (Format::Rgba8, 2, 2));
        assert_eq!(from_theirs.levels[1], [50; 4]);
        // With it comes the built pack's key for the same texture, when the built pack has a
        // copy: what to ask for should the GPU not take the picture.
        assert_eq!(load(Some(&built), Some(&pack), HdCopy::Community { file: 0, content: Some(7), fall_back: true }, true).1, Some(7));
        assert_eq!(load(Some(&built), Some(&pack), HdCopy::Community { file: 0, content: Some(8), fall_back: true }, true).1, None);
        assert_eq!(load(None, Some(&pack), HdCopy::Community { file: 0, content: Some(7), fall_back: true }, true).1, None);
        // Not for a texture read without smoothing, which takes no built copy.
        assert_eq!(load(Some(&built), Some(&pack), HdCopy::Community { file: 0, content: Some(7), fall_back: false }, true).1, None);
        // A picture of the player's that cannot be read gives way to the built pack's copy.
        std::fs::write(theirs.join("tex1_1x1_0000000000000002_6.png"), b"not a picture").unwrap();
        // So does one larger than a picture may be for its texture, or than the GPU holds:
        // neither is decoded.
        sb4_hd::community::write_png(&theirs.join("tex1_1x1_0000000000000003_6.png"), 32, 32, &[50; 32 * 32 * 4]).unwrap();
        let pack = Pack::scan(&theirs);
        let name = |texture: u64| sb4_hd::dolphin::TextureName { width: 1, height: 1, mipmapped: false, texture, tlut: None, format: 6 };
        let (broken, too_large) = (pack.find(&name(2)).unwrap(), pack.find(&name(3)).unwrap());
        for file in [broken, too_large] {
            let (fallen_back, fallback) = load(Some(&built), Some(&pack), HdCopy::Community { file, content: Some(7), fall_back: true }, true);
            let fallen_back = fallen_back.unwrap();
            assert_eq!((fallen_back.format, fallen_back.width, fallback), (Format::Bc7, 4, None));
            // Not for a texture read without smoothing: it keeps its own texels.
            assert!(load(Some(&built), Some(&pack), HdCopy::Community { file, content: Some(7), fall_back: false }, true).0.is_none());
            assert!(load(Some(&built), Some(&pack), HdCopy::Community { file, content: Some(8), fall_back: true }, true).0.is_none());
            assert!(load(None, Some(&pack), HdCopy::Community { file, content: Some(7), fall_back: true }, true).0.is_none());
        }
        // The 32x32 picture is fine for a texture of 2x2 on that GPU, and refused on one that
        // holds 16 a side.
        let for_2x2 = Limits { original: Some((2, 2)), max_side: 4096 };
        assert_eq!(super::load(None, Some(&pack), HdCopy::Community { file: too_large, content: None, fall_back: true }, true, &for_2x2).0.unwrap().width, 32);
        assert!(super::load(None, Some(&pack), HdCopy::Community { file: too_large, content: None, fall_back: true }, true, &Limits { max_side: 16, ..for_2x2 }).0.is_none());
        // What is not there leaves the original in place.
        assert!(load(Some(&built), Some(&pack), HdCopy::Built(8), true).0.is_none());
        assert!(load(Some(&built), Some(&pack), HdCopy::Community { file: 9, content: None, fall_back: true }, true).0.is_none());
        assert!(load(None, None, HdCopy::Built(7), true).0.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_loading_threads_wait_while_too_much_is_read_and_not_yet_put_in_place() {
        let ahead = Arc::new(Ahead::new(100));
        let held = |ahead: &Ahead| ahead.held().bytes;
        // Room for two copies, up to the limit itself.
        assert!(ahead.set_aside(60));
        assert!(ahead.set_aside(40));
        assert_eq!(held(&ahead), 100);
        // A third waits until enough has come out smaller than set aside, or been taken.
        let (waiter, went) = (Arc::clone(&ahead), Arc::new(AtomicBool::new(false)));
        let flag = Arc::clone(&went);
        let thread = std::thread::spawn(move || {
            let room = waiter.set_aside(50);
            flag.store(true, Ordering::SeqCst);
            room
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!went.load(Ordering::SeqCst), "50 more does not fit beside 100");
        // The copy set aside 40 for holds 20: 80 is held, and 50 more still does not fit.
        ahead.read(40, 20);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!went.load(Ordering::SeqCst), "130 would be too much");
        // The renderer puts the 20 in place: 60 and 50 still too much; then the 60 as well.
        ahead.take(20);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!went.load(Ordering::SeqCst), "110 would be too much");
        ahead.read(60, 60);
        ahead.take(60);
        assert!(thread.join().unwrap());
        assert_eq!(held(&ahead), 50);
        // A copy larger than the limit is read once nothing else is held, and only then.
        let (waiter, went) = (Arc::clone(&ahead), Arc::new(AtomicBool::new(false)));
        let flag = Arc::clone(&went);
        let thread = std::thread::spawn(move || {
            let room = waiter.set_aside(1000);
            flag.store(true, Ordering::SeqCst);
            room
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!went.load(Ordering::SeqCst), "1000 waits while 50 is held");
        ahead.read(50, 50);
        ahead.take(50);
        assert!(thread.join().unwrap());
        assert_eq!(held(&ahead), 1000);
        // A loader that is let go of lets its waiting threads end.
        let waiter = Arc::clone(&ahead);
        let thread = std::thread::spawn(move || waiter.set_aside(1));
        std::thread::sleep(Duration::from_millis(50));
        ahead.closed.store(true, Ordering::Relaxed);
        ahead.room.notify_all();
        assert!(!thread.join().unwrap());
        // Taking more than is held leaves nothing held, not less than nothing.
        ahead.take(usize::MAX);
        assert_eq!(held(&ahead), 0);
        // Room for a copy whose reading never ends (a panic) is given back; one that is read is
        // held as what it holds.
        let ahead = Ahead::new(100);
        assert!(ahead.set_aside(70));
        let reading = std::thread::scope(|s| {
            s.spawn(|| {
                let _room = Room { ahead: &ahead, bytes: 70 };
                panic!("a decoder that gives up");
            })
            .join()
        });
        assert!(reading.is_err());
        assert_eq!(held(&ahead), 0);
        assert!(ahead.set_aside(70));
        Room { ahead: &ahead, bytes: 70 }.holding(30);
        assert_eq!(held(&ahead), 30);
    }

    #[test]
    fn room_is_given_in_the_order_it_was_asked_for() {
        let ahead = Arc::new(Ahead::new(100));
        assert!(ahead.set_aside(90));
        let ask = |bytes: usize| {
            let (ahead, went) = (Arc::clone(&ahead), Arc::new(AtomicBool::new(false)));
            let flag = Arc::clone(&went);
            let thread = std::thread::spawn(move || {
                let room = ahead.set_aside(bytes);
                flag.store(true, Ordering::SeqCst);
                room
            });
            (thread, went)
        };
        // 50 does not fit beside 90; then 5 is asked for, which would.
        let (large, large_went) = ask(50);
        std::thread::sleep(Duration::from_millis(50));
        let (small, small_went) = ask(5);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!large_went.load(Ordering::SeqCst) && !small_went.load(Ordering::SeqCst), "the 5 waits behind the 50");
        // With 50 held the 50 fits, and then the 5 does not.
        ahead.take(40);
        assert!(large.join().unwrap());
        std::thread::sleep(Duration::from_millis(50));
        assert!(!small_went.load(Ordering::SeqCst));
        ahead.take(50);
        assert!(small.join().unwrap());
        assert_eq!(ahead.held().bytes, 55);
    }

    #[test]
    fn a_loader_keeps_count_of_what_it_handed_over() {
        let dir = std::env::temp_dir().join(format!("sb4-hd-loader-count-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sb4_hd::community::write_png(&dir.join("tex1_1x1_0000000000000001_6.png"), 2, 2, &[50; 16]).unwrap();
        let loader = HdLoader::new(None, true, 4096);
        let pack = Some(Arc::new(Pack::scan(&dir)));
        loader.request(1, 1, HdCopy::Community { file: 0, content: None, fall_back: true }, (1, 1), pack.clone());
        loader.request(2, 2, HdCopy::Community { file: 7, content: None, fall_back: true }, (1, 1), pack);
        let mut loaded = Vec::new();
        for _ in 0..400 {
            loaded.extend(loader.finished());
            if loaded.len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        loaded.sort_by_key(|l| l.id);
        // 2x2 and 1x1 of RGBA8; the copy that is not there holds nothing.
        assert_eq!(loaded.iter().map(Loaded::bytes).collect::<Vec<_>>(), vec![20, 0]);
        assert_eq!(loader.ahead.held().bytes, 20);
        loaded.iter().for_each(|l| loader.taken(l.bytes()));
        assert_eq!(loader.ahead.held().bytes, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_loader_reads_from_the_pack_each_request_names() {
        let dir = std::env::temp_dir().join(format!("sb4-hd-loader-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sb4_hd::community::write_png(&dir.join("tex1_1x1_0000000000000001_6.png"), 2, 2, &[50; 16]).unwrap();
        let first = |loader: &HdLoader, pack: Option<Arc<Pack>>| {
            loader.request(1, 1, HdCopy::Community { file: 0, content: None, fall_back: true }, (1, 1), pack);
            for _ in 0..400 {
                if let Some(loaded) = loader.finished().next() {
                    loader.taken(loaded.bytes());
                    return loaded.picture.map(|p| p.width);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("nothing came");
        };
        // One loader for the game and the VR room, each with a pack of its own or none.
        let loader = HdLoader::new(None, true, 4096);
        let empty = std::env::temp_dir().join(format!("sb4-hd-loader-swap-empty-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(first(&loader, None), None);
        assert_eq!(first(&loader, Some(Arc::new(Pack::scan(&dir)))), Some(2));
        assert_eq!(first(&loader, Some(Arc::new(Pack::scan(&empty)))), None);
        std::fs::remove_dir_all(&empty).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
