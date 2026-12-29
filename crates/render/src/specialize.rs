//! Pipelines made for one material each.
//!
//! The uber shader decodes the raw GX registers of every draw: loops over the TEV stages, switches
//! on every operand, lights, coordinate generators. A pipeline made for one material gets the
//! registers that decide the *shape* of that work (which stages run and what they combine, which
//! lights are on, how coordinates are made, the alpha test's comparisons, fog's kind, ...) as
//! Vulkan specialisation constants, so the driver folds the loops and switches away. What is only
//! a value (colours, konstants, matrices, light positions, texture sizes, alpha references, fog
//! parameters) is still read from the register block, so one pipeline serves every draw of a
//! material whatever the values.
//!
//! The words are worked out here from a draw's registers ([`words`]), and name the same
//! constants the shader's `sp_` functions read: the constant `n + 1` is word `n`, and constant 0
//! is the shader's "generic" switch, which a specialised pipeline turns off. Words that cannot
//! matter (the stages past the last, the lights a channel does not use) are zero, so draws that
//! differ only there share a pipeline.
//!
//! A specialised pipeline takes the driver a while to compile, so a draw uses the generic
//! pipeline (the shader as it is, which needs no constants) until its own is ready; a few
//! background threads compile them, those wanted most first, and the pipeline cache is kept on
//! disk between runs. While the game runs those threads share nothing with the one that draws
//! but the device: they compile into a pipeline cache of their own, which is put together with
//! the drawing thread's and written out only as the game ends, because a driver may hold a cache
//! for as long as a compilation or a copy of its data takes, and whoever else needs it then
//! stands still. They share theirs: every cache is given all that was saved, and one for each
//! thread took that many times the file's size in memory, and as long to read (with a file of
//! 124 MB, 1.3 GB and 0.18 s; shared, compiling with nothing in the driver's cache went no slower
//! on NVIDIA's, measured). The generic ones take longest of all, and a draw cannot do without its
//! own, so those for the kinds of draw the game makes are made ahead of time
//! (`renderer::KINDS`).

use ash::vk;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

/// How many specialisation words there are.
pub const WORDS: usize = 84;

/// The words, in the order of their constants.
pub type Words = [u32; WORDS];

/// The most texture stages the uber shader's build for few has (`FEW_STAGES` in uber.wgsl).
pub const FEW_STAGES: u32 = 4;

/// How many texture stages a material has.
pub fn stages(words: &Words) -> u32 {
    (words[GENMODE] >> 10 & 15) + 1
}

const GENMODE: usize = 0;
const ORDER: usize = 1;
const CENV: usize = 9;
const AENV: usize = 25;
const KSEL: usize = 41;
const ICMD: usize = 49;
const INDORDER: usize = 65;
const ATEST: usize = 66;
const ZTEX: usize = 67;
const FOG: usize = 68;
const CALPHA: usize = 69;
const CHAN: usize = 70;
const TGCOUNT: usize = 74;
const TGINFO: usize = 75;
const XMISC: usize = 83;

