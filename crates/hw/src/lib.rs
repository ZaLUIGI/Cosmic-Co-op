//! The console behind the recompiled code: guest threads, interrupts, timers, hardware
//! registers, and the system-software services the game's SDK calls.
#![deny(unsafe_op_in_unsafe_fn)]

#[macro_use(eprintln)]
extern crate sb4_runtime;

pub mod boot;
mod bus;
pub mod crash;
pub mod diag;
mod dsp;
mod exi;
pub use sb4_gx as gx;
pub mod ios;
mod ipc;
mod irq;
mod nand;
pub mod report;
pub mod saves;
pub mod mods;
mod riivolution;
pub mod sched;
mod timers;

pub use bus::AudioSink;
pub use sb4_audio::dac::Surround;
use bus::Bus;
use irq::Irq;
use sb4_runtime::clock;
use sb4_runtime::cpu::{TIMEBASE_HZ, install_idle_hook, install_poll_hook, install_spr_hook};
use sb4_runtime::{Cpu, Mem};
use sched::Sched;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use timers::{Event, Timers};

/// Addresses of the guest OS routines the runtime calls into.
#[derive(Clone, Copy, Debug)]
pub struct GuestOs {
    /// The external-interrupt dispatcher: `(exception number, context)`.
    pub dispatch_interrupt: u32,
    /// The decrementer (alarm) handler: `(exception number, context)`.
    pub decrementer_callback: u32,
}

#[derive(Clone, Debug)]
pub struct Paths {
    /// The extracted game partition (`sys/`, `files/`).
    pub disc: PathBuf,
    /// The disc's file table, and the files served in place of its own.
    pub patches: std::sync::Arc<sb4_disc::Patches>,
    /// Host folder standing in for the console's internal storage.
    pub nand: PathBuf,
    /// Where the game's save as it was is kept before the game replaces it (see [`saves`]):
    /// the folder, and the save's file name in the title's data folder. `None`: no backups.
    pub save_backups: Option<(PathBuf, String)>,
    /// The console's language, as its number for it (1 English, 3 French, 4 Spanish), set in
    /// the console's settings at every start. `None`: as the settings have it.
    pub language: Option<u8>,
    /// The console's surround, and what the audio program makes of it: the console is set to
    /// surround (else stereo) at every start where it is not [`Surround::Off`].
    pub surround: Surround,
}

pub struct Machine {
    mem: Mem,
    os: GuestOs,
    irq: Irq,
    sched: Sched,
    timers: Timers,
    pub(crate) bus: Bus,
    /// Decrementer value and the guest time it was written at.
    decrementer: Mutex<(u32, u64)>,
    on_attention: fn(),
}

static MACHINE: OnceLock<Machine> = OnceLock::new();

/// When the display's next field starts, in guest time (0 before the first is timed). Kept
/// outside the locks, for the frame sink to read.
static NEXT_FIELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the display is to hold its next field back (see [`set_field_gate`]), and since when
/// it has (guest time, 0 while it has not).
static FIELD_GATE: OnceLock<fn() -> bool> = OnceLock::new();
static HELD_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How often a held field looks again, and the longest it is held, in guest nanoseconds.
const GATE_LOOK: u64 = 1_000_000;
const GATE_MOST: u64 = 1_000_000_000;

/// Has the display hold its next field back while `gate` says so (the renderer has no room for
/// another frame): the game, which waits for the field before it starts its next frame, waits
/// there, where its interrupts are taken, and not as it hands that frame over, where they are
/// not (in a store to the graphics registers). Its sound goes on meanwhile: held up as it
/// handed frames over, it missed queueing its sound buffers, and the music stuttered or broke
/// off while the renderer fell behind, as in a level's first moments. (A second at most: then
/// the field comes, and the frame is waited for as it is handed over.)
pub fn set_field_gate(gate: fn() -> bool) {
    let _ = FIELD_GATE.set(gate);
}

