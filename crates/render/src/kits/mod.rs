//! The upscaler kits' own programs (AMD's FidelityFX SDK, Intel's XeSS SDK), loaded from the
//! kits folder where `sb4 build` fetched them (`hd/kits/<kit>/`, checked against their pins
//! there; see `tools/hd-pack/src/kits.rs`). Nothing of them is in the repository: their
//! functions and structures are declared here as their headers lay them out, and a kit that is
//! not there is simply not offered.
//!
//! DLSS on Linux (x86-64) is DLSS's own Linux programs, run by the NVIDIA driver's NGX
//! (`dlss_ngx.rs`), in place of Streamline (`dlss.rs`), through the same functions.

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub(crate) mod dlss;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "dlss_ngx.rs"]
pub(crate) mod dlss;
pub(crate) mod ffx;
pub(crate) mod xess;

use std::ffi::CStr;
use std::path::{Path, PathBuf};

use sb4_settings::Upscaler;

/// A kit's program under `kits`, if the kit was fetched whole and has it. The kits are Windows
/// programs, but FSR's and DLSS's: on Linux FSR's is FSR 3.1 built from AMD's open source (see
/// [`ffx`]) and DLSS's is NVIDIA's own Linux programs (see [`dlss`]); on macOS there is none.
fn kit_program(kits: &Path, upscaler: Upscaler, program: &str) -> Option<PathBuf> {
    let id = upscaler.kit()?;
    let path = kits.join(id).join(program);
    (sb4_hd::upscaler_usable(kits, id) && path.is_file()).then_some(path)
}

/// The FidelityFX SDK's loader, where it was fetched.
pub(crate) fn fsr_program(kits: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(loader) = sb4_hd::modular_fsr(kits) {
        return Some(loader);
    }
    kit_program(kits, Upscaler::Fsr, ffx::LOADER)
}

/// XeSS's program, where it was fetched.
pub(crate) fn xess_program(kits: &Path) -> Option<PathBuf> {
    kit_program(kits, Upscaler::Xess, xess::PROGRAM)
}

/// Streamline's program (DLSS's way in), or on Linux DLSS's own, where it was fetched.
pub(crate) fn dlss_program(kits: &Path) -> Option<PathBuf> {
    kit_program(kits, Upscaler::Dlss, dlss::PROGRAM)
}

/// The FidelityFX loader, where FSR 3 frame generation's program was fetched beside it (the
/// loader finds it there). Windows only: Linux's FSR is the upscaler alone.
pub(crate) fn fsr_frame_generation(kits: &Path) -> Option<PathBuf> {
    fsr_program(kits).filter(|_| cfg!(windows) && sb4_hd::frame_generation_fetched(kits, "fsr"))
}

/// The frame generation on offer with the kits in `kits`: those fetched with their frame
/// generation. Off always.
pub fn frame_generation_offered(kits: Option<&Path>) -> Vec<sb4_settings::FrameGeneration> {
    let mut offered = vec![sb4_settings::FrameGeneration::Off];
    if kits.and_then(fsr_frame_generation).is_some() {
        offered.push(sb4_settings::FrameGeneration::Fsr);
    }
    // DLSS's, a Streamline plugin beside the DLSS upscaler's (Windows only: Linux's DLSS has none).
    if cfg!(windows) && kits.is_some_and(|k| dlss_program(k).is_some() && sb4_hd::frame_generation_fetched(k, "dlss")) {
        offered.push(sb4_settings::FrameGeneration::Dlss);
    }
    offered
}

/// The upscalers on offer with the kits in `kits`: Off and FSR 3.1 always (it is the renderer's
/// own passes where AMD's library is not there, see `crate::fsr3`), FSR 4 with the Windows
/// kit or a local Linux SDK 2.x pair, and XeSS and DLSS where
/// their kits were.
pub fn offered(kits: Option<&Path>) -> Vec<Upscaler> {
    let mut offered = vec![Upscaler::Off, Upscaler::Fsr];
    if let Some(kits) = kits {
        if fsr_program(kits).is_some_and(|loader| ffx::sdk2(&loader)) {
            offered.push(Upscaler::Fsr4);
        }
        if xess_program(kits).is_some() {
            offered.push(Upscaler::Xess);
        }
        if dlss_program(kits).is_some() {
            offered.push(Upscaler::Dlss);
        }
    }
    offered
}

