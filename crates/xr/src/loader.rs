//! Finds the OpenXR runtime the system uses (SteamVR, Meta's, Windows Mixed Reality's, or any
//! other) and loads it, as the Khronos loader would, but without that loader: the runtime's
//! manifest names its library, and the library hands over its `xrGetInstanceProcAddr`.
//!
//! Which runtime: the manifest in `XR_RUNTIME_JSON` alone if that is set. Otherwise a list,
//! tried in turn until one has a headset ([`candidates`]):
//!
//! - The server chosen in the settings (`[vr] server`), when it runs.
//! - On Windows, the one the system names as active (the registry's `HKLM\SOFTWARE\Khronos\OpenXR\1`,
//!   `ActiveRuntime`), unless it is a known server's that does not run: trying it would start
//!   that server while another one is in use. Then the runtimes of the servers that run (Virtual
//!   Desktop's, Meta's Link, SteamVR's), from those the system lists as available. The active
//!   one comes last when it was passed over.
//! - On Linux, the runtimes of the servers that run (WiVRn's, Monado's, SteamVR's, which ALVR
//!   streams through), each read through its own process: a server installed as a Flatpak
//!   registers no runtime outside its sandbox. Then the one the system names as active: the
//!   first `openxr/1/active_runtime.json` in the configuration folders, as the Khronos loader
//!   looks for it (`XDG_CONFIG_HOME`, then `XDG_CONFIG_DIRS`, then `/etc`; a file for this
//!   machine's architecture, `active_runtime.x86_64.json`, first in each).

use openxr::sys;
use sb4_settings::VrServer;
use std::path::{Path, PathBuf};

/// The runtime's library, loaded, and how to reach its functions.
pub(crate) struct Runtime {
    pub get_instance_proc_addr: sys::pfn::GetInstanceProcAddr,
    /// The name its manifest gives, or the manifest's file name.
    pub name: String,
    /// Kept loaded while anything of the runtime's is in use; never let go before then.
    _library: Library,
}

#[cfg(windows)]
type Library = windows_sys::Win32::Foundation::HMODULE;
/// Never unloaded, as on Windows: a runtime's own threads may outlive the session.
#[cfg(not(windows))]
type Library = std::mem::ManuallyDrop<libloading::Library>;

// The library handle is only kept, never used from two threads at once.
unsafe impl Send for Runtime {}

/// A runtime to try: its manifest, and whose it is (a server's name, or how it was found).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub manifest: PathBuf,
    pub who: String,
}

/// The runtimes to try, in order (see the module's comment), or why there are none.
pub(crate) fn candidates(preferred: VrServer) -> Result<Vec<Candidate>, String> {
    // No OpenXR runtime exists for macOS, whatever `XR_RUNTIME_JSON` names.
    if cfg!(target_os = "macos") {
        return Err("VR is not available on macOS".into());
    }
    if let Some(path) = std::env::var_os("XR_RUNTIME_JSON").filter(|p| !p.is_empty()) {
        return Ok(vec![Candidate { manifest: PathBuf::from(path), who: "XR_RUNTIME_JSON".into() }]);
    }
    let list = system_candidates(preferred);
    if list.is_empty() {
        return Err(NO_RUNTIME.into());
    }
    Ok(list)
}

#[cfg(windows)]
const NO_RUNTIME: &str =
    "no VR runtime is set up: start SteamVR, Meta Horizon Link, Virtual Desktop or another OpenXR runtime and make it the active one";
#[cfg(not(windows))]
const NO_RUNTIME: &str = "no VR server runs and no runtime is set up: start WiVRn, Monado, SteamVR or ALVR";

/// Loads the runtime a candidate names, or says why it cannot.
pub(crate) fn load(candidate: &Candidate) -> Result<Runtime, String> {
    let manifest = &candidate.manifest;
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("read the VR runtime's manifest {}: {e}", manifest.display()))?;
    let library = json_string(&text, "library_path").ok_or_else(|| format!("the VR runtime's manifest {} names no library", manifest.display()))?;
    let name = json_string(&text, "name")
        .unwrap_or_else(|| manifest.file_stem().map_or_else(|| "OpenXR".into(), |s| s.to_string_lossy().into_owned()));
    let library = library_location(manifest, &library);
    open(&library, name)
}