/// Whether the field due now is held back (see [`set_field_gate`]).
fn field_held(now: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(gate) = FIELD_GATE.get() else { return false };
    let since = HELD_SINCE.load(Relaxed);
    if gate() && (since == 0 || now.saturating_sub(since) < GATE_MOST) {
        if since == 0 {
            HELD_SINCE.store(now.max(1), Relaxed);
        }
        return true;
    }
    HELD_SINCE.store(0, Relaxed);
    false
}

fn set_next_field(at: u64) {
    NEXT_FIELD.store(at.max(1), std::sync::atomic::Ordering::Relaxed);
}

/// When the display starts its next field, by the host's clock: when the console would first
/// show a frame the game finishes now. `None` before the display runs, and while the game is
/// held still (no field is coming).
pub fn next_field() -> Option<Instant> {
    let at = NEXT_FIELD.load(std::sync::atomic::Ordering::Relaxed);
    if at == 0 {
        return None;
    }
    clock::host_time(at)
}

/// Holds the game still, or lets it go on: the guest's clock stops, and with it the display's
/// fields, the alarms, the audio DMA and the time base. Guest code runs on until it waits for
/// one of those, which is within the frame it is in, and goes on from there afterwards with
/// nothing to catch up on.
pub fn set_held(held: bool) {
    clock::set_held(held);
}

/// Whether the game is held still.
pub fn is_held() -> bool {
    clock::is_held()
}

/// How fast the game runs, in thousandths of its own speed (1000: as the console runs it).
pub fn set_speed(speed: u32) {
    clock::set_speed(speed);
}

pub(crate) fn machine() -> &'static Machine {
    MACHINE.get().expect("machine is installed")
}

/// Special-purpose registers with behavior: the decrementer counts down in time-base ticks and
/// interrupts when it passes zero.
fn spr_hook(_cpu: &mut Cpu, spr: u32, write: Option<u32>) -> Option<u32> {
    const DEC: u32 = 22;
    if spr != DEC {
        return None;
    }
    let m = machine();
    let mut dec = m.decrementer.lock().unwrap();
    match write {
        Some(value) => {
            let now = clock::now();
            *dec = (value, now);
            if value < 0x8000_0000 {
                m.timers.schedule(Event::Decrementer, now + clock::nanos(value as u64 + 1));
            } else {
                m.timers.cancel(Event::Decrementer);
            }
            Some(0)
        }
        None => {
            let elapsed = clock::ticks(clock::now().saturating_sub(dec.1)) as u32;
            Some(dec.0.wrapping_sub(elapsed))
        }
    }
}

#[cfg(windows)]
fn raise_timer_resolution() {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(period_ms: u32) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn SetProcessInformation(process: *mut core::ffi::c_void, class: i32, information: *const PowerThrottling, size: u32) -> i32;
    }
    /// `PROCESS_POWER_THROTTLING_STATE`: which policies the process decides itself, and what it wants of them.
    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control: u32,
        state: u32,
    }
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const IGNORE_TIMER_RESOLUTION: u32 = 4;
    // Windows 11 goes back to coarse sleeps while a program's window is covered or silent, unless
    // it says otherwise. (Older ones know no such policy and refuse, which is as well.)
    let honoured = PowerThrottling { version: 1, control: IGNORE_TIMER_RESOLUTION, state: 0 };
    // Sleeps default to ~15 ms granularity, far too coarse for 60 Hz video timing.
    unsafe {
        timeBeginPeriod(1);
        SetProcessInformation(GetCurrentProcess(), PROCESS_POWER_THROTTLING, &honoured, size_of::<PowerThrottling>() as u32);
    }
}

/// Keeps macOS from napping the process or coalescing its timers while the game runs: the
/// video field and the audio frames are timed in milliseconds.
#[cfg(target_os = "macos")]
fn raise_timer_resolution() {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};
    static ACTIVITY: OnceLock<usize> = OnceLock::new();
    ACTIVITY.get_or_init(|| {
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, ns_string!("The game is running"));
        // The token ends the activity when it is released, so it is kept for the whole process.
        objc2::rc::Retained::into_raw(token).cast::<()>() as usize
    });
}

#[cfg(not(any(windows, target_os = "macos")))]
fn raise_timer_resolution() {}