/// The specialisation words of a draw, from its pixel-side registers `bp` (256) and its
/// transform registers `xf` (0x1000 up, 0x58).
pub fn words(bp: &[u32], xf: &[u32]) -> Words {
    let mut w = [0u32; WORDS];
    let genmode = bp[0] & 0x0007_3C0F;
    let stages = (((genmode >> 10) & 15) + 1) as usize;
    let ind_stages = ((genmode >> 16) & 7).min(4);
    w[GENMODE] = genmode;
    let mut swaps = 0u32;
    for s in 0..stages {
        w[ORDER + s / 2] |= bp[0x28 + s / 2] & (0xFFF << (12 * (s & 1)));
        w[CENV + s] = bp[0xC0 + 2 * s] & 0xFF_FFFF;
        let aenv = bp[0xC1 + 2 * s] & 0xFF_FFFF;
        w[AENV + s] = aenv;
        w[ICMD + s] = bp[0x10 + s] & 0x1F_FFFF;
        // Each stage's two konstant selectors, in the register that also holds swap tables.
        w[KSEL + s / 2] |= bp[0xF6 + s / 2] & (0x3FF << (4 + 10 * (s & 1)));
        swaps |= 1 << (aenv & 3) | 1 << ((aenv >> 2) & 3);
    }
    // A swap table is the low bits of two of those registers; only those in use count.
    for table in 0..4 {
        if swaps & (1 << table) != 0 {
            w[KSEL + 2 * table] |= bp[0xF6 + 2 * table] & 15;
            w[KSEL + 2 * table + 1] |= bp[0xF7 + 2 * table] & 15;
        }
    }
    w[INDORDER] = bp[0x27] & ((1u32 << (6 * ind_stages)) - 1);
    w[ATEST] = bp[0xF3] & 0x00FF_0000;
    w[ZTEX] = bp[0xF5] & 15;
    let fog = bp[0xF1];
    if (fog >> 21) & 7 != 0 {
        w[FOG] = ((fog >> 20) & 15) | (((bp[0xE8] >> 10) & 1) << 4);
    }
    w[CALPHA] = bp[0x42] & 0x100;

    for c in 0..4 {
        w[CHAN + c] = xf[0x0E + c] & 0x7FFF;
    }
    let count = xf[0x3F].min(8) as usize;
    w[TGCOUNT] = count as u32;
    let dual = xf[0x12] & 1;
    w[XMISC] = dual | (u32::from(xf[0x26] != 0) << 1);
    for i in 0..count {
        // An emboss coordinate also has the light it is moved by.
        let info = xf[0x40 + i];
        w[TGINFO + i] = info & if info >> 4 & 7 == 1 { 0x3_FFF6 } else { 0x7FF6 };
        if dual != 0 {
            w[XMISC] |= ((xf[0x50 + i] >> 8) & 1) << (8 + i);
        }
    }
    w
}

/// What a background thread makes: the pipeline for `key`, specialised to `words` or, without them, generic.
pub struct Job {
    pub key: crate::renderer::PipelineKey,
    pub words: Option<Arc<Words>>,
    /// How many times a draw wanted it and had to do without: the busiest go first.
    pub need: Arc<AtomicU32>,
}

/// A pipeline a thread made, or why it could not.
pub struct Done {
    pub key: crate::renderer::PipelineKey,
    pub pipeline: Result<vk::Pipeline, String>,
}

struct Queue {
    jobs: Vec<Job>,
    /// How many specialised pipelines are being made.
    specialising: usize,
    stop: bool,
}

/// The most specialised pipelines made at once: they come in the middle of play, where the game
/// needs the processors. Generic ones come as the game starts, and take every thread there is.
const SPECIALISING: usize = if cfg!(any(target_os = "linux", target_os = "android")) { 2 } else { 3 };

/// Linux: the memory one compilation takes while it runs, in bytes. (Mesa's driver for AMD's
/// cards, RADV, takes some hundreds of megabytes for each pipeline of the uber shader, for a second
/// or two.)
#[cfg(any(target_os = "linux", target_os = "android"))]
const COMPILATION: u64 = 450 << 20;

/// How many pipelines may be made at once where `available` bytes of memory are free: no more
/// than a quarter of it for them all, and not more than four, which take 1.8 GB. Eight at once
/// took 3.6 GB as the game started for the first time.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn at_once(available: u64) -> usize {
    (available / 4 / COMPILATION).clamp(1, 4) as usize
}

/// How many of `wanted` compilations that go on beside the threads' own may run at once: on Linux
/// as many as there is memory for (see `at_once`).
pub(crate) fn beside(wanted: usize) -> usize {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let wanted = wanted.min(sb4_perf::system::available_memory().map_or(4, at_once));
    wanted.max(1)
}