/// Adds a candidate unless the list has its manifest already.
fn push(list: &mut Vec<Candidate>, manifest: PathBuf, who: impl Into<String>) {
    let same = |a: &Path, b: &Path| {
        if cfg!(windows) {
            a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
        } else {
            a == b || std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).ok().is_some_and(|b| a == b))
        }
    };
    if !list.iter().any(|c| same(&c.manifest, &manifest)) {
        list.push(Candidate { manifest, who: who.into() });
    }
}

/// A VR server this system may run: its process's name, the setting that chooses it, its name
/// for people, and how its runtime's manifest is known.
struct Server {
    process: &'static str,
    setting: VrServer,
    name: &'static str,
    /// On Windows, words one of which the manifest's path holds (lower case). On Linux, the
    /// folders up from the server's program to where its manifest is, and the manifest's path
    /// from there (a folder's first manifest when it ends in a slash).
    #[cfg(windows)]
    path_words: &'static [&'static str],
    #[cfg(not(windows))]
    up: usize,
    #[cfg(not(windows))]
    file: &'static str,
}

/// The order a server chosen in the settings is put first in; the rest keep theirs.
fn in_order(servers: &[Server], preferred: VrServer) -> impl Iterator<Item = &Server> {
    servers.iter().filter(move |s| s.setting == preferred).chain(servers.iter().filter(move |s| s.setting != preferred))
}

#[cfg(windows)]
const SERVERS: [Server; 3] = [
    Server { process: "VirtualDesktop.Streamer.exe", setting: VrServer::VirtualDesktop, name: "Virtual Desktop", path_words: &["virtualdesktop", "virtual desktop"] },
    Server { process: "OVRServer_x64.exe", setting: VrServer::MetaLink, name: "Meta Link", path_words: &["oculus"] },
    Server { process: "vrserver.exe", setting: VrServer::SteamVr, name: "SteamVR", path_words: &["steamxr"] },
];

#[cfg(windows)]
fn system_candidates(preferred: VrServer) -> Vec<Candidate> {
    let running = running_processes();
    let runs = |s: &Server| running.iter().any(|p| p.eq_ignore_ascii_case(s.process));
    let available = available_runtimes();
    let server_of = |manifest: &Path| {
        let low = manifest.to_string_lossy().to_lowercase();
        SERVERS.iter().find(|s| s.path_words.iter().any(|w| low.contains(w)))
    };
    let mut list = Vec::new();
    let add_server = |list: &mut Vec<Candidate>, s: &Server| {
        if !runs(s) {
            return;
        }
        match available.iter().find(|m| server_of(m).is_some_and(|o| o.setting == s.setting) && m.is_file()) {
            Some(m) => push(list, m.clone(), s.name),
            None => say!("VR: {} runs, but its runtime is not among the system's", s.name),
        }
    };
    if let Some(s) = SERVERS.iter().find(|s| s.setting == preferred) {
        if !runs(s) {
            say!("VR: the chosen {} does not run: as Auto", s.name);
        }
        add_server(&mut list, s);
    }
    // The system's active runtime, unless it is a known server's that does not run.
    let active = active_runtime().filter(|m| m.is_file());
    let passed_over = active.as_ref().is_some_and(|m| server_of(m).is_some_and(|s| !runs(s)));
    if let Some(m) = active.as_ref().filter(|_| !passed_over) {
        push(&mut list, m.clone(), server_of(m).map_or("the system's active runtime".to_string(), |s| format!("{}, the system's active runtime", s.name)));
    }
    for s in in_order(&SERVERS, preferred) {
        add_server(&mut list, s);
    }
    if let Some(m) = active.filter(|_| passed_over) {
        let s = server_of(&m).map_or("", |s| s.name);
        push(&mut list, m, format!("{s}, the system's active runtime (not running: tried last)"));
    }
    list
}

/// The names of the programs running now.
#[cfg(windows)]
fn running_processes() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    let mut out = Vec::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while ok {
        let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        out.push(String::from_utf16_lossy(&entry.szExeFile[..len]));
        ok = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snap) };
    out
}