/// What the timer thread and the threads that run the game's code do first: where the system
/// has a way to ask, they are scheduled ahead of background work, as they must keep their pace
/// (macOS), or woken from a sleep when it is over and not up to 50 microseconds later, put
/// together with other programs' (Linux), and they are given a stack to report a fault from.
pub(crate) fn start_thread() {
    crash::prepare_thread();
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
        }
        /// `QOS_CLASS_USER_INTERACTIVE`.
        const USER_INTERACTIVE: u32 = 0x21;
        // SAFETY: the call only sets the scheduling class of the thread it is made on.
        unsafe { pthread_set_qos_class_self_np(USER_INTERACTIVE, 0) };
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: the call only sets how exactly the calling thread's sleeps end, in nanoseconds.
    unsafe {
        libc::prctl(libc::PR_SET_TIMERSLACK, 1 as libc::c_ulong);
    }
}

/// Reads the running title's identity from the extracted disc and prepares internal storage.
fn title_environment(paths: &Paths) -> std::io::Result<ios::Environment> {
    let tmd = boot::read_file(&paths.disc.join("tmd.bin"), 0x194)?;
    let ticket = boot::read_file(&paths.disc.join("ticket.bin"), 0)?;
    let boot = boot::read_file(&paths.disc.join("sys").join("boot.bin"), 0x20)?;
    let id = u64::from_be_bytes(tmd[0x18C..0x194].try_into().unwrap());
    let maker = &boot[4..6];
    let saves = std::fs::create_dir_all(&paths.nand).and_then(|()| nand::take(&paths.nand)).and_then(|()| nand::prepare(&paths.nand, ios::es::Title::dir(id).trim_start_matches('/')));
    saves.map_err(|e| std::io::Error::new(e.kind(), format!("{e} (the folder of the saves, {})", paths.nand.display())))?;
    if let Some(language) = paths.language {
        match nand::set_language(&paths.nand, language) {
            Ok(Some(before)) => eprintln!("the console's language is now {language} (it was {before})"),
            Ok(None) => {}
            Err(e) => eprintln!("the console's language could not be set ({e}); the game starts in the one it had"),
        }
    }
    let sound = if paths.surround == Surround::Off { nand::SOUND_STEREO } else { nand::SOUND_SURROUND };
    match nand::set_sound(&paths.nand, sound) {
        Ok(Some(before)) => eprintln!("the console's sound setting is now {} (it was {before})", if sound == nand::SOUND_SURROUND { "surround" } else { "stereo" }),
        Ok(None) => {}
        Err(e) => eprintln!("the console's sound setting could not be set ({e}); the game starts with the one it had"),
    }
    // What a crash in the middle of a write left behind: the files are as they were before it.
    ios::fs::remove_unfinished_writes(&paths.nand);
    // A mod's save of its own, in its folder: the player's is left as it is.
    let title_data = format!("{}/data", ios::es::Title::dir(id));
    let mod_save = mods::save().and_then(|save| match mod_save_folder(&paths.nand.join(title_data.trim_start_matches('/')), save) {
        Ok(()) => {
            ios::fs::keep_save_in(&title_data, save.dir.clone());
            eprintln!("[mods] the game's save is kept in {} while {} is on", save.dir.display(), save.from);
            Some(())
        }
        Err(e) => {
            eprintln!("[mods] the save of {} could not be made ready in {} ({e}): it is not used, and the game is not started on your own save in its place", save.from, save.dir.display());
            None
        }
    });
    if mods::save().is_some() && mod_save.is_none() {
        return Err(std::io::Error::other("a mod's own save could not be made ready (see the log)"));
    }
    Ok(ios::Environment {
        nand: paths.nand.clone(),
        disc: paths.disc.clone(),
        patches: paths.patches.clone(),
        title: std::sync::Arc::new(ios::es::Title { id, tmd, ticket }),
        group_id: u16::from_be_bytes([maker[0], maker[1]]),
        // (A mod's save is not put among the player's backups, where it could be put back
        // over the player's own.)
        save_backups: paths
            .save_backups
            .as_ref()
            .filter(|_| mod_save.is_none())
            .map(|(dir, file)| std::sync::Arc::new(saves::SaveBackups::new(dir.clone(), &format!("{}/data/{file}", ios::es::Title::dir(id))))),
    })
}

