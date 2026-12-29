//! What the machine reports about the game: processor time (the process and its busiest
//! thread), memory, and the graphics card's load. A sampler thread reads them twice a second
//! while the overlay is on and publishes them here; the renderer reads the last values.

use std::sync::Mutex;

/// The numbers the sampler last measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The game's processor use, as a share of the whole machine (all logical processors), 0 to 100.
    pub process_cpu: Option<f32>,
    /// The busiest thread's use of one processor, 0 to 100, and its name.
    pub busiest_thread: Option<(f32, String)>,
    /// Memory the game has committed (its private bytes) and keeps in RAM (its working set).
    pub process_private: Option<u64>,
    pub process_working_set: Option<u64>,
    /// Physical memory in use on the machine, and in all.
    pub system_used: Option<u64>,
    pub system_total: Option<u64>,
    /// How busy the graphics card is, 0 to 100. Windows counts it per process (the busiest of
    /// the process's engines, as Task Manager shows). A Mac keeps no per-process figure, so
    /// there it is the load of the whole graphics card, whichever program causes it.
    pub gpu_usage: Option<f32>,
}

static LATEST: Mutex<Snapshot> = Mutex::new(Snapshot {
    process_cpu: None,
    busiest_thread: None,
    process_private: None,
    process_working_set: None,
    system_used: None,
    system_total: None,
    gpu_usage: None,
});

/// The last numbers the sampler published.
pub fn latest() -> Snapshot {
    LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Names the calling thread as the one that draws, for the busiest-thread readout.
pub fn name_render_thread() {
    #[cfg(windows)]
    windows::RENDER_THREAD.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, std::sync::atomic::Ordering::Relaxed);
    // SAFETY: the name is a NUL-terminated string that is copied; it sets the calling thread's.
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_setname_np(c"render".as_ptr());
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(id) = linux::this_thread() {
        linux::RENDER_THREAD.store(id, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Starts the sampler thread if it is not running yet. It does nothing unless the full overlay
/// is on: the frame counter alone shows none of what it reads.
pub fn start_sampler() {
    #[cfg(windows)]
    windows::start();
    #[cfg(target_os = "macos")]
    mac::start();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    linux::start();
}

/// Linux: the memory of the process that is its own and all it has resident, in bytes, and its
/// processor time (user and system) so far; none for what the kernel does not say.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn process_usage() -> (Option<u64>, Option<u64>, Option<std::time::Duration>) {
    let (private, resident) = linux::own_memory(&mut String::new());
    (private, resident, linux::processor_time())
}

/// Linux: the memory programs can still have without the system swapping, in bytes.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn available_memory() -> Option<u64> {
    linux::memory_available()
}

/// Linux: how long ago the process was created.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn since_process_start() -> Option<std::time::Duration> {
    linux::since_start_of("self")
}
#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
pub(crate) use linux::since_start_of;

/// The sampler on macOS. The system counts a process's processor time and its threads' without
/// a graphics card's share of it, which it keeps no per-process figure of: the graphics card's
/// load is read for the whole card instead, and stays unknown if the card does not report it
/// (the renderer then estimates it).
#[cfg(target_os = "macos")]
mod mac {
    use super::{LATEST, Snapshot};
    use std::collections::HashMap;
    use std::sync::Once;
    use std::time::{Duration, Instant};

    type Port = u32;

    unsafe extern "C" {
        static mach_task_self_: Port;
        fn mach_host_self() -> Port;
        fn mach_port_deallocate(task: Port, name: Port) -> i32;
    }

    /// `TASK_VM_INFO`, and what of its structure is read: it ends at `phys_footprint`, which
    /// is the bytes the process holds (what Activity Monitor calls its memory), and the kernel
    /// fills as much of the structure as is given.
    const TASK_VM_INFO: u32 = 22;
    #[repr(C)]
    #[derive(Default)]
    struct TaskVmInfo {
        before: [u64; 2],
        resident_size: u64,
        between: [u64; 15],
        phys_footprint: u64,
    }

