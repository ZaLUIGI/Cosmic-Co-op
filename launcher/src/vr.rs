//! Signals to the game while it runs in VR.

/// Asks the game running in VR to put the screen in front of where the player is looking.
/// Returns false when no game is running in VR to ask.
#[cfg(windows)]
pub fn recenter() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    let name: Vec<u16> = sb4_settings::VR_RECENTER_EVENT.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the name is a live, NUL-terminated wide string; the handle is closed after use.
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if event.is_null() {
            return false;
        }
        let set = SetEvent(event) != 0;
        CloseHandle(event);
        set
    }
}

/// Linux: makes the file the game running in VR looks for, if one is running in VR (its file
/// names a process that is alive).
#[cfg(not(windows))]
pub fn recenter() -> bool {
    let (running, asked) = sb4_settings::vr_recenter_files();
    let alive = std::fs::read_to_string(&running)
        .ok()
        .and_then(|id| id.trim().parse::<u32>().ok())
        .is_some_and(crate::updates::update::process_alive);
    alive && std::fs::write(asked, b"").is_ok()
}