/// Gives the system back the memory a compilation took. Linux's C library keeps what is freed for
/// the thread that had it, for good: with a compiling thread's peak of 400 MB kept for each, the
/// game held 1.3 GB that nothing used, and more with each new place's materials. (It takes 10 to
/// 20 ms, on the thread that compiled.)
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it only returns free memory, and may be called from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
    *LAST_GIVEN_BACK.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
}

/// When memory was last given back (see [`give_back`]).
static LAST_GIVEN_BACK: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Whether memory a compiling thread owes back is given back while it has more to compile: every
/// twenty seconds. Giving it back holds the C library's own locks for its 10 to 20 ms, in which
/// no thread takes or frees memory, the drawing thread among them: after each of the dozens of
/// pipelines a new place brings, it was a stall each time. It is given back once the thread has
/// nothing left to make, and now and then until then.
fn give_back_due() -> bool {
    LAST_GIVEN_BACK.lock().unwrap_or_else(|e| e.into_inner()).is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(20))
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// The threads compiling specialised pipelines.
pub struct Pool {
    shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// Linux: the threads as the system numbers them, each once it runs (0 before).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    ids: Vec<Arc<std::sync::atomic::AtomicI32>>,
    /// macOS: what lifts the threads while the drawing thread waits for one of them (see
    /// `hurry`), to be given back: one for each thread, none while they are not hurried.
    #[cfg(target_os = "macos")]
    lifted: Mutex<Vec<usize>>,
    pub done: Receiver<Done>,
}

impl Pool {
    /// How many threads to have: half the processors, within reason, and on Linux no more than
    /// there is memory for (see `at_once`).
    pub fn threads() -> usize {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let most = sb4_perf::system::available_memory().map_or(SPECIALISING, at_once);
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let most = usize::MAX;
        Self::threads_by_processors().min(most)
    }

    fn threads_by_processors() -> usize {
        std::thread::available_parallelism().map_or(SPECIALISING, |n| (n.get() / 2).clamp(SPECIALISING, 8))
    }

    /// Starts `threads` threads, making pipelines with `build` into `cache`, which they share.
    pub fn new(threads: usize, cache: vk::PipelineCache, build: impl Fn(&Job, vk::PipelineCache) -> Result<vk::Pipeline, String> + Send + Sync + 'static) -> Pool {
        let shared = Arc::new(Shared { queue: Mutex::new(Queue { jobs: Vec::new(), specialising: 0, stop: false }), wake: Condvar::new() });
        let (send, done) = std::sync::mpsc::channel();
        let build = Arc::new(build);
        #[cfg(target_os = "android")]
        priority::note_ordinary();
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let ids: Vec<Arc<std::sync::atomic::AtomicI32>> = (0..threads).map(|_| Arc::default()).collect();
        let threads = (0..threads)
            .filter_map(|n| {
                let (shared, send, build) = (shared.clone(), send.clone(), build.clone());
                #[cfg(any(target_os = "linux", target_os = "android"))]
                let id = ids[n].clone();
                std::thread::Builder::new()
                    .name(format!("pipelines {n}"))
                    .spawn(move || {
                        #[cfg(any(target_os = "linux", target_os = "android"))]
                        id.store(priority::this_thread(), Ordering::Release);
                        work(&shared, &send, &|job| build(job, cache))
                    })
                    .ok()
            })
            .collect();
        Pool {
            shared,
            threads,
            #[cfg(any(target_os = "linux", target_os = "android"))]
            ids,
            #[cfg(target_os = "macos")]
            lifted: Mutex::new(Vec::new()),
            done,
        }
    }

    pub fn push(&self, job: Job) {
        self.shared.queue.lock().unwrap().jobs.push(job);
        self.shared.wake.notify_one();
    }

    /// Takes back the job for `key` if no thread has begun it. Returns whether it did.
    pub fn take_back(&self, key: crate::renderer::PipelineKey) -> bool {
        let mut queue = self.shared.queue.lock().unwrap();
        let before = queue.jobs.len();
        queue.jobs.retain(|job| job.key != key);
        queue.jobs.len() < before
    }