    type CfRef = *const std::ffi::c_void;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const std::ffi::c_char) -> CfRef;
        fn IOServiceGetMatchingServices(main_port: Port, matching: CfRef, existing: *mut Port) -> i32;
        fn IOIteratorNext(iterator: Port) -> Port;
        fn IORegistryEntryCreateCFProperty(entry: Port, key: CfRef, allocator: CfRef, options: u32) -> CfRef;
        fn IOObjectRelease(object: Port) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: CfRef, text: *const std::ffi::c_char, encoding: u32) -> CfRef;
        fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
        fn CFNumberGetValue(number: CfRef, kind: i32, out: *mut f64) -> bool;
        fn CFGetTypeID(value: CfRef) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFRelease(value: CfRef);
    }

    /// A Core Foundation string made from `text`, to be released by the caller.
    fn cf_string(text: &std::ffi::CStr) -> CfRef {
        const UTF8: u32 = 0x0800_0100;
        // SAFETY: the text is NUL-terminated; a null allocator is the default one.
        unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) }
    }

    /// How busy the graphics card is, 0 to 100: the highest "Device Utilization %" that the
    /// graphics accelerators report in their performance statistics. It is the whole card's
    /// load, as the system gives no figure for one process.
    pub fn gpu_load() -> Option<f32> {
        const FLOAT64: i32 = 6;
        let statistics = cf_string(c"PerformanceStatistics");
        let utilization = cf_string(c"Device Utilization %");
        let mut load: Option<f64> = None;
        // SAFETY: every object obtained is released once; a value is read only after its type is
        // checked; `IOServiceGetMatchingServices` takes over the matching dictionary.
        unsafe {
            let mut services: Port = 0;
            if !statistics.is_null() && !utilization.is_null() && IOServiceGetMatchingServices(0, IOServiceMatching(c"IOAccelerator".as_ptr()), &mut services) == 0 {
                loop {
                    let service = IOIteratorNext(services);
                    if service == 0 {
                        break;
                    }
                    let dictionary = IORegistryEntryCreateCFProperty(service, statistics, std::ptr::null(), 0);
                    if !dictionary.is_null() {
                        let number = if CFGetTypeID(dictionary) == CFDictionaryGetTypeID() { CFDictionaryGetValue(dictionary, utilization) } else { std::ptr::null() };
                        let mut value = 0.0f64;
                        // (The number belongs to the dictionary and is not released apart from it.)
                        if !number.is_null() && CFGetTypeID(number) == CFNumberGetTypeID() && CFNumberGetValue(number, FLOAT64, &mut value) && value.is_finite() {
                            load = Some(load.map_or(value, |l| l.max(value)));
                        }
                        CFRelease(dictionary);
                    }
                    IOObjectRelease(service);
                }
                IOObjectRelease(services);
            }
            for string in [statistics, utilization] {
                if !string.is_null() {
                    CFRelease(string);
                }
            }
        }
        load.map(|l| l.clamp(0.0, 100.0) as f32)
    }

    pub fn start() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let _ = std::thread::Builder::new().name("perf-sampler".into()).spawn(run);
        });
    }

    fn micros(t: libc::time_value_t) -> u64 {
        t.seconds.max(0) as u64 * 1_000_000 + t.microseconds.max(0) as u64
    }

    /// The processor time the process has used, in microseconds, the threads that have ended
    /// included.
    fn process_micros() -> Option<u64> {
        // SAFETY: the structure is plain data the call fills in.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            (libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0).then_some(usage)?
        };
        let both = |a: libc::timeval, b: libc::timeval| (a.tv_sec.max(0) as u64 + b.tv_sec.max(0) as u64) * 1_000_000 + (a.tv_usec.max(0) + b.tv_usec.max(0)) as u64;
        Some(both(usage.ru_utime, usage.ru_stime))
    }

    /// Per-thread processor time, read through the process's list of threads.
    #[derive(Default)]
    struct Threads {
        /// For each thread of this process by its system-wide number: its name, and its processor
        /// time at the last sample.
        known: HashMap<u64, (String, u64)>,
    }

    impl Threads {
        fn name(thread: Port, id: u64) -> String {
            let mut text = [0 as libc::c_char; 64];
            // SAFETY: the buffer is as long as said; the pthread is looked up by the thread's port.
            let named = unsafe {
                let pthread = libc::pthread_from_mach_thread_np(thread);
                pthread != 0 && libc::pthread_getname_np(pthread, text.as_mut_ptr(), text.len()) == 0
            };
            // SAFETY: the name is NUL-terminated within the buffer, or empty.
            let name = if named { unsafe { std::ffi::CStr::from_ptr(text.as_ptr()) }.to_string_lossy().into_owned() } else { String::new() };
            if name.is_empty() { format!("thread {id}") } else { name }
        }

        /// The busiest thread's use of one processor over `wall_micros`, and its name.
        fn busiest(&mut self, wall_micros: u64) -> Option<(f32, String)> {
            let mut list: libc::thread_act_array_t = std::ptr::null_mut();
            let mut count: libc::mach_msg_type_number_t = 0;
            // SAFETY: the task is this one; the list the call makes is given back below.
            if unsafe { libc::task_threads(mach_task_self_, &mut list, &mut count) } != 0 {
                return None;
            }
            let mut best: Option<(f32, String)> = None;
            let mut seen = HashMap::new();
            for i in 0..count as usize {
                // SAFETY: the list has `count` ports, which are given back as they are done with.
                let thread = unsafe { *list.add(i) };
                let (mut basic, mut identity): (libc::thread_basic_info, libc::thread_identifier_info) = unsafe { std::mem::zeroed() };
                let (mut basic_count, mut identity_count) = (libc::THREAD_BASIC_INFO_COUNT, libc::THREAD_IDENTIFIER_INFO_COUNT);
                // SAFETY: the structures are live locals of the sizes passed.
                let read = unsafe {
                    libc::thread_info(thread, libc::THREAD_BASIC_INFO as u32, (&mut basic as *mut libc::thread_basic_info).cast(), &mut basic_count) == 0
                        && libc::thread_info(thread, libc::THREAD_IDENTIFIER_INFO as u32, (&mut identity as *mut libc::thread_identifier_info).cast(), &mut identity_count) == 0
                };
                if read {
                    let (id, total) = (identity.thread_id, micros(basic.user_time) + micros(basic.system_time));
                    let name = match self.known.get(&id) {
                        Some((name, _)) => name.clone(),
                        None => Self::name(thread, id),
                    };
                    if let Some((_, before)) = self.known.get(&id) {
                        let share = total.saturating_sub(*before) as f32 * 100.0 / wall_micros.max(1) as f32;
                        if best.as_ref().is_none_or(|(b, _)| share > *b) {
                            best = Some((share.min(100.0), name.clone()));
                        }
                    }
                    seen.insert(id, (name, total));
                }
                // SAFETY: the port was handed over by `task_threads`.
                unsafe { mach_port_deallocate(mach_task_self_, thread) };
            }
            // SAFETY: the list was made by `task_threads` in this task, with this many ports.
            unsafe { libc::vm_deallocate(mach_task_self_, list as usize, count as usize * size_of::<Port>()) };
            self.known = seen;
            best
        }
    }

    /// The memory the process holds and keeps in RAM, and the machine's in use and in all.
    fn memory() -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
        let mut footprint = TaskVmInfo::default();
        let mut count = (size_of::<TaskVmInfo>() / size_of::<u32>()) as libc::mach_msg_type_number_t;
        // SAFETY: the structure is a live local of the size passed.
        let process = unsafe { libc::task_info(mach_task_self_, TASK_VM_INFO, (&mut footprint as *mut TaskVmInfo).cast(), &mut count) } == 0;
        let mut total = 0u64;
        let mut size = size_of::<u64>();
        // SAFETY: the name is NUL-terminated; the answer is a `u64` of the size passed.
        let total_known = unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&mut total as *mut u64).cast(), &mut size, std::ptr::null_mut(), 0) } == 0;
        // SAFETY: the structure is a live local of the size passed.
        let (pages, used) = unsafe {
            let mut stats: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            // (Each asking for the host's port is a hold on it, let go after.)
            let host = mach_host_self();
            let ok = libc::host_statistics64(host, libc::HOST_VM_INFO64, (&mut stats as *mut libc::vm_statistics64).cast(), &mut count) == 0;
            mach_port_deallocate(mach_task_self_, host);
            (libc::sysconf(libc::_SC_PAGESIZE).max(1) as u64, ok.then_some(stats))
        };
        // As Activity Monitor counts what is used: the programs' own pages (not the ones that
        // can be given up at once), what the system keeps in place, and what it has squeezed.
        let system_used = used.map(|s| (u64::from(s.internal_page_count).saturating_sub(u64::from(s.purgeable_count)) + u64::from(s.wire_count) + u64::from(s.compressor_page_count)) * pages);
        (process.then_some(footprint.phys_footprint), process.then_some(footprint.resident_size), system_used, total_known.then_some(total))
    }

    fn run() {
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let mut threads = Threads::default();
        let mut last: Option<(Instant, u64)> = None;
        loop {
            if crate::mode() != crate::DEV {
                // Counters measure since the last reading, so start afresh when the overlay comes back.
                last = None;
                threads.known.clear();
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let now = Instant::now();
            let cpu_micros = process_micros();
            let mut snapshot = Snapshot::default();
            if let (Some((then, before)), Some(total)) = (last, cpu_micros) {
                let wall_micros = (now.duration_since(then).as_secs_f64() * 1_000_000.0) as u64;
                snapshot.process_cpu = Some((total.saturating_sub(before) as f64 / wall_micros.max(1) as f64 * 100.0 / processors).clamp(0.0, 100.0) as f32);
                snapshot.busiest_thread = threads.busiest(wall_micros);
            } else {
                threads.busiest(1);
            }
            last = cpu_micros.map(|t| (now, t));
            (snapshot.process_private, snapshot.process_working_set, snapshot.system_used, snapshot.system_total) = memory();
            snapshot.gpu_usage = gpu_load();
            *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    #[cfg(test)]
    mod tests {
        /// Reads the graphics card's load on a Mac that reports it (some machines, such as a
        /// virtual one, have no figure, and then the test passes without one).
        #[test]
        fn gpu_load_is_a_percentage() {
            if let Some(load) = super::gpu_load() {
                assert!((0.0..=100.0).contains(&load), "load {load}");
            }
        }

        /// Prints the load twice a second for ten seconds, to watch it rise while another
        /// program works the graphics card. Run it with `--ignored --nocapture`.
        #[test]
        #[ignore]
        fn gpu_load_over_time() {
            for _ in 0..20 {
                println!("gpu load {:?}", super::gpu_load());
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    }
}

/// Linux: the same numbers from `/proc`. The graphics card's load is what its driver says of
/// the process's own use of each of its engines in nanoseconds (`drm-engine-*` in
/// `/proc/self/fdinfo`, as `amdgpu`, `i915` and other kernel drivers count it), the busiest
/// engine's. NVIDIA's own driver says nothing there, and Intel's `xe` counts cycles instead,
/// which are not read.
#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux {
    use super::{LATEST, Snapshot};
    use std::collections::HashMap;
    use std::io::Read;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Once, OnceLock};
    use std::time::{Duration, Instant};

    pub static RENDER_THREAD: AtomicU32 = AtomicU32::new(0);

    /// Clock ticks a second, as `/proc` counts processor time (`USER_HZ`: 100 on every processor
    /// the game runs on, but for the system to say).
    fn ticks_a_second() -> f64 {
        static TICKS: OnceLock<f64> = OnceLock::new();
        // SAFETY: it only answers; -1 where it does not know.
        *TICKS.get_or_init(|| match unsafe { libc::sysconf(libc::_SC_CLK_TCK) } {
            ticks @ 1.. => ticks as f64,
            _ => 100.0,
        })
    }

    /// The text of the file at `path`, read into `text`, whose room is used again.
    fn read<'a>(path: impl AsRef<Path>, text: &'a mut String) -> Option<&'a str> {
        text.clear();
        std::fs::File::open(path).ok()?.read_to_string(text).ok()?;
        Some(text)
    }

    pub fn start() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let _ = std::thread::Builder::new().name("perf-sampler".into()).spawn(run);
        });
    }

    /// The calling thread's id, from `/proc/thread-self` (`<process>/task/<thread>`).
    pub fn this_thread() -> Option<u32> {
        std::fs::read_link("/proc/thread-self").ok()?.file_name()?.to_str()?.parse().ok()
    }

    /// The number in field `n` of a `stat` file, counted from 1 as proc(5) does. The name, the
    /// second, is in brackets and may hold anything: fields are counted from after it.
    fn stat_field(text: &str, n: usize) -> Option<u64> {
        text.rsplit_once(')')?.1.split_ascii_whitespace().nth(n.checked_sub(3)?)?.parse().ok()
    }

    /// The processor time a `stat` file counts (user and system), in ticks.
    fn stat_ticks(text: &str) -> Option<u64> {
        Some(stat_field(text, 14)? + stat_field(text, 15)?)
    }

    /// How long ago the process `pid` ("self": this one) was created. The kernel counts that
    /// from its own start, the time asleep with it.
    pub fn since_start_of(pid: &str) -> Option<Duration> {
        let mut text = String::new();
        let created = stat_field(read(format!("/proc/{pid}/stat"), &mut text)?, 22)? as f64 / ticks_a_second();
        let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: the call fills in the structure.
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) } != 0 {
            return None;
        }
        Duration::try_from_secs_f64(now.tv_sec as f64 + now.tv_nsec as f64 / 1e9 - created).ok()
    }

    /// The process's processor time (user and system) so far.
    pub fn processor_time() -> Option<Duration> {
        // SAFETY: the structure is plain data, filled in by the call.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            (libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0).then_some(usage)
        }?;
        let time = |t: libc::timeval| Duration::new(t.tv_sec.max(0) as u64, t.tv_usec.max(0) as u32 * 1000);
        Some(time(usage.ru_utime) + time(usage.ru_stime))
    }

    /// Per-thread processor time.
    struct Threads {
        /// For each thread of this process: its processor time at the last sample.
        known: HashMap<u32, u64>,
    }

    impl Threads {
        /// The thread that used the most processor time since the last call, as a share of one
        /// processor over `wall` seconds, and its name (as it is now: a thread names itself once
        /// it runs).
        fn busiest(&mut self, wall: f64, text: &mut String) -> Option<(f32, String)> {
            let mut seen = HashMap::with_capacity(self.known.len());
            let mut best: Option<(u64, u32)> = None;
            for entry in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
                let Some(id) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
                let Some(ticks) = read(entry.path().join("stat"), text).and_then(stat_ticks) else { continue };
                if let Some(before) = self.known.get(&id) {
                    let used = ticks.saturating_sub(*before);
                    if best.is_none_or(|(most, _)| used > most) {
                        best = Some((used, id));
                    }
                }
                seen.insert(id, ticks);
            }
            self.known = seen;
            let (used, id) = best?;
            let name = match id == RENDER_THREAD.load(Ordering::Relaxed) {
                true => "render".into(),
                false => read(format!("/proc/self/task/{id}/comm"), text).map_or_else(|| format!("thread {id}"), |name| name.trim().to_string()),
            };
            Some(((used as f64 / ticks_a_second() / wall.max(1e-3) * 100.0).clamp(0.0, 100.0) as f32, name))
        }
    }

    /// A number of kibibytes `/proc` gives on the line beginning `key`, in bytes.
    fn kib(text: &str, key: &str) -> Option<u64> {
        let line = text.lines().find(|l| l.starts_with(key))?;
        Some(line[key.len()..].trim().trim_end_matches("kB").trim().parse::<u64>().ok()? * 1024)
    }

    /// The process's memory that is its own (what of it is swapped out too), and all it has
    /// resident.
    pub fn own_memory(text: &mut String) -> (Option<u64>, Option<u64>) {
        let Some(status) = read("/proc/self/status", text) else { return (None, None) };
        // (A kernel older than 4.5 does not say: nor does WSL 1's.)
        let private = kib(status, "RssAnon:").map(|anon| anon + kib(status, "VmSwap:").unwrap_or(0));
        (private, kib(status, "VmRSS:"))
    }

    pub fn memory_available() -> Option<u64> {
        kib(read("/proc/meminfo", &mut String::new())?, "MemAvailable:")
    }

    /// The process's memory (see [`own_memory`]), then the system's in use and all it has.
    fn memory(text: &mut String) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
        let (private, resident) = own_memory(text);
        let info = read("/proc/meminfo", text).unwrap_or_default();
        let total = kib(info, "MemTotal:");
        // What could be had without swapping, as the kernel reckons it; before 3.14, the free
        // memory and the caches it can drop.
        let available = kib(info, "MemAvailable:").or_else(|| Some(kib(info, "MemFree:")? + kib(info, "Buffers:").unwrap_or(0) + kib(info, "Cached:").unwrap_or(0)));
        (private, resident, total.zip(available).map(|(t, a)| t.saturating_sub(a)), total)
    }

    /// The time each of the graphics card's engines has spent on this process, in
    /// nanoseconds, as its driver says in the process's open files' `fdinfo`, divided by how
    /// many of that engine it has. Only the graphics cards' files are read, told by where they
    /// lead: the game has many others open, and the kernel writes each one's text anew.
    fn gpu_times(text: &mut String) -> HashMap<String, f64> {
        let mut clients: HashMap<(String, String), (f64, f64)> = HashMap::new();
        let Ok(files) = std::fs::read_dir("/proc/self/fd") else { return HashMap::new() };
        for file in files.flatten().filter(|file| std::fs::read_link(file.path()).is_ok_and(|to| to.starts_with("/dev/dri"))) {
            let Some(text) = read(Path::new("/proc/self/fdinfo").join(file.file_name()), text) else { continue };
            let Some(client) = text.lines().find_map(|l| l.strip_prefix("drm-client-id:")).map(|c| c.trim().to_string()) else { continue };
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("drm-engine-capacity-") {
                    if let Some((engine, n)) = rest.split_once(':') {
                        let n = n.trim().parse::<f64>().unwrap_or(1.0).max(1.0);
                        clients.entry((client.clone(), engine.to_string())).or_insert((0.0, 1.0)).1 = n;
                    }
                } else if let Some(rest) = line.strip_prefix("drm-engine-")
                    && let Some((engine, time)) = rest.split_once(':')
                    && let Some(ns) = time.trim().strip_suffix("ns").and_then(|n| n.trim().parse::<f64>().ok())
                {
                    clients.entry((client.clone(), engine.to_string())).or_insert((0.0, 1.0)).0 = ns;
                }
            }
        }
        let mut engines: HashMap<String, f64> = HashMap::new();
        for ((_, engine), (ns, capacity)) in clients {
            *engines.entry(engine).or_default() += ns / capacity;
        }
        engines
    }

    fn run() {
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let mut threads = Threads { known: HashMap::new() };
        let mut last: Option<(Instant, u64, HashMap<String, f64>)> = None;
        let mut text = String::new();
        loop {
            if crate::mode() != crate::DEV {
                // Counters measure since the last reading, so start afresh when the overlay comes back.
                last = None;
                threads.known.clear();
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let now = Instant::now();
            let cpu = read("/proc/self/stat", &mut text).and_then(stat_ticks);
            let gpu = gpu_times(&mut text);
            let mut snapshot = Snapshot::default();
            match (&last, cpu) {
                (Some((then, before, gpu_before)), Some(total)) => {
                    let wall = now.duration_since(*then).as_secs_f64();
                    snapshot.process_cpu = Some((total.saturating_sub(*before) as f64 / ticks_a_second() / wall.max(1e-3) * 100.0 / processors).clamp(0.0, 100.0) as f32);
                    snapshot.busiest_thread = threads.busiest(wall, &mut text);
                    let busiest = gpu.iter().filter_map(|(engine, ns)| Some(ns - gpu_before.get(engine)?)).fold(None, |most: Option<f64>, ns| Some(most.map_or(ns, |m| m.max(ns))));
                    snapshot.gpu_usage = busiest.map(|ns| (ns / (wall * 1e9) * 100.0).clamp(0.0, 100.0) as f32);
                }
                _ => {
                    threads.busiest(1.0, &mut text);
                }
            }
            last = cpu.map(|t| (now, t, gpu));
            (snapshot.process_private, snapshot.process_working_set, snapshot.system_used, snapshot.system_total) = memory(&mut text);
            *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_threads_time_is_read_past_a_name_with_brackets_and_spaces() {
            let stat = "1234 (a (b) c) R 1 2 3 4 5 6 7 8 9 10 250 50 0 0 20 0 1 0";
            assert_eq!(stat_ticks(stat), Some(300));
            assert_eq!((stat_field(stat, 4), stat_field(stat, 2), stat_field(stat, 99)), (Some(1), None, None));
        }

        #[test]
        fn memory_is_read_in_kibibytes() {
            assert_eq!(kib("VmRSS:\t  2048 kB\nRssAnon:\t1024 kB\n", "RssAnon:"), Some(1024 * 1024));
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::{LATEST, Snapshot};
    use std::collections::HashMap;
    use std::sync::Once;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next};
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
        PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, GetThreadDescription, GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };

    pub static RENDER_THREAD: AtomicU32 = AtomicU32::new(0);

    pub fn start() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let _ = std::thread::Builder::new().name("perf-sampler".into()).spawn(run);
        });
    }

    fn ticks(t: &FILETIME) -> u64 {
        (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
    }

    fn process_ticks() -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut create, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo-handle for this process is always valid; the out parameters are live locals.
        let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut create, &mut exit, &mut kernel, &mut user) };
        (ok != 0).then(|| ticks(&kernel) + ticks(&user))
    }

    /// Per-thread processor time, read through a snapshot of the system's threads.
    struct Threads {
        pid: u32,
        /// For each thread of this process: its name, and its processor time at the last sample.
        known: HashMap<u32, (String, u64)>,
    }

    impl Threads {
        fn name(thread: HANDLE, id: u32) -> String {
            if id == RENDER_THREAD.load(Ordering::Relaxed) {
                return "render".into();
            }
            let mut text: *mut u16 = std::ptr::null_mut();
            // SAFETY: `thread` is an open handle with query access; on success `text` is a
            // system-allocated string that is freed below.
            let hr = unsafe { GetThreadDescription(thread, &mut text) };
            let mut name = String::new();
            if hr >= 0 && !text.is_null() {
                let mut len = 0;
                // SAFETY: the string is NUL-terminated.
                unsafe {
                    while *text.add(len) != 0 {
                        len += 1;
                    }
                    name = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
                }
            }
            if !text.is_null() {
                // SAFETY: allocated by GetThreadDescription for this call.
                unsafe { windows_sys::Win32::Foundation::LocalFree(text as _) };
            }
            if name.is_empty() { format!("thread {id}") } else { name }
        }

        /// The busiest thread's use of one processor over `wall_ticks`, and its name.
        fn busiest(&mut self, wall_ticks: u64) -> Option<(f32, String)> {
            // SAFETY: a snapshot of the system's threads; closed below.
            let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
            if snapshot == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut entry = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
            let mut best: Option<(f32, String)> = None;
            let mut seen = Vec::new();
            // SAFETY: `entry` is sized as the API requires; the snapshot handle is open.
            let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
            while more {
                if entry.th32OwnerProcessID == self.pid {
                    let id = entry.th32ThreadID;
                    // SAFETY: opening by id with query-only access; the handle is closed below.
                    let thread = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) };
                    if !thread.is_null() {
                        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                        let (mut create, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
                        // SAFETY: the handle is open; the out parameters are live locals.
                        if unsafe { GetThreadTimes(thread, &mut create, &mut exit, &mut kernel, &mut user) } != 0 {
                            let total = ticks(&kernel) + ticks(&user);
                            let name = match self.known.get(&id) {
                                Some((name, _)) => name.clone(),
                                None => Self::name(thread, id),
                            };
                            if let Some((_, before)) = self.known.get(&id) {
                                let share = total.saturating_sub(*before) as f32 * 100.0 / wall_ticks.max(1) as f32;
                                if best.as_ref().is_none_or(|(b, _)| share > *b) {
                                    best = Some((share.min(100.0), name.clone()));
                                }
                            }
                            seen.push((id, name, total));
                        }
                        // SAFETY: closing the handle opened above.
                        unsafe { CloseHandle(thread) };
                    }
                }
                // SAFETY: as above.
                more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
            }
            // SAFETY: closing the snapshot opened above.
            unsafe { CloseHandle(snapshot) };
            self.known = seen.into_iter().map(|(id, name, total)| (id, (name, total))).collect();
            best
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Windows' per-process graphics-engine counters.
    struct GpuCounter {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
        tag: Vec<u16>,
    }

    impl GpuCounter {
        fn open() -> Option<GpuCounter> {
            let mut query: PDH_HQUERY = std::ptr::null_mut();
            let mut counter: PDH_HCOUNTER = std::ptr::null_mut();
            let path = wide("\\GPU Engine(*)\\Utilization Percentage");
            // SAFETY: out parameters are live locals; the path is NUL-terminated.
            unsafe {
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                    return None;
                }
                if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
                    PdhCloseQuery(query);
                    return None;
                }
                PdhCollectQueryData(query);
            }
            Some(GpuCounter { query, counter, tag: wide(&format!("pid_{}_", unsafe { GetCurrentProcessId() })) })
        }

        /// The busiest engine's use by this process since the last call, 0 to 100.
        fn read(&mut self) -> Option<f32> {
            let mut size = 0u32;
            let mut count = 0u32;
            // SAFETY: the query and counter are open; buffers are sized by the API's own answer.
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return None;
                }
                if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA {
                    return None;
                }
                // The items point into the same buffer, after the item array.
                let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
                let items = buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                    return None;
                }
                let tag = &self.tag[..self.tag.len() - 1];
                // Engines of one kind add up (a process may have several of the same kind); the busiest kind counts.
                let mut kinds: HashMap<String, f64> = HashMap::new();
                for i in 0..count as usize {
                    let item = &*items.add(i);
                    let mut len = 0;
                    while *item.szName.add(len) != 0 {
                        len += 1;
                    }
                    let name = std::slice::from_raw_parts(item.szName, len);
                    if !name.starts_with(tag) || item.FmtValue.CStatus & 0x8000_0000 != 0 && item.FmtValue.CStatus != 0 {
                        continue;
                    }
                    let name = String::from_utf16_lossy(name);
                    let kind = name.rsplit_once("engtype_").map_or("", |(_, k)| k).to_string();
                    *kinds.entry(kind).or_default() += item.FmtValue.Anonymous.doubleValue;
                }
                (!kinds.is_empty()).then(|| kinds.values().copied().fold(0.0, f64::max).clamp(0.0, 100.0) as f32)
            }
        }
    }

    impl Drop for GpuCounter {
        fn drop(&mut self) {
            // SAFETY: closing the query opened in `open`.
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    fn memory() -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: the buffer is a live local of the size passed. The extended structure begins with the basic one.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS, counters.cb) } != 0;
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: as above.
        let sys = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
        (
            ok.then_some(counters.PrivateUsage as u64),
            ok.then_some(counters.WorkingSetSize as u64),
            sys.then(|| status.ullTotalPhys.saturating_sub(status.ullAvailPhys)),
            sys.then_some(status.ullTotalPhys),
        )
    }

    fn run() {
        let mut system: SYSTEM_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: fills a live local.
        unsafe { GetSystemInfo(&mut system) };
        let processors = system.dwNumberOfProcessors.max(1) as f32;
        let mut threads = Threads { pid: unsafe { GetCurrentProcessId() }, known: HashMap::new() };
        let mut gpu: Option<GpuCounter> = None;
        let mut gpu_opened = Instant::now();
        let mut gpu_usage: Option<f32> = None;
        let mut last: Option<(Instant, u64)> = None;
        loop {
            if crate::mode() != crate::DEV {
                // Counters measure since the last reading, so start afresh when the overlay comes back.
                last = None;
                threads.known.clear();
                gpu = None;
                gpu_usage = None;
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let now = Instant::now();
            let cpu_ticks = process_ticks();
            let mut snapshot = Snapshot::default();
            if let (Some((then, before)), Some(total)) = (last, cpu_ticks) {
                let wall = now.duration_since(then).as_secs_f64();
                let wall_ticks = (wall * 10_000_000.0) as u64;
                snapshot.process_cpu = Some((total.saturating_sub(before) as f64 / wall_ticks.max(1) as f64 * 100.0 / f64::from(processors)).clamp(0.0, 100.0) as f32);
                snapshot.busiest_thread = threads.busiest(wall_ticks);
            } else {
                threads.busiest(1);
            }
            last = cpu_ticks.map(|t| (now, t));
            (snapshot.process_private, snapshot.process_working_set, snapshot.system_used, snapshot.system_total) = memory();
            // Engines of a process appear when it first uses them, so look for new ones now and then.
            // (A counter is a rate between two collections: read in the turn it was opened, the
            // moment since its first is no measure. The reading before stands for that turn.)
            if gpu.is_none() || gpu_opened.elapsed() > Duration::from_secs(30) {
                gpu = GpuCounter::open();
                gpu_opened = Instant::now();
                // (None to open again: no reading of a counter gone.)
                if gpu.is_none() {
                    gpu_usage = None;
                }
            } else {
                gpu_usage = gpu.as_mut().and_then(GpuCounter::read);
            }
            snapshot.gpu_usage = gpu_usage;
            *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}