/// The runtimes the system lists as available and enabled (`HKLM\SOFTWARE\Khronos\OpenXR\1\AvailableRuntimes`:
/// each a manifest's path, with 0 when it is enabled).
#[cfg(windows)]
fn available_runtimes() -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, RegCloseKey, RegEnumValueW, RegOpenKeyExW};
    let mut out = Vec::new();
    let path = wide("SOFTWARE\\Khronos\\OpenXR\\1\\AvailableRuntimes");
    let mut key: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return out;
    }
    for i in 0.. {
        let mut name = vec![0u16; 1024];
        let mut len = name.len() as u32;
        let (mut kind, mut data, mut size) = (0u32, 0u32, 4u32);
        let status = unsafe {
            RegEnumValueW(key, i, name.as_mut_ptr(), &mut len, std::ptr::null(), &mut kind, (&mut data as *mut u32).cast(), &mut size)
        };
        if status != 0 {
            break;
        }
        if kind == REG_DWORD && data == 0 {
            out.push(PathBuf::from(std::ffi::OsString::from_wide(&name[..len as usize])));
        }
    }
    unsafe { RegCloseKey(key) };
    out
}

#[cfg(not(windows))]
const SERVERS: [Server; 3] = [
    Server { process: "wivrn-server", setting: VrServer::WiVRn, name: "WiVRn", up: 1, file: "share/openxr/1/" },
    Server { process: "monado-service", setting: VrServer::Monado, name: "Monado", up: 1, file: "share/openxr/1/" },
    Server { process: "vrserver", setting: VrServer::SteamVr, name: "SteamVR", up: 2, file: "steamxr_linux64.json" },
];

#[cfg(not(windows))]
fn system_candidates(preferred: VrServer) -> Vec<Candidate> {
    let running = running_servers();
    let mut list = Vec::new();
    if let Some(s) = SERVERS.iter().find(|s| s.setting == preferred)
        && !running.iter().any(|(at, _)| *at == s.setting)
    {
        say!("VR: the chosen {} does not run: as Auto", s.name);
    }
    for s in in_order(&SERVERS, preferred) {
        let Some(&(_, pid)) = running.iter().find(|(at, _)| *at == s.setting) else { continue };
        match server_manifest(pid, s) {
            Some(m) => push(&mut list, m, s.name),
            None => say!("VR: {} runs, but its runtime's manifest was not found", s.name),
        }
    }
    if let Some(m) = active_runtime() {
        push(&mut list, m, "the system's active runtime");
    }
    list
}

/// The VR servers running now, each with its oldest process (a second one is a leftover), from
/// the programs' names in `/proc`.
#[cfg(not(windows))]
fn running_servers() -> Vec<(VrServer, u32)> {
    let mut found: Vec<(VrServer, u32)> = Vec::new();
    let Ok(dir) = std::fs::read_dir("/proc") else { return found };
    for entry in dir.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else { continue };
        let Some(s) = SERVERS.iter().find(|s| s.process == comm.trim()) else { continue };
        match found.iter_mut().find(|(at, _)| *at == s.setting) {
            Some(f) if pid < f.1 => f.1 = pid,
            Some(_) => {}
            None => found.push((s.setting, pid)),
        }
    }
    found
}

/// A running server's own runtime manifest, from where its program is: beside it for SteamVR,
/// under its install's `share/openxr/1` for WiVRn and Monado. A Flatpak's server runs from
/// `/app`, which is its `.flatpak-info`'s `app-path` on the disk (loaded through the process's
/// own view of it, `/proc/<pid>/root`, a runtime came up without its Vulkan extension).
#[cfg(not(windows))]
fn server_manifest(pid: u32, s: &Server) -> Option<PathBuf> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let mut dir = server_folder(&exe, s.up)?.to_path_buf();
    if let Ok(rest) = dir.strip_prefix("/app") {
        let info = std::fs::read_to_string(format!("/proc/{pid}/root/.flatpak-info")).ok();
        if let Some(app) = info.as_deref().and_then(|i| i.lines().find_map(|l| l.strip_prefix("app-path="))) {
            dir = Path::new(app.trim()).join(rest);
        }
    }
    let plain = dir.join(s.file.trim_end_matches('/'));
    let at = if plain.exists() { plain } else { PathBuf::from(format!("/proc/{pid}/root")).join(plain.strip_prefix("/").unwrap_or(&plain)) };
    if !s.file.ends_with('/') {
        return at.is_file().then_some(at);
    }
    let mut manifests: Vec<PathBuf> = std::fs::read_dir(&at).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    // (The server's own by its name: two installed in one place have theirs side by side.)
    let of = s.name.to_lowercase();
    manifests.sort_by_key(|m| (!m.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&of)), m.clone()));
    manifests.into_iter().next()
}