    /// The threads take their turn with the drawing thread's (`on`: it waits for what one of them
    /// is making), or step back behind it again. (A step below everything else, on a PC busy with
    /// other work, a thread got no processor for a minute at a time, and the game stood still for
    /// as long, waiting for its one pipeline.)
    pub fn hurry(&self, on: bool) {
        #[cfg(windows)]
        for thread in &self.threads {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_BELOW_NORMAL};
            unsafe { SetThreadPriority(thread.as_raw_handle(), if on { THREAD_PRIORITY_ABOVE_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL }) };
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        for id in self.ids.iter().map(|id| id.load(Ordering::Acquire)).filter(|&id| id > 0) {
            priority::step_back(id, !on);
        }
        // macOS: the threads run in the utility class (see `lower_priority`), which the system
        // may keep on its slow processors and hold back while others are busy. While the drawing
        // thread waits for one of them, each is lifted to the class of work a person waits for,
        // and let down again after. (Never lifted, a Mac waited for its one pipeline at the
        // utility class's pace, as a PC did a step below everything else.)
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::thread::JoinHandleExt;
            const QOS_CLASS_USER_INITIATED: u32 = 0x19;
            unsafe extern "C" {
                fn pthread_override_qos_class_start_np(thread: libc_pthread_t, qos_class: u32, relative_priority: i32) -> *mut std::ffi::c_void;
                fn pthread_override_qos_class_end_np(lift: *mut std::ffi::c_void) -> i32;
            }
            #[allow(non_camel_case_types)]
            type libc_pthread_t = std::os::unix::thread::RawPthread;
            let mut lifted = self.lifted.lock().unwrap_or_else(|e| e.into_inner());
            if on && lifted.is_empty() {
                for thread in &self.threads {
                    // SAFETY: the thread is one of this pool's, joined only in `stop`, which lets
                    // the lift go first; what is returned is kept to be given back once.
                    let lift = unsafe { pthread_override_qos_class_start_np(thread.as_pthread_t(), QOS_CLASS_USER_INITIATED, 0) };
                    if !lift.is_null() {
                        lifted.push(lift as usize);
                    }
                }
            } else if !on {
                for lift in lifted.drain(..) {
                    // SAFETY: each was returned by the call above and is given back once.
                    unsafe { pthread_override_qos_class_end_np(lift as *mut std::ffi::c_void) };
                }
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "android", target_os = "macos")))]
        let _ = on;
    }

    /// Drops the jobs not yet started and waits for those under way.
    pub fn stop(&mut self) {
        self.drop_jobs();
        // (macOS: what lifted the threads is given back while they are still there.)
        #[cfg(target_os = "macos")]
        self.hurry(false);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }

    /// Drops the jobs not yet started and waits for those under way for `most` at most, as the
    /// program ends right after: one pipeline can take a driver many seconds, and the game stayed on
    /// the screen's list of programs for as long, or its restart waited for it.
    pub fn leave(mut self, most: std::time::Duration) {
        self.drop_jobs();
        let until = std::time::Instant::now() + most;
        while self.threads.iter().any(|t| !t.is_finished()) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // (What they are at goes with the program.)
        #[cfg(target_os = "macos")]
        self.hurry(false);
        self.threads.clear();
    }

    fn drop_jobs(&self) {
        let mut queue = self.shared.queue.lock().unwrap();
        queue.stop = true;
        queue.jobs.clear();
        drop(queue);
        self.shared.wake.notify_all();
    }
}