/// A loaded program, let go when dropped.
pub(crate) struct Library {
    /// The module's handle (an `HMODULE`), as a number so that the renderer can move between
    /// threads.
    #[cfg_attr(not(windows), allow(dead_code))]
    handle: usize,
    pub path: PathBuf,
}

impl Library {
    /// Loads the program at `path`; what it loads in turn is looked for beside it first.
    #[cfg(windows)]
    pub(crate) fn open(path: &Path) -> Result<Library, String> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let handle = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if handle.is_null() {
            return Err(format!("{} could not be loaded ({})", path.display(), std::io::Error::last_os_error()));
        }
        Ok(Library { handle: handle as usize, path: path.to_path_buf() })
    }

    /// Linux: loads the library at `path`; what it needs in turn is found beside it by its own
    /// search path (`$ORIGIN`).
    #[cfg(target_os = "linux")]
    pub(crate) fn open(path: &Path) -> Result<Library, String> {
        // SAFETY: the kit's library, which runs no code of its own as it is loaded but its C++
        // runtime's.
        let library = unsafe { libloading::Library::new(path) }.map_err(|e| format!("{} could not be loaded ({e})", path.display()))?;
        Ok(Library { handle: Box::into_raw(Box::new(library)) as usize, path: path.to_path_buf() })
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    pub(crate) fn open(path: &Path) -> Result<Library, String> {
        Err(format!("{}: the kits are loaded on Windows and Linux only", path.display()))
    }

    /// The function `name`, as type `F` (a function pointer of the program's own signature).
    ///
    /// # Safety
    /// `F` must be the function's true type.
    #[cfg(windows)]
    pub(crate) unsafe fn function<F: Copy>(&self, name: &CStr) -> Result<F, String> {
        use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
        assert_eq!(size_of::<F>(), size_of::<usize>(), "a function pointer");
        let found = unsafe { GetProcAddress(self.handle as _, name.as_ptr() as *const u8) };
        match found {
            Some(f) => Ok(unsafe { std::mem::transmute_copy::<unsafe extern "system" fn() -> isize, F>(&f) }),
            None => Err(format!("{} has no function {}", self.path.display(), name.to_string_lossy())),
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) unsafe fn function<F: Copy>(&self, name: &CStr) -> Result<F, String> {
        assert_eq!(size_of::<F>(), size_of::<usize>(), "a function pointer");
        let library = unsafe { &*(self.handle as *const libloading::Library) };
        match unsafe { library.get::<F>(name.to_bytes_with_nul()) } {
            Ok(f) => Ok(*f),
            Err(_) => Err(format!("{} has no function {}", self.path.display(), name.to_string_lossy())),
        }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    pub(crate) unsafe fn function<F: Copy>(&self, name: &CStr) -> Result<F, String> {
        Err(format!("{} has no function {}", self.path.display(), name.to_string_lossy()))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::FreeLibrary(self.handle as _);
        }
        // SAFETY: made by `open` from a box, and let go of once.
        #[cfg(target_os = "linux")]
        drop(unsafe { Box::from_raw(self.handle as *mut libloading::Library) });
    }
}

/// A kit's wide character (C's `wchar_t`): UTF-16 on Windows, UTF-32 elsewhere.
#[cfg(windows)]
pub(crate) type WideChar = u16;
#[cfg(not(windows))]
pub(crate) type WideChar = u32;

/// Wide text from a kit (FidelityFX's messages), up to its terminating zero.
#[cfg(not(windows))]
pub(crate) fn wide_text(text: *const u32) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut out = String::new();
    // Bounded, should a message not end.
    for n in 0..4096 {
        let c = unsafe { *text.add(n) };
        if c == 0 {
            break;
        }
        out.push(char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    out
}

/// UTF-16 text from a kit (FidelityFX's messages), up to its terminating zero.
#[cfg(windows)]
pub(crate) fn wide_text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut n = 0;
    // Bounded, should a message not end.
    while n < 4096 && unsafe { *text.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, n) })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use sb4_settings::Upscaler as U;

    /// macOS: the kits are Windows programs, so none is loaded there, even one that is there
    /// whole; see `kit_program`. FSR is offered all the same, as the renderer's own.
    #[test]
    #[cfg(not(any(windows, target_os = "linux")))]
    fn no_kit_is_offered_on_a_mac() {
        let kits = std::env::temp_dir().join(format!("sb4-render-kits-elsewhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&kits);
        std::fs::create_dir_all(kits.join("fsr")).unwrap();
        std::fs::write(kits.join("fsr").join(ffx::LOADER), b"").unwrap();
        std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(kits.join("fsr").join(sb4_hd::frame_generation_program("fsr").unwrap()), b"").unwrap();
        assert_eq!(fsr_program(&kits), None);
        assert_eq!(offered(Some(&kits)), vec![sb4_settings::Upscaler::Off, sb4_settings::Upscaler::Fsr]);
        assert_eq!(frame_generation_offered(Some(&kits)), vec![sb4_settings::FrameGeneration::Off]);
        let _ = std::fs::remove_dir_all(&kits);
    }

    /// Linux: FSR's upscaler with its Linux library, and on x86-64 DLSS's with its, and no other
    /// kit, nor frame generation.
    #[test]
    #[cfg(target_os = "linux")]
    fn modular_fsr_takes_precedence_only_while_complete() {
        use sb4_settings::Upscaler as U;
        let kits = std::env::temp_dir().join(format!("sb4-linux-sdk2-{}", std::process::id()));
        let dir = kits.join("fsr/sdk2");
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = kits.join("fsr").join(ffx::LOADER);
        let loader = dir.join("libamd_fidelityfx_loader_vk.so");
        std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(&legacy, b"").unwrap();
        std::fs::write(&loader, b"").unwrap();
        assert_eq!(fsr_program(&kits), Some(legacy));
        assert!(!offered(Some(&kits)).contains(&U::Fsr4));
        std::fs::write(dir.join("amd_fidelityfx_upscaler_vk.so"), b"").unwrap();
        assert_eq!(fsr_program(&kits), Some(loader));
        assert!(offered(Some(&kits)).contains(&U::Fsr4));
        assert!(fsr_frame_generation(&kits).is_none());
        let _ = std::fs::remove_dir_all(kits);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn only_fsrs_upscaler_is_offered_on_linux() {
        let kits = std::env::temp_dir().join(format!("sb4-render-kits-linux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&kits);
        std::fs::create_dir_all(kits.join("fsr")).unwrap();
        std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(kits.join("fsr").join("amd_fidelityfx_loader_vk.dll"), b"").unwrap();
        std::fs::write(kits.join("fsr").join(sb4_hd::frame_generation_program("fsr").unwrap()), b"").unwrap();
        // The Windows kit alone: not loaded here (FSR is offered all the same, as the renderer's
        // own passes).
        assert_eq!(fsr_program(&kits), None);
        assert_eq!(offered(Some(&kits)), vec![sb4_settings::Upscaler::Off, sb4_settings::Upscaler::Fsr]);
        std::fs::write(kits.join("fsr").join(ffx::LOADER), b"").unwrap();
        assert_eq!(fsr_program(&kits), Some(kits.join("fsr").join(ffx::LOADER)), "AMD's, with its Linux library");
        assert_eq!(offered(Some(&kits)), vec![sb4_settings::Upscaler::Off, sb4_settings::Upscaler::Fsr]);
        assert_eq!(frame_generation_offered(Some(&kits)), vec![sb4_settings::FrameGeneration::Off]);
        std::fs::create_dir_all(kits.join("xess")).unwrap();
        std::fs::write(kits.join("xess").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(kits.join("xess").join(xess::PROGRAM), b"").unwrap();
        assert_eq!(offered(Some(&kits)).last(), Some(&sb4_settings::Upscaler::Fsr));
        // DLSS: Windows' kit is not loaded here; on x86-64 its Linux library is, without frame
        // generation.
        std::fs::create_dir_all(kits.join("dlss")).unwrap();
        std::fs::write(kits.join("dlss").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(kits.join("dlss").join("sl.interposer.dll"), b"").unwrap();
        std::fs::write(kits.join("dlss").join(sb4_hd::frame_generation_program("dlss").unwrap()), b"").unwrap();
        assert_eq!(offered(Some(&kits)).last(), Some(&sb4_settings::Upscaler::Fsr));
        std::fs::write(kits.join("dlss").join(sb4_hd::DLSS_LINUX_LIBRARY), b"").unwrap();
        let x86_64 = cfg!(target_arch = "x86_64");
        assert_eq!(offered(Some(&kits)).last() == Some(&sb4_settings::Upscaler::Dlss), x86_64);
        assert_eq!(frame_generation_offered(Some(&kits)), vec![sb4_settings::FrameGeneration::Off]);
        let _ = std::fs::remove_dir_all(&kits);
    }

    #[test]
    #[cfg(windows)]
    fn a_kit_is_offered_only_when_fetched_whole() {
        let kits = std::env::temp_dir().join(format!("sb4-render-kits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&kits);
        // (FSR is the renderer's own where the kit is not there.)
        assert_eq!(offered(None), vec![sb4_settings::Upscaler::Off, sb4_settings::Upscaler::Fsr]);
        assert_eq!(offered(Some(&kits)), vec![sb4_settings::Upscaler::Off, sb4_settings::Upscaler::Fsr]);
        std::fs::create_dir_all(kits.join("fsr")).unwrap();
        std::fs::write(kits.join("fsr").join(ffx::LOADER), b"").unwrap();
        // Not finished: no stamp, so AMD's program is not used.
        assert!(fsr_program(&kits).is_none());
        std::fs::write(kits.join("fsr").join(sb4_hd::KIT_STAMP), b"").unwrap();
        assert!(fsr_program(&kits).is_some());
        // With AMD's program FSR 4 is offered beside FSR 3.1 (whether a Radeon runs it is for the window to say).
        assert_eq!(offered(Some(&kits)), vec![U::Off, U::Fsr, U::Fsr4]);
        // FSR's frame generation only with its own program beside the loader.
        assert_eq!(frame_generation_offered(Some(&kits)), vec![sb4_settings::FrameGeneration::Off]);
        std::fs::write(kits.join("fsr").join(sb4_hd::frame_generation_program("fsr").unwrap()), b"").unwrap();
        assert_eq!(frame_generation_offered(Some(&kits)), vec![sb4_settings::FrameGeneration::Off, sb4_settings::FrameGeneration::Fsr]);
        std::fs::create_dir_all(kits.join("xess")).unwrap();
        std::fs::write(kits.join("xess").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(kits.join("xess").join(xess::PROGRAM), b"").unwrap();
        assert_eq!(offered(Some(&kits)), vec![U::Off, U::Fsr, U::Fsr4, U::Xess]);
        std::fs::create_dir_all(kits.join("dlss")).unwrap();
        std::fs::write(kits.join("dlss").join(sb4_hd::KIT_STAMP), b"").unwrap();
        std::fs::write(kits.join("dlss").join(dlss::PROGRAM), b"").unwrap();
        assert_eq!(offered(Some(&kits)).last(), Some(&sb4_settings::Upscaler::Dlss));
        // DLSS's frame generation only with its plugin beside Streamline.
        assert_eq!(frame_generation_offered(Some(&kits)).last(), Some(&sb4_settings::FrameGeneration::Fsr));
        std::fs::write(kits.join("dlss").join(sb4_hd::frame_generation_program("dlss").unwrap()), b"").unwrap();
        assert_eq!(frame_generation_offered(Some(&kits)).last(), Some(&sb4_settings::FrameGeneration::Dlss));
        let _ = std::fs::remove_dir_all(&kits);
    }

    #[test]
    fn a_kits_wide_text_is_read_to_its_end() {
        #[cfg(windows)]
        let text: Vec<u16> = "FSR: hello".encode_utf16().chain([0, 65]).collect();
        #[cfg(not(windows))]
        let text: Vec<u32> = "FSR: hello".chars().map(u32::from).chain([0, 65]).collect();
        assert_eq!(wide_text(text.as_ptr()), "FSR: hello");
        assert_eq!(wide_text(std::ptr::null()), "");
    }
}