/// The folder `up` folders up from the one a server's program `exe` is in.
#[cfg(not(windows))]
fn server_folder(exe: &Path, up: usize) -> Option<&Path> {
    let mut dir = exe.parent()?;
    for _ in 0..up {
        dir = dir.parent()?;
    }
    Some(dir)
}

/// Where the library a manifest names is: as given if absolute, beside the manifest if it has
/// folders, or found the way the system finds libraries if it is a bare name. (Beside the manifest
/// itself: the active runtime's is often a link to it.)
fn library_location(manifest: &Path, library: &str) -> PathBuf {
    let path = Path::new(library);
    if path.is_absolute() || path.components().count() <= 1 {
        return path.to_path_buf();
    }
    #[cfg(not(windows))]
    let manifest = &std::fs::canonicalize(manifest).unwrap_or_else(|_| manifest.to_path_buf());
    manifest.parent().map_or_else(|| path.to_path_buf(), |dir| dir.join(path))
}

/// The value of the first `"key": "value"` in a JSON text, unescaped. The manifests are small
/// and plain; this reads just what is needed of them.
fn json_string(text: &str, key: &str) -> Option<String> {
    let quoted = format!("\"{key}\"");
    let mut from = 0;
    while let Some(at) = text[from..].find(&quoted) {
        let rest = text[from + at + quoted.len()..].trim_start();
        from += at + quoted.len();
        let Some(rest) = rest.strip_prefix(':') else { continue };
        let rest = rest.trim_start().strip_prefix('"')?;
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
        return None;
    }
    None
}

#[cfg(windows)]
fn active_runtime() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let key = wide("SOFTWARE\\Khronos\\OpenXR\\1");
    let value = wide("ActiveRuntime");
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if status != 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]))).filter(|p| !p.as_os_str().is_empty())
}

#[cfg(not(windows))]
fn active_runtime() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = var("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".config")));
    let dirs = var("XDG_CONFIG_DIRS").map_or_else(|| vec![PathBuf::from("/etc/xdg")], |dirs| std::env::split_paths(&dirs).collect());
    runtime_manifests(home, dirs).into_iter().find(|path| path.is_file())
}

/// Where the Khronos loader looks for the active runtime's manifest on Linux, in its order:
/// the user's configuration folder, the system's ones, then `/etc`; in each, the file for this
/// machine's architecture before the plain one.
#[cfg(any(not(windows), test))]
fn runtime_manifests(home: Option<PathBuf>, dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
    home.into_iter()
        .chain(dirs)
        .chain(Some(PathBuf::from("/etc")))
        .flat_map(|dir| {
            let dir = dir.join("openxr").join("1");
            [dir.join(format!("active_runtime.{arch}.json")), dir.join("active_runtime.json")]
        })
        .collect()
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Loads the library and agrees with it on the loader interface, as the Khronos loader does:
/// interface version 1, OpenXR 1.x.
#[cfg(windows)]
fn open(library: &Path, name: String) -> Result<Runtime, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let path: Vec<u16> = library.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // A full path loads the libraries it needs from its own folder (SteamVR's are beside it).
    let flags = if library.is_absolute() { LOAD_WITH_ALTERED_SEARCH_PATH } else { 0 };
    let module = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), flags) };
    if module.is_null() {
        return Err(format!("load the VR runtime {name} ({}): error {}", library.display(), std::io::Error::last_os_error()));
    }
    let found = unsafe { GetProcAddress(module, c"xrNegotiateLoaderRuntimeInterface".as_ptr().cast()) };
    let negotiated = match found {
        Some(negotiate) => negotiate_with(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Negotiate>(negotiate) }, &name),
        None => Err(format!("the VR runtime {name} ({}) is not an OpenXR runtime", library.display())),
    };
    match negotiated {
        Ok(get_instance_proc_addr) => Ok(Runtime { get_instance_proc_addr, name, _library: module }),
        Err(e) => {
            unsafe { FreeLibrary(module) };
            Err(e)
        }
    }
}