fn work(shared: &Shared, send: &Sender<Done>, build: &dyn Fn(&Job) -> Result<vk::Pipeline, String>) {
    lower_priority();
    // (Whether a compilation of this thread's took memory not yet given back.)
    let mut owed = false;
    let mut queue = shared.queue.lock().unwrap();
    loop {
        if queue.stop {
            return;
        }
        // The job wanted most, the oldest of those.
        let full = queue.specialising >= SPECIALISING;
        let best = queue.jobs.iter().enumerate().filter(|(_, j)| j.words.is_none() || !full).max_by_key(|(i, j)| (j.need.load(Ordering::Relaxed), std::cmp::Reverse(*i))).map(|(i, _)| i);
        if let Some(i) = best {
            let job = queue.jobs.remove(i);
            let special = usize::from(job.words.is_some());
            queue.specialising += special;
            drop(queue);
            let building = sb4_perf::timing();
            let began = std::time::Instant::now();
            let pipeline = build(&job);
            // (One the cache had took no memory to speak of.)
            owed |= began.elapsed() > std::time::Duration::from_millis(100);
            sb4_perf::slow(if special > 0 { "pipeline for a material made" } else { "generic pipeline made" }, building);
            let sent = send.send(Done { key: job.key, pipeline });
            queue = shared.queue.lock().unwrap();
            queue.specialising -= special;
            if sent.is_err() {
                return;
            }
            if special > 0 && !queue.jobs.is_empty() {
                // A thread may be waiting for there to be room for another.
                shared.wake.notify_one();
            }
            if owed && (queue.jobs.is_empty() || give_back_due()) {
                drop(queue);
                give_back();
                owed = false;
                queue = shared.queue.lock().unwrap();
            }
            continue;
        }
        queue = shared.wake.wait(queue).unwrap();
    }
}

/// The compiling threads must not take the game's own work from it. One step down is enough for
/// that: the lowest priority of all could leave one that holds a lock of the driver or of the
/// memory allocator waiting for a processor for as long as the others are busy, with whoever needs that lock.
pub(crate) fn lower_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    #[cfg(target_os = "macos")]
    {
        // The utility class: below the game's own threads, above the background work.
        const QOS_CLASS_UTILITY: u32 = 0x11;
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
        }
        // SAFETY: only the calling thread's own class is set.
        unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    priority::step_back(priority::this_thread(), true);
}