/// Has the game keep its save in `folder`, in place of the one its storage has for it, and the
/// save as it was before each play in `backups`. A game that runs reads it when it next loads.
pub fn keep_saves_in(folder: PathBuf, backups: PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(&folder)?;
    nand::stand_in_banner(&folder)?;
    ios::fs::remove_unfinished_writes(&folder);
    let backups = std::sync::Arc::new(saves::SaveBackups::new(backups, &format!("{SAVE_FOLDER}/GameData.bin")));
    ios::fs::keep_saves_in(SAVE_FOLDER.into(), folder, backups);
    Ok(())
}

/// Where the game keeps its save in the console's storage.
pub const SAVE_FOLDER: &str = "/title/00010000/53423445/data";

/// The time where the player is, in seconds of the console's clock.
pub fn console_seconds() -> u64 {
    exi::console_seconds().into()
}

/// Makes `save`'s folder ready: there, with the player's save from `player` copied in first
/// when the mod asks for that and the folder has no save yet (the whole save, or none of it).
fn mod_save_folder(player: &std::path::Path, save: &riivolution::SaveFolder) -> std::io::Result<()> {
    std::fs::create_dir_all(&save.dir)?;
    // A mod's folder unpacked from an archive made on Windows can have its files and folders
    // read-only (as the archive kept them, which a Linux unpacker honours): the game could make
    // no save there. It is the mod's folder, not the player's own save, so it is made writable.
    for path in std::iter::once(save.dir.clone()).chain(std::fs::read_dir(&save.dir)?.flatten().map(|e| e.path())) {
        if make_writable(&path)? {
            eprintln!("[mods] {} was read-only, as the mod's archive had it: made writable for the mod's save", path.display());
        }
    }
    // What a crash in the middle of a write left there, as in the console's own folders.
    ios::fs::remove_unfinished_writes(&save.dir);
    let unfinished = |e: &std::fs::DirEntry| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_string_lossy().ends_with(ios::fs::WRITING_SUFFIX);
    let there = std::fs::read_dir(&save.dir)?.collect::<std::io::Result<Vec<_>>>()?;
    if save.clone && there.iter().all(unfinished) {
        // Copied into a folder beside it, which then takes its place: a copy that stops
        // partway leaves the folder as it was, to be copied whole the next time.
        let mut name = save.dir.file_name().unwrap_or_default().to_os_string();
        name.push(".copying");
        let copying = save.dir.with_file_name(name);
        if copying.is_dir() {
            std::fs::remove_dir_all(&copying)?;
        }
        std::fs::create_dir(&copying)?;
        let copied = (|| {
            match std::fs::read_dir(player) {
                Ok(files) => {
                    for entry in files {
                        let entry = entry?;
                        if entry.file_type()?.is_file() && !unfinished(&entry) {
                            std::fs::copy(entry.path(), copying.join(entry.file_name()))?;
                        }
                    }
                }
                // (No save yet: the mod starts from none.)
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            // (What is left there is unfinished writes into a save that was never made.)
            for entry in &there {
                std::fs::remove_file(entry.path())?;
            }
            std::fs::remove_dir(&save.dir)?;
            std::fs::rename(&copying, &save.dir)
        })();
        if let Err(e) = copied {
            let _ = std::fs::remove_dir_all(&copying);
            let _ = std::fs::create_dir_all(&save.dir);
            return Err(e);
        }
        eprintln!("[mods] your save was copied into {} for the mod to start from", save.dir.display());
    }
    // (A save the mod came with, or one put there by hand: as in the console's own folder.)
    if let Err(e) = nand::stand_in_banner(&save.dir) {
        eprintln!("[mods] no banner.bin could be put beside the save in {}: {e}", save.dir.display());
    }
    Ok(())
}

/// Makes the file or folder at `path` writable by its owner (a link is left as it is): whether it
/// was not.
fn make_writable(path: &std::path::Path) -> std::io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.permissions().readonly() {
        return Ok(false);
    }
    let mut permissions = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The owner's write (and a folder's way in), nothing for anyone else.
        permissions.set_mode(permissions.mode() | if meta.is_dir() { 0o700 } else { 0o200 });
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions)?;
    Ok(true)
}