/// [`open`] on Linux: the library through the system's loader (`dlopen`), which finds a bare
/// name on the library path and what a full path's library needs through its own run path.
#[cfg(not(windows))]
fn open(library: &Path, name: String) -> Result<Runtime, String> {
    let module = unsafe { libloading::Library::new(library) }.map_err(|e| format!("load the VR runtime {name} ({}): {e}", library.display()))?;
    let negotiate = unsafe { module.get::<Negotiate>(b"xrNegotiateLoaderRuntimeInterface\0") }
        .map(|f| *f)
        .map_err(|_| format!("the VR runtime {name} ({}) is not an OpenXR runtime", library.display()))?;
    let get_instance_proc_addr = negotiate_with(negotiate, &name)?;
    Ok(Runtime { get_instance_proc_addr, name, _library: std::mem::ManuallyDrop::new(module) })
}

/// `xrNegotiateLoaderRuntimeInterface`.
type Negotiate = unsafe extern "system" fn(*const sys::NegotiateLoaderInfo, *mut sys::NegotiateRuntimeRequest) -> sys::Result;

/// Agrees with the runtime `name` on the loader interface through its `negotiate`, and returns
/// its `xrGetInstanceProcAddr`.
fn negotiate_with(negotiate: Negotiate, name: &str) -> Result<sys::pfn::GetInstanceProcAddr, String> {
    let info = sys::NegotiateLoaderInfo {
        struct_type: sys::LoaderInterfaceStructs::LOADER_INFO,
        struct_version: sys::LOADER_INFO_STRUCT_VERSION as u32,
        struct_size: std::mem::size_of::<sys::NegotiateLoaderInfo>(),
        min_interface_version: 1,
        max_interface_version: sys::CURRENT_LOADER_RUNTIME_VERSION as u32,
        min_api_version: sys::Version::new(1, 0, 0),
        max_api_version: sys::Version::new(1, 0x3ff, 0xfff),
    };
    let mut request = sys::NegotiateRuntimeRequest {
        struct_type: sys::LoaderInterfaceStructs::RUNTIME_REQUEST,
        struct_version: sys::RUNTIME_INFO_STRUCT_VERSION as u32,
        struct_size: std::mem::size_of::<sys::NegotiateRuntimeRequest>(),
        runtime_interface_version: 0,
        runtime_api_version: sys::Version::new(0, 0, 0),
        get_instance_proc_addr: None,
    };
    let result = unsafe { negotiate(&info, &mut request) };
    if result.into_raw() < 0 {
        return Err(format!("the VR runtime {name} would not start: {result:?}"));
    }
    match request.get_instance_proc_addr {
        Some(get_instance_proc_addr) if request.runtime_interface_version == 1 && request.runtime_api_version.major() == 1 => Ok(get_instance_proc_addr),
        _ => Err(format!("the VR runtime {name} speaks a version of OpenXR this game does not")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn a_servers_manifest_is_looked_for_where_it_installs_it() {
        let at = |process: &str, exe: &str| {
            let s = SERVERS.iter().find(|s| s.process == process).unwrap();
            server_folder(Path::new(exe), s.up).map(|dir| dir.join(s.file.trim_end_matches('/')))
        };
        assert_eq!(at("wivrn-server", "/usr/bin/wivrn-server"), Some(PathBuf::from("/usr/share/openxr/1")));
        assert_eq!(at("monado-service", "/usr/local/bin/monado-service"), Some(PathBuf::from("/usr/local/share/openxr/1")));
        assert_eq!(
            at("vrserver", "/home/deck/.local/share/Steam/steamapps/common/SteamVR/bin/linux64/vrserver"),
            Some(PathBuf::from("/home/deck/.local/share/Steam/steamapps/common/SteamVR/steamxr_linux64.json"))
        );
        assert_eq!(at("vrserver", "/vrserver"), None);
    }

    #[test]
    fn reads_a_runtime_manifest() {
        let steamvr = r#"{
            "file_format_version" : "1.0.0",
            "runtime" : {
                "VALVE_runtime_is_steamvr" : true,
                "library_path" : "bin\\vrclient_x64.dll",
                "name" : "SteamVR"
            }
        }"#;
        assert_eq!(json_string(steamvr, "library_path").as_deref(), Some("bin\\vrclient_x64.dll"));
        assert_eq!(json_string(steamvr, "name").as_deref(), Some("SteamVR"));
        assert_eq!(json_string(steamvr, "missing"), None);
        // A key's name inside a value is not the key.
        assert_eq!(json_string(r#"{"a": "name", "name": "B\u00e9"}"#, "name").as_deref(), Some("Bé"));
    }

    #[cfg(windows)]
    #[test]
    fn finds_the_library_beside_its_manifest() {
        let manifest = Path::new("C:\\Steam\\SteamVR\\steamxr_win64.json");
        assert_eq!(library_location(manifest, "bin\\vrclient_x64.dll"), Path::new("C:\\Steam\\SteamVR\\bin\\vrclient_x64.dll"));
        assert_eq!(library_location(manifest, "runtime.dll"), Path::new("runtime.dll"));
        assert_eq!(library_location(manifest, "D:\\xr\\runtime.dll"), Path::new("D:\\xr\\runtime.dll"));
    }

    #[cfg(not(windows))]
    #[test]
    fn finds_the_library_beside_its_manifest() {
        let manifest = Path::new("/home/al/.steam/steamvr/steamxr_linux64.json");
        assert_eq!(library_location(manifest, "bin/linux64/vrclient.so"), Path::new("/home/al/.steam/steamvr/bin/linux64/vrclient.so"));
        assert_eq!(library_location(manifest, "libruntime.so"), Path::new("libruntime.so"));
        assert_eq!(library_location(manifest, "/opt/xr/libruntime.so"), Path::new("/opt/xr/libruntime.so"));
    }

    #[test]
    fn the_active_runtime_is_looked_for_as_the_khronos_loader_does() {
        let found = runtime_manifests(Some(PathBuf::from("/home/al/.config")), vec![PathBuf::from("/etc/xdg"), PathBuf::from("/usr/etc/xdg")]);
        let at = |dir: &str| [format!("{dir}/openxr/1/active_runtime.x86_64.json"), format!("{dir}/openxr/1/active_runtime.json")];
        let wanted: Vec<PathBuf> = ["/home/al/.config", "/etc/xdg", "/usr/etc/xdg", "/etc"].iter().flat_map(|dir| at(dir)).map(PathBuf::from).collect();
        if cfg!(target_arch = "x86_64") {
            assert_eq!(found, wanted);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn there_is_no_vr_on_macos() {
        assert_eq!(candidates(VrServer::Auto).err().as_deref(), Some("VR is not available on macOS"));
    }

    #[test]
    fn a_chosen_server_goes_first_and_the_rest_keep_their_order() {
        let names = |preferred| in_order(&SERVERS, preferred).map(|s| s.setting).collect::<Vec<_>>();
        let all: Vec<VrServer> = SERVERS.iter().map(|s| s.setting).collect();
        assert_eq!(names(VrServer::Auto), all);
        let last = *all.last().unwrap();
        let mut wanted = vec![last];
        wanted.extend(all.iter().copied().filter(|&s| s != last));
        assert_eq!(names(last), wanted);
    }

    #[test]
    fn a_runtime_is_listed_once() {
        let mut list = Vec::new();
        push(&mut list, PathBuf::from("/x/openxr/1/wivrn.json"), "WiVRn");
        push(&mut list, PathBuf::from("/x/openxr/1/wivrn.json"), "the system's active runtime");
        push(&mut list, PathBuf::from("/y/steamxr_linux64.json"), "SteamVR");
        assert_eq!(list.iter().map(|c| c.who.as_str()).collect::<Vec<_>>(), ["WiVRn", "SteamVR"]);
    }

    /// The servers running on this machine as found now, and the runtime each would be tried
    /// with: `cargo test -p sb4-xr lists_the_runtimes_it_would_try -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn lists_the_runtimes_it_would_try() {
        match candidates(VrServer::Auto) {
            Ok(list) => list.iter().for_each(|c| println!("{}: {}", c.who, c.manifest.display())),
            Err(e) => println!("{e}"),
        }
    }
}