/// Linux: how a thread steps back behind the others. As batch work it takes a processor from no
/// thread that runs, which anyone may ask for and take back. A lower share of the processors
/// (its niceness, which Linux keeps for each thread) is only for who may raise it again: by
/// default a program may not, and the game would wait for its one pipeline at the low share.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) mod priority {
    /// A third of an ordinary thread's share of a processor that both want.
    const NICE: i32 = 5;

    /// The calling thread, as the system numbers it.
    pub fn this_thread() -> i32 {
        // SAFETY: it has no preconditions.
        unsafe { libc::syscall(libc::SYS_gettid) as i32 }
    }

    /// The niceness of the program's ordinary threads (its first one's).
    #[cfg(target_os = "linux")]
    fn ordinary() -> i32 {
        // SAFETY: only reads it.
        unsafe { libc::getpriority(libc::PRIO_PROCESS, libc::getpid() as libc::id_t) }
    }

    /// On Android the first thread is the app's own, which the system raises while the app is in
    /// front: the compiling threads, set a step behind that, would be ahead of the game. The
    /// niceness of the thread that starts them is taken (see [`note_ordinary`]).
    #[cfg(target_os = "android")]
    fn ordinary() -> i32 {
        ORDINARY.load(std::sync::atomic::Ordering::Relaxed)
    }
    #[cfg(target_os = "android")]
    static ORDINARY: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

    /// The calling thread's niceness is an ordinary thread's.
    #[cfg(target_os = "android")]
    pub fn note_ordinary() {
        // SAFETY: only reads the calling thread's.
        ORDINARY.store(unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether a thread that is nicer may go back to niceness `to` (see `RLIMIT_NICE` in
    /// getrlimit(2)).
    fn may_go_back(to: i32) -> bool {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: the call fills in the structure.
        unsafe { libc::getrlimit(libc::RLIMIT_NICE, &mut limit) == 0 && i64::try_from(limit.rlim_cur).unwrap_or(i64::MAX) >= i64::from(20 - to) }
    }

    /// Thread `id` of this program steps back behind the others (`back`), or takes its turn
    /// with them again.
    pub fn step_back(id: i32, back: bool) {
        let ordinary = ordinary();
        // SAFETY: both only set how the thread is scheduled; for one that has ended they fail.
        unsafe {
            let policy = if back { libc::SCHED_BATCH } else { libc::SCHED_NORMAL };
            libc::sched_setscheduler(id, policy, &libc::sched_param { sched_priority: 0 });
            if may_go_back(ordinary) {
                libc::setpriority(libc::PRIO_PROCESS, id as libc::id_t, (ordinary + if back { NICE } else { 0 }).min(19));
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn a_thread_that_stepped_back_takes_its_turn_again() {
        std::thread::spawn(|| {
            let id = this_thread();
            let now = || unsafe { (libc::sched_getscheduler(id), libc::getpriority(libc::PRIO_PROCESS, id as libc::id_t)) };
            let before = now();
            assert_eq!(before.0, libc::SCHED_NORMAL);
            step_back(id, true);
            assert_eq!(now(), (libc::SCHED_BATCH, if may_go_back(before.1) { (before.1 + NICE).min(19) } else { before.1 }));
            step_back(id, false);
            assert_eq!(now(), before);
        })
        .join()
        .unwrap();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop();
    }
}

/// FNV-1a over bytes: identifies the shader a cache was made for (and guarded a version 1 file's
/// contents).
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3))
}

/// Guards a version 2 file's contents: four independent lanes, 32 bytes a step, which checks a
/// cache of a hundred megabytes in milliseconds (FNV-1a, a byte at a time, took a tenth of a
/// second at each start and again at each exit). Its own, so that no other change moves it.
fn guard(bytes: &[u8]) -> u64 {
    const M: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut lanes = [0x243F_6A88_85A3_08D3u64, 0x1319_8A2E_0370_7344, 0xA409_3822_299F_31D0, 0x082E_FA98_EC4E_6C89];
    let mut blocks = bytes.chunks_exact(32);
    for b in &mut blocks {
        for (i, lane) in lanes.iter_mut().enumerate() {
            let v = u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap());
            *lane = (*lane ^ v).wrapping_mul(M).rotate_left(29);
        }
    }
    let mut h = (bytes.len() as u64).wrapping_mul(M);
    for lane in lanes {
        h = (h.rotate_left(17) ^ lane).wrapping_mul(M);
    }
    for &b in blocks.remainder() {
        h = (h.rotate_left(8) ^ u64::from(b)).wrapping_mul(M);
    }
    h ^ (h >> 31)
}

const CACHE_MAGIC: &[u8; 4] = b"SB4P";
/// 1: contents guarded by FNV-1a (still read); 2: by `guard`.
const CACHE_VERSION: u32 = 2;
/// Magic, version, shader hash, data hash, data length.
const CACHE_HEADER: usize = 4 + 4 + 8 + 8 + 8;

/// A pipeline cache as saved: the file's bytes, of which the data follow the header.
#[derive(Default)]
pub struct Saved {
    bytes: Vec<u8>,
    /// The data's length and `guard`, when it is a version 2 file: data the same as this need
    /// not be written again.
    pub guarded: Option<(usize, u64)>,
}

impl Saved {
    /// The data for the driver: empty when there was none, or none fit to use.
    pub fn data(&self) -> &[u8] {
        self.bytes.get(CACHE_HEADER..).unwrap_or_default()
    }
}

/// How `data`, written to a file now, is known again as unchanged (see [`unchanged`]).
#[cfg(target_os = "android")]
pub fn guarded(data: &[u8]) -> (usize, u64) {
    (data.len(), guard(data))
}

/// Whether `data` is what a file read with `guarded` (see [`Saved::guarded`]) held, so that
/// writing it again would change nothing.
pub fn unchanged(guarded: Option<(usize, u64)>, data: &[u8]) -> bool {
    guarded.is_some_and(|(len, hash)| data.len() == len && guard(data) == hash)
}

/// The pipeline cache saved at `path` for this device (`id`: see `Gpu::cache_id`) and this shader,
/// or nothing when there is none, it is for another device or shader, or it is damaged.
pub fn load_cache(path: &Path, id: &[u8; 24], shader: &[u8]) -> Saved {
    let Ok(bytes) = std::fs::read(path) else { return Saved::default() };
    let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let header = bytes.len() >= CACHE_HEADER && &bytes[..4] == CACHE_MAGIC && word(8) == fnv(shader) && word(24) == (bytes.len() - CACHE_HEADER) as u64;
    let version = if header { u32::from_le_bytes(bytes[4..8].try_into().unwrap()) } else { 0 };
    let data = &bytes[CACHE_HEADER.min(bytes.len())..];
    // The Vulkan header: its length, version 1, then the vendor, device and cache identifiers.
    let device = data.len() >= 32
        && u32::from_le_bytes(data[..4].try_into().unwrap()) >= 32
        && data[4..8] == 1u32.to_le_bytes()
        && data[8..32] == id[..];
    if !device {
        return Saved::default();
    }
    let guarded = match version {
        1 if word(16) == fnv(data) => None,
        2 if word(16) == guard(data) => Some((data.len(), word(16))),
        _ => return Saved::default(),
    };
    Saved { bytes, guarded }
}

/// Writes the pipeline cache `data` to `path` in one piece: a damaged file never replaces a good one.
pub fn save_cache(path: &Path, shader: &[u8], data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut header = Vec::with_capacity(CACHE_HEADER);
    header.extend_from_slice(CACHE_MAGIC);
    header.extend_from_slice(&CACHE_VERSION.to_le_bytes());
    header.extend_from_slice(&fnv(shader).to_le_bytes());
    header.extend_from_slice(&guard(data).to_le_bytes());
    header.extend_from_slice(&(data.len() as u64).to_le_bytes());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Another run may be writing its own at the same time: each has a file of its own to write first.
    let mut temporary: PathBuf = path.into();
    temporary.set_extension(format!("{}.tmp", std::process::id()));
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(&header)?;
        file.write_all(data)
    });
    written.and_then(|()| std::fs::rename(&temporary, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn no_more_pipelines_are_made_at_once_than_there_is_memory_for() {
        assert_eq!([0, 2 << 30, 4 << 30, 8 << 30, 64 << 30].map(at_once), [1, 1, 2, 4, 4]);
    }

    #[test]
    fn unused_stages_and_lights_leave_no_trace() {
        let mut bp = vec![0u32; 256];
        let mut xf = vec![0u32; 0x58];
        // Two stages.
        bp[0] = 1 << 10;
        bp[0xC0] = 0x0F_0ABC;
        bp[0xC1] = 0x08_0123;
        let a = words(&bp, &xf);
        // Stage 5's registers, and a texture coordinate past the count, change nothing.
        bp[0xC0 + 10] = 0x123456;
        xf[0x40 + 3] = 0x7FFF;
        assert_eq!(a, words(&bp, &xf));
        // Values (colours and references) are not in the words, shapes are.
        bp[0xF3] = 0x0012_00FF;
        let b = words(&bp, &xf);
        assert_ne!(a, b);
        bp[0xF3] = 0x0012_0000;
        assert_eq!(b, words(&bp, &xf));
    }

    /// A frame drawn between two game frames has its projection's six values blended (see
    /// `interpolate`), and its materials are those of the game frame (`Renderer::material`).
    #[test]
    fn the_projections_values_are_not_part_of_a_material() {
        let bp = vec![0u32; 256];
        let mut xf: Vec<u32> = (0..0x58).map(|n| 0x0101_0101 * n).collect();
        xf[0x3F] = 8;
        let a = words(&bp, &xf);
        for value in &mut xf[0x20..0x26] {
            *value = !*value;
        }
        assert_eq!(a, words(&bp, &xf));
        // Its kind is.
        xf[0x26] = 0;
        assert_ne!(a, words(&bp, &xf));
    }

    #[test]
    fn an_emboss_coordinate_keeps_its_source_and_its_light() {
        let bp = vec![0u32; 256];
        let mut xf = vec![0u32; 0x58];
        xf[0x3F] = 2;
        // Coordinate 1 is coordinate 0 moved by light 5.
        xf[0x41] = 1 << 4 | 5 << 15;
        let a = words(&bp, &xf);
        assert_eq!(a[TGINFO + 1], 1 << 4 | 5 << 15);
        xf[0x41] = 1 << 4 | 6 << 15;
        assert_ne!(a, words(&bp, &xf));
        // For any other kind of coordinate those bits mean nothing.
        xf[0x41] = 5 << 15;
        let plain = words(&bp, &xf);
        xf[0x41] = 6 << 15;
        assert_eq!(plain, words(&bp, &xf));
    }

    #[test]
    fn the_shader_has_a_constant_for_every_word() {
        let spv = include_bytes!("../shaders/uber.spv");
        let words: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let (mut at, mut ids) = (5, Vec::new());
        while at < words.len() {
            let (op, len) = (words[at] & 0xFFFF, (words[at] >> 16) as usize);
            // OpDecorate <target> SpecId <number>
            if op == 71 && words[at + 2] == 1 {
                ids.push(words[at + 3]);
            }
            at += len;
        }
        ids.sort();
        assert_eq!(ids, (0..=WORDS as u32).collect::<Vec<_>>());
    }

    #[test]
    fn a_damaged_cache_is_ignored() {
        let dir = std::env::temp_dir().join(format!("sb4-cache-test-{}", std::process::id()));
        let path = dir.join("pipelines.bin");
        let mut id = [7u8; 24];
        id[..4].copy_from_slice(&1u32.to_le_bytes());
        let mut data = vec![0u8; 64];
        data[..4].copy_from_slice(&32u32.to_le_bytes());
        data[4..8].copy_from_slice(&1u32.to_le_bytes());
        data[8..32].copy_from_slice(&id);
        save_cache(&path, b"shader", &data).unwrap();
        let saved = load_cache(&path, &id, b"shader");
        assert_eq!(saved.data(), data);
        // The same data again need not be written; other data must.
        assert!(unchanged(saved.guarded, &data));
        let mut more = data.clone();
        more[40] ^= 1;
        assert!(!unchanged(saved.guarded, &more));
        assert!(!unchanged(saved.guarded, &data[..63]));
        assert!(load_cache(&path, &id, b"another shader").data().is_empty());
        let mut other = id;
        other[20] = 0;
        assert!(load_cache(&path, &other, b"shader").data().is_empty());
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(load_cache(&path, &id, b"shader").data().is_empty());
        std::fs::write(&path, b"junk").unwrap();
        assert!(load_cache(&path, &id, b"shader").data().is_empty());
        assert!(load_cache(&dir.join("missing.bin"), &id, b"shader").data().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file written before the faster guard (version 1, FNV-1a) is still read, and is written
    /// again (as version 2) however little changed.
    #[test]
    fn a_version_1_cache_is_still_read() {
        let dir = std::env::temp_dir().join(format!("sb4-cache-v1-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pipelines.bin");
        let id = [3u8; 24];
        let mut data = vec![5u8; 80];
        data[..4].copy_from_slice(&32u32.to_le_bytes());
        data[4..8].copy_from_slice(&1u32.to_le_bytes());
        data[8..32].copy_from_slice(&id);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(CACHE_MAGIC);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&fnv(b"shader").to_le_bytes());
        bytes.extend_from_slice(&fnv(&data).to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&data);
        std::fs::write(&path, &bytes).unwrap();
        let saved = load_cache(&path, &id, b"shader");
        assert_eq!(saved.data(), data);
        assert!(!unchanged(saved.guarded, &data));
        // Version 1's guard does not pass for version 2, nor the other way round.
        bytes[4..8].copy_from_slice(&2u32.to_le_bytes());
        std::fs::write(&path, &bytes).unwrap();
        assert!(load_cache(&path, &id, b"shader").data().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