/// How the program is ended with an exit code, when not simply by the thread that wants to.
pub static EXIT: OnceLock<fn(i32) -> !> = OnceLock::new();

/// Sets up the machine around `mem`. Call once, before running guest code.
pub fn install(mem: Mem, os: GuestOs, paths: Paths, on_attention: fn()) -> std::io::Result<()> {
    let environment = title_environment(&paths)?;
    let machine = Machine {
        mem,
        os,
        irq: Irq::default(),
        sched: Sched::default(),
        timers: Timers::default(),
        bus: Bus::default(),
        decrementer: Mutex::new((0xFFFF_FFFF, clock::now())),
        on_attention,
    };
    if MACHINE.set(machine).is_err() {
        panic!("machine installed twice");
    }
    let m = self::machine();
    m.bus.dsp.lock().unwrap().set_surround(paths.surround);
    m.bus.hollywood.lock().unwrap().ipc.ios.configure(environment);
    sb4_runtime::mem::install_hardware(m);
    install_poll_hook(sched::poll);
    install_idle_hook(sched::idle);
    install_spr_hook(spr_hook);

    // A host panic on a guest thread would otherwise strand every other guest thread. (The
    // hook in place may be the crash reports' own, which reports at once: the message is
    // printed as before it, and the report made below, with the guest's state in it.)
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !crash::print_panic(info) {
            earlier(info);
        }
        sched::with_current_cpu(|cpu| {
            eprintln!("guest state at the failure:");
            diag::dump_cpu(cpu);
        });
        // Kept as a file too (see `crash`), with the lines above in it.
        crash::report_panic(info);
        // On the window's thread where there is one: ended from another while that is in the
        // graphics driver, the process may never be gone. Not waited for longer than a little.
        if let Some(exit) = EXIT.get() {
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(5));
                std::process::exit(101);
            });
            exit(101);
        }
        std::process::exit(101);
    }));

    set_clock();
    raise_timer_resolution();
    clock::on_change(|| self::machine().timers.clock_changed());
    let first = clock::now() + bus::FIELD_NANOS;
    set_next_field(first);
    m.timers.schedule(Event::VideoField, first);
    std::thread::Builder::new()
        .name("timers".into())
        .spawn(move || {
            start_thread();
            m.timers.run(|event, due| match event {
                Event::Decrementer => m.irq.fire_decrementer(),
                Event::VideoField => {
                    let now = clock::now();
                    if field_held(now) {
                        m.timers.schedule(Event::VideoField, now + GATE_LOOK);
                        return;
                    }
                    // Keep a steady cadence, but do not try to catch up after a long stall.
                    let next = due + bus::FIELD_NANOS;
                    let next = if next > now { next } else { now + bus::FIELD_NANOS };
                    set_next_field(next);
                    m.video_field();
                    m.timers.schedule(Event::VideoField, next);
                }
                Event::AudioFrame => m.audio_frame(due),
            })
        })
        .expect("spawn timer thread");
    Ok(())
}

/// Sets the console's clock to the player's own, as the console's menu does before it starts a
/// game. Call before guest code runs.
pub fn set_clock() {
    sb4_runtime::cpu::set_time_base(u64::from(exi::console_seconds()) * TIMEBASE_HZ);
}

/// Asks the running guest thread to print its state at its next poll point, then calls the
/// `on_attention` callback given to [`install`].
pub fn request_state_dump() {
    machine().irq.request_attention();
}

/// VR's full dive: the head's turn the game's camera is turned by now (see
/// `sb4_gx::frame::set_vr_head`).
pub fn set_vr_head(head: Option<[f32; 4]>) {
    sb4_gx::frame::set_vr_head(head);
}

/// VR's full dive, the window in third person: the game's own camera now (see
/// `sb4_gx::frame::set_vr_third_person`).
pub fn set_vr_third_person(third: Option<([f32; 12], f32)>) {
    sb4_gx::frame::set_vr_third_person(third);
}

