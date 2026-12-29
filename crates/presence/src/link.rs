//! The connection to Discord: a named pipe on Windows, a Unix socket elsewhere, both with time limits on every read and
//! write so that a Discord that hangs can never hold the thread that talks to it for long.

use std::io;
use std::time::Duration;

/// One open connection.
pub trait Link: Send {
    /// Writes all of `bytes`; an error if that takes longer than `timeout`.
    fn send(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<()>;
    /// Reads what is there, up to `buf.len()` bytes: `None` when nothing came within `timeout`, `Some(0)` when Discord has
    /// closed the connection.
    fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>>;
}

/// Where Discord's connection may be, in the order to try: ten numbered places in each folder Discord uses.
/// `only`, when given, is the only one (the tests' stand-in); it is a socket's path, or a pipe's name on Windows.
pub fn endpoints(only: Option<&str>) -> Vec<String> {
    if let Some(only) = only {
        return vec![only.to_string()];
    }
    #[cfg(windows)]
    {
        (0..10).map(|n| format!(r"\\.\pipe\discord-ipc-{n}")).collect()
    }
    #[cfg(not(windows))]
    {
        let mut folders: Vec<String> = Vec::new();
        for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Some(dir) = std::env::var_os(var).and_then(|d| d.into_string().ok()).filter(|d| !d.is_empty()) {
                folders.push(dir);
            }
        }
        folders.push("/tmp".into());
        // Discord in a Flatpak or a Snap keeps its socket in a folder of its own under the runtime folder.
        let runtime: Vec<String> = folders.clone();
        for dir in runtime {
            for sub in ["app/com.discordapp.Discord", "app/com.discordapp.DiscordCanary", "snap.discord", "snap.discord-canary"] {
                folders.push(format!("{}/{sub}", dir.trim_end_matches('/')));
            }
        }
        let mut out: Vec<String> = Vec::new();
        for dir in folders {
            for n in 0..10 {
                let path = format!("{}/discord-ipc-{n}", dir.trim_end_matches('/'));
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
        out
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    pub struct Socket(UnixStream);

    pub fn connect(path: &str) -> io::Result<Box<dyn Link>> {
        // A socket that is not there is the usual answer; it costs nothing to ask.
        if !std::path::Path::new(path).exists() {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Box::new(Socket(UnixStream::connect(path)?)))
    }

    impl Link for Socket {
        fn send(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<()> {
            self.0.set_write_timeout(Some(timeout.max(Duration::from_millis(1))))?;
            self.0.write_all(bytes)
        }

        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
            self.0.set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
            match self.0.read(buf) {
                Ok(n) => Ok(Some(n)),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => Ok(None),
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Ok(Some(0)),
                Err(e) => Err(e),
            }
        }
    }
}

#[cfg(windows)]
pub mod imp {
    use super::*;
    use std::ffi::c_void;

    pub type Handle = *mut c_void;

    #[repr(C)]
    pub struct Overlapped {
        pub internal: usize,
        pub internal_high: usize,
        pub offset: u32,
        pub offset_high: u32,
        pub event: Handle,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateFileW(name: *const u16, access: u32, share: u32, security: *mut c_void, disposition: u32, flags: u32, template: Handle) -> Handle;
        pub fn CreateEventW(security: *mut c_void, manual: i32, initial: i32, name: *const u16) -> Handle;
        pub fn ReadFile(file: Handle, buf: *mut u8, len: u32, done: *mut u32, overlapped: *mut Overlapped) -> i32;
        pub fn WriteFile(file: Handle, buf: *const u8, len: u32, done: *mut u32, overlapped: *mut Overlapped) -> i32;
        pub fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        pub fn GetOverlappedResult(file: Handle, overlapped: *mut Overlapped, done: *mut u32, wait: i32) -> i32;
        pub fn CancelIoEx(file: Handle, overlapped: *mut Overlapped) -> i32;
        pub fn CloseHandle(handle: Handle) -> i32;
    }

    const GENERIC_READ_WRITE: u32 = 0xC000_0000;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    pub const ERROR_IO_PENDING: i32 = 997;
    pub const ERROR_BROKEN_PIPE: i32 = 109;
    pub const ERROR_NO_DATA: i32 = 232;
    pub const ERROR_PIPE_NOT_CONNECTED: i32 = 233;
    const WAIT_OBJECT_0: u32 = 0;

    pub struct Pipe {
        handle: Handle,
        event: Handle,
    }

    // SAFETY: the handles are used by one thread at a time (the connection is moved, never shared).
    unsafe impl Send for Pipe {}

    impl Drop for Pipe {
        fn drop(&mut self) {
            // SAFETY: both handles are open and owned here.
            unsafe {
                CloseHandle(self.handle);
                CloseHandle(self.event);
            }
        }
    }

    pub fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    /// The full name of a pipe from a bare one (a test's `name`) or a full one.
    pub fn pipe_name(name: &str) -> String {
        if name.starts_with(r"\\") { name.to_string() } else { format!(r"\\.\pipe\{name}") }
    }

    pub fn connect(name: &str) -> io::Result<Box<dyn Link>> {
        let name = wide(&pipe_name(name));
        // SAFETY: `name` ends in a zero; the handle is closed by Pipe's drop.
        let handle = unsafe { CreateFileW(name.as_ptr(), GENERIC_READ_WRITE, 0, std::ptr::null_mut(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, std::ptr::null_mut()) };
        if handle as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: plain call; a manual-reset event, not signalled.
        let event = unsafe { CreateEventW(std::ptr::null_mut(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            let e = io::Error::last_os_error();
            // SAFETY: the handle was just opened.
            unsafe { CloseHandle(handle) };
            return Err(e);
        }
        Ok(Box::new(Pipe { handle, event }))
    }

    impl Pipe {
        /// One overlapped read or write, waited for at most `timeout`; what is done is kept when the time runs out.
        fn transfer(&mut self, write: bool, buf: *mut u8, len: usize, timeout: Duration) -> io::Result<Option<usize>> {
            let mut overlapped = Overlapped { internal: 0, internal_high: 0, offset: 0, offset_high: 0, event: self.event };
            let mut done = 0u32;
            let len = len.min(u32::MAX as usize) as u32;
            // SAFETY: `buf` is valid for `len` bytes and `overlapped` outlives the operation: it is waited for (or cancelled
            // and waited for) before this function returns.
            let ok = unsafe {
                if write { WriteFile(self.handle, buf, len, &mut done, &mut overlapped) } else { ReadFile(self.handle, buf, len, &mut done, &mut overlapped) }
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(ERROR_IO_PENDING) => {}
                    Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED) => return Ok(Some(0)),
                    _ => return Err(error),
                }
                let ms = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
                // SAFETY: the event is open.
                let waited = unsafe { WaitForSingleObject(self.event, ms) };
                if waited != WAIT_OBJECT_0 {
                    // SAFETY: cancels this operation, then waits until it has let go of the buffer.
                    unsafe {
                        CancelIoEx(self.handle, &mut overlapped);
                        GetOverlappedResult(self.handle, &mut overlapped, &mut done, 1);
                    }
                    return if done > 0 { Ok(Some(done as usize)) } else { Ok(None) };
                }
                // SAFETY: the operation has finished.
                if unsafe { GetOverlappedResult(self.handle, &mut overlapped, &mut done, 0) } == 0 {
                    return match io::Error::last_os_error().raw_os_error() {
                        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED) => Ok(Some(0)),
                        _ => Err(io::Error::last_os_error()),
                    };
                }
            }
            Ok(Some(done as usize))
        }
    }

    impl Link for Pipe {
        fn send(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<()> {
            let start = std::time::Instant::now();
            let mut sent = 0;
            while sent < bytes.len() {
                let left = timeout.saturating_sub(start.elapsed());
                // SAFETY of the pointer: the slice is valid for the length given.
                match self.transfer(true, bytes[sent..].as_ptr() as *mut u8, bytes.len() - sent, left)? {
                    Some(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                    Some(n) => sent += n,
                    None => return Err(io::ErrorKind::TimedOut.into()),
                }
            }
            Ok(())
        }

        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<usize>> {
            self.transfer(false, buf.as_mut_ptr(), buf.len(), timeout)
        }
    }
}

pub fn connect(endpoint: &str) -> io::Result<Box<dyn Link>> {
    imp::connect(endpoint)
}
