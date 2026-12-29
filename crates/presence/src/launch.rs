//! How Discord starts the game for someone who joins a friend while it is not running: a link of its own, `discord-<id>:`.

/// Has that link open `program`, for this user. The link's text is not passed on: anything may open a link.
#[cfg(windows)]
pub fn register(application: &str, program: &std::path::Path) {
    let program = program.display();
    let key = format!("Software\\Classes\\discord-{application}");
    for (key, name, value) in [
        (key.clone(), "", format!("URL:Run game {application} protocol")),
        (key.clone(), "URL Protocol", String::new()),
        (format!("{key}\\DefaultIcon"), "", program.to_string()),
        (format!("{key}\\shell\\open\\command"), "", format!("\"{program}\"")),
    ] {
        set(&key, name, &value);
    }
}

#[cfg(not(windows))]
pub fn register(_application: &str, _program: &std::path::Path) {}

#[cfg(windows)]
fn set(key: &str, name: &str, value: &str) {
    use crate::link::imp::wide;
    use std::ffi::c_void;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegSetKeyValueW(root: *mut c_void, key: *const u16, name: *const u16, kind: u32, data: *const c_void, bytes: u32) -> i32;
    }
    const CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const TEXT: u32 = 1;
    let (key, name, value) = (wide(key), wide(name), wide(value));
    // SAFETY: the texts end in a zero and outlive the call, and the length is the value's own.
    unsafe { RegSetKeyValueW(CURRENT_USER as *mut c_void, key.as_ptr(), name.as_ptr(), TEXT, value.as_ptr().cast(), (value.len() * 2) as u32) };
}