/// Waits until the game has finished a save it is in the middle of, a few seconds at most: ended
/// there, it would leave half a save behind.
pub fn finish_saving() {
    finish_saving_while(|| {});
}

/// [`finish_saving`] on the thread that draws: `meanwhile` is called again and again, and takes the
/// frames the game goes on to make.
pub fn finish_saving_while(mut meanwhile: impl FnMut()) {
    if !ios::fs::saving() {
        return;
    }
    // Held still (the settings menu is open), the game would never finish it.
    clock::set_held(false);
    let since = Instant::now();
    while ios::fs::saving() && since.elapsed() < Duration::from_secs(3) {
        meanwhile();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// For a game that is about to end for a restart, after [`finish_saving`]: holds the game still, so
/// that it starts no save, and lets go of the save's storage, which the next game takes at once.
pub fn hand_over_saves() {
    clock::set_held(true);
    nand::release();
}

/// Sends every frame the game finishes to `sink` (a renderer). Without a sink, draws are
/// parsed and counted but nothing is built for display.
pub fn set_frame_sink(sink: gx::FrameSink) {
    machine().bus.graphics.lock().unwrap().stream.set_sink(sink);
}

/// Shows the HD texture pack's copies of the textures whose keys are given (see
/// `sb4_hd::texture_key`) in their place, or, with `None`, the game's own textures.
pub fn set_hd_pack(keys: Option<std::sync::Arc<std::collections::HashSet<u64>>>) {
    machine().bus.graphics.lock().unwrap().stream.set_hd_pack(keys);
}

/// Has each texture's key in the HD pack worked out for the renderer, whether or not the pack's
/// copies are shown: what the pack says a texture's surface is made of goes by it (see
/// `sb4_hd::materials`). Before the game draws.
pub fn set_material_keys(wanted: bool) {
    machine().bus.graphics.lock().unwrap().stream.set_material_keys(wanted);
}

/// The HD texture pack switched on (its keys) or off while the game runs: from the next frame,
/// every texture is decided afresh, with the pack's copies or without.
pub fn switch_hd_pack(keys: Option<std::sync::Arc<std::collections::HashSet<u64>>>) {
    machine().bus.graphics.lock().unwrap().stream.switch_hd_pack(keys);
}

/// Shows the files of the player's own texture pack (in Dolphin's format) in place of the
/// textures they are named after, before the HD pack's copies, or, with `None`, no such pack.
pub fn set_community_pack(pack: Option<std::sync::Arc<sb4_hd::community::Pack>>) {
    machine().bus.graphics.lock().unwrap().stream.set_community_pack(pack);
}

/// Writes every texture the game shows from now on to `dump`, once each, or stops doing so.
pub fn set_texture_dump(dump: Option<std::sync::Arc<sb4_hd::dump::Dumper>>) {
    machine().bus.graphics.lock().unwrap().stream.set_texture_dump(dump);
}

/// Repaints the game's textures that `replacements` names as they are uploaded (the button
/// prompts of the controller in use), or, with `None`, leaves every texture as the game has it.
pub fn set_texture_replacements(replacements: Option<std::sync::Arc<dyn gx::texture::Replacements>>) {
    machine().bus.graphics.lock().unwrap().stream.set_replacements(replacements);
}

/// Sends the sound the game plays to `sink`, a buffer at a time. Without a sink the audio
/// hardware still runs at its pace, silently.
pub fn set_audio_sink(sink: AudioSink) {
    *machine().bus.audio_sink.lock().unwrap() = Some(sink);
}

/// Development aid: prints the graphics commands of `frames` (counting from 1).
pub fn trace_frames(frames: std::ops::RangeInclusive<u64>) {
    machine().bus.graphics.lock().unwrap().stream.set_trace(frames);
}

/// Development aid: draws a frame recorded with `SB4_RECORD` (see [`gx::record`]), as if the game
/// had just sent it.
pub fn play_recording(recording: &gx::record::Recording) {
    let m = machine();
    let mem = m.mem;
    m.bus.graphics.lock().unwrap().stream.play(recording, mem);
}

/// Runs the guest from `entry` on the calling host thread, which becomes the guest's first
/// thread. Returns if the entry point returns.
pub fn run_main_thread(entry: u32) {
    start_thread();
    diag::install_crash_report(machine().mem);
    let mut cpu = Cpu::new(machine().mem);
    sched::adopt_main_thread(&cpu);
    cpu.call_indirect(entry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mods_save_is_copied_whole_from_the_players_and_never_over_one_it_has() {
        let dir = std::env::temp_dir().join(format!("sb4-mod-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let player = dir.join("player");
        std::fs::create_dir_all(&player).unwrap();
        std::fs::write(player.join("GameData.bin"), b"player's").unwrap();
        std::fs::write(player.join("banner.bin"), b"banner").unwrap();
        std::fs::write(player.join("banner.bin.0.writing"), b"half").unwrap();
        let save = riivolution::SaveFolder { dir: dir.join("mod/SaveData/GameSave"), clone: true, from: "test".into() };
        let copying = dir.join("mod/SaveData/GameSave.copying");
        let as_it_is = |folder: &std::path::Path| {
            let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        // An unfinished write left in the mod's folder is no save.
        std::fs::create_dir_all(&save.dir).unwrap();
        std::fs::write(save.dir.join("GameData.bin.3.writing"), b"half").unwrap();

        // A copy that stops partway (one of the player's files cannot be read) leaves the
        // folder as it was, to be copied whole later, and the player's save as it is.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(player.join("banner.bin")).unwrap();
            assert!(mod_save_folder(&player, &save).is_err());
            drop(held);
            assert_eq!(as_it_is(&save.dir), ["GameData.bin.3.writing"]);
            assert!(!copying.exists());
        }
        // A file in the way of the folder beside it: nothing is copied.
        std::fs::write(&copying, b"in the way").unwrap();
        assert!(mod_save_folder(&player, &save).is_err());
        assert_eq!(as_it_is(&save.dir), ["GameData.bin.3.writing"]);
        std::fs::remove_file(&copying).unwrap();

        mod_save_folder(&player, &save).unwrap();
        assert_eq!(as_it_is(&save.dir), ["GameData.bin", "banner.bin"]);
        assert!(!copying.exists());
        assert_eq!(std::fs::read(save.dir.join("GameData.bin")).unwrap(), b"player's");
        assert_eq!(as_it_is(&player), ["GameData.bin", "banner.bin", "banner.bin.0.writing"]);

        // The mod's own save, once it has one, is never copied over.
        std::fs::write(save.dir.join("GameData.bin"), b"mod's").unwrap();
        std::fs::write(player.join("GameData.bin"), b"player's, later").unwrap();
        mod_save_folder(&player, &save).unwrap();
        assert_eq!(std::fs::read(save.dir.join("GameData.bin")).unwrap(), b"mod's");

        // No save of the player's yet: the mod starts from none.
        let fresh = riivolution::SaveFolder { dir: dir.join("other/GameSave"), clone: true, from: "test".into() };
        mod_save_folder(&dir.join("no-save"), &fresh).unwrap();
        assert!(as_it_is(&fresh.dir).is_empty());

        // A mod's save folder and files that its archive left read-only are made writable.
        let shipped = riivolution::SaveFolder { dir: dir.join("shipped/SaveGame"), clone: false, from: "test".into() };
        std::fs::create_dir_all(&shipped.dir).unwrap();
        let file = shipped.dir.join("GameData.bin");
        std::fs::write(&file, b"mod's start").unwrap();
        let read_only = |path: &std::path::Path| {
            let mut p = std::fs::metadata(path).unwrap().permissions();
            p.set_readonly(true);
            std::fs::set_permissions(path, p).unwrap();
        };
        read_only(&file);
        #[cfg(unix)]
        read_only(&shipped.dir);
        mod_save_folder(&dir.join("no-save"), &shipped).unwrap();
        assert!(!std::fs::metadata(&file).unwrap().permissions().readonly());
        assert!(!std::fs::metadata(&shipped.dir).unwrap().permissions().readonly());
        std::fs::write(shipped.dir.join("new.bin"), b"made").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"mod's start");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
