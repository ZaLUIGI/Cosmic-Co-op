//! A stand-in for Discord, for tests: it listens where the port looks (a pipe on Windows, a socket elsewhere, at a name the
//! test chooses), answers the handshake with READY, records every frame it is sent and can ping, hang, close the connection
//! or go away. It never touches a real Discord.

use crate::frame;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How a stand-in behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Answers the handshake and every command.
    Normal,
    /// Accepts and never says or reads anything.
    Hang,
}

/// One frame the stand-in was sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Got {
    pub opcode: u32,
    pub json: String,
}

#[derive(Default)]
struct State {
    got: Vec<Got>,
    connections: u32,
    /// Close the current connection.
    kick: bool,
    /// Send a ping to the current connection.
    ping: bool,
}

pub struct Standin {
    name: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// One accepted connection, read without waiting.
pub trait Wire {
    /// What is there: `None` if nothing yet, `Some(0)` if the client has gone.
    fn poll(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>>;
    fn put(&mut self, bytes: &[u8]) -> io::Result<()>;
}

impl Standin {
    /// Listens at `name` (a socket's path, a pipe's name).
    pub fn start(name: &str, mode: Mode) -> Standin {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (state, stop, name) = (state.clone(), stop.clone(), name.to_string());
            Some(std::thread::spawn(move || imp::serve(&name, mode, &state, &stop)))
        };
        Standin { name: name.to_string(), state, stop, thread }
    }

    pub fn frames(&self) -> Vec<Got> {
        self.state.lock().unwrap().got.clone()
    }

    /// The activities sent so far as their JSON, in order.
    pub fn commands(&self) -> Vec<String> {
        self.frames().into_iter().filter(|g| g.opcode == frame::FRAME).map(|g| g.json).collect()
    }

    pub fn connections(&self) -> u32 {
        self.state.lock().unwrap().connections
    }

    /// Closes the connection now open, as a Discord that restarts does.
    pub fn kick(&self) {
        self.state.lock().unwrap().kick = true;
    }

    pub fn ping(&self) {
        self.state.lock().unwrap().ping = true;
    }

    /// Waits until `done` holds of what was received, up to `seconds`.
    pub fn wait(&self, seconds: f64, done: impl Fn(&[Got]) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        while Instant::now() < end {
            if done(&self.frames()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        done(&self.frames())
    }
}

impl Drop for Standin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // (Woken until it has ended: on a busy computer the thread may not listen yet, and one that
        // began to after a single call that found nobody waited for the next for good.)
        if let Some(thread) = self.thread.take() {
            while !thread.is_finished() {
                imp::wake(&self.name);
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = thread.join();
        }
    }
}

/// Reads frames from one connection until it ends or the stand-in stops.
fn converse(wire: &mut dyn Wire, mode: Mode, state: &Mutex<State>, stop: &AtomicBool) {
    state.lock().unwrap().connections += 1;
    let mut pending: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    while !stop.load(Ordering::SeqCst) {
        {
            let mut s = state.lock().unwrap();
            if std::mem::take(&mut s.kick) {
                return;
            }
            if std::mem::take(&mut s.ping) && mode == Mode::Normal {
                drop(s);
                let _ = wire.put(&frame::encode(frame::PING, "{\"nonce\":\"ping\"}"));
            }
        }
        if mode == Mode::Hang {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        match wire.poll(&mut buf) {
            Ok(Some(0)) | Err(_) => return,
            Ok(Some(n)) => pending.extend_from_slice(&buf[..n]),
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
        }
        while pending.len() >= 8 {
            let (opcode, len) = frame::header(pending[..8].try_into().unwrap());
            if pending.len() < 8 + len {
                break;
            }
            let json = String::from_utf8_lossy(&pending[8..8 + len]).into_owned();
            pending.drain(..8 + len);
            state.lock().unwrap().got.push(Got { opcode, json: json.clone() });
            match opcode {
                frame::HANDSHAKE => {
                    let ready = "{\"cmd\":\"DISPATCH\",\"data\":{\"v\":1,\"config\":{},\"user\":{}},\"evt\":\"READY\",\"nonce\":null}";
                    let _ = wire.put(&frame::encode(frame::FRAME, ready));
                }
                frame::FRAME => {
                    let nonce = frame::string_field(&json, "nonce").unwrap_or_default();
                    let reply = format!("{{\"cmd\":\"SET_ACTIVITY\",\"data\":{{}},\"evt\":null,\"nonce\":{}}}", frame::quote(&nonce));
                    let _ = wire.put(&frame::encode(frame::FRAME, &reply));
                }
                frame::CLOSE => return,
                _ => {}
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    struct Socket(UnixStream);

    impl Wire for Socket {
        fn poll(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            match self.0.read(buf) {
                Ok(n) => Ok(Some(n)),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(e),
            }
        }
        fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.0.set_nonblocking(false)?;
            let r = self.0.write_all(bytes);
            self.0.set_nonblocking(true)?;
            r
        }
    }

    pub fn serve(name: &str, mode: Mode, state: &Mutex<State>, stop: &AtomicBool) {
        let _ = std::fs::remove_file(name);
        let Ok(listener) = UnixListener::bind(name) else { return };
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else { continue };
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_nonblocking(true);
            converse(&mut Socket(stream), mode, state, stop);
        }
        let _ = std::fs::remove_file(name);
    }

    /// Lets the accepting thread see that it is to stop.
    pub fn wake(name: &str) {
        let _ = UnixStream::connect(name);
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::link::imp::{ERROR_BROKEN_PIPE, Handle, ReadFile, WriteFile, pipe_name, wide};
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, instances: u32, out: u32, input: u32, wait: u32, security: *mut c_void) -> Handle;
        fn ConnectNamedPipe(pipe: Handle, overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(pipe: Handle) -> i32;
        fn PeekNamedPipe(pipe: Handle, buf: *mut u8, len: u32, read: *mut u32, avail: *mut u32, left: *mut u32) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    const PIPE_ACCESS_DUPLEX: u32 = 3;
    const ERROR_PIPE_CONNECTED: i32 = 535;

    struct Pipe(Handle);

    impl Wire for Pipe {
        fn poll(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            let mut avail = 0u32;
            // SAFETY: the handle is an open pipe; only the count of waiting bytes is asked for.
            if unsafe { PeekNamedPipe(self.0, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut()) } == 0 {
                return match io::Error::last_os_error().raw_os_error() {
                    Some(ERROR_BROKEN_PIPE) => Ok(Some(0)),
                    _ => Err(io::Error::last_os_error()),
                };
            }
            if avail == 0 {
                return Ok(None);
            }
            let mut done = 0u32;
            // SAFETY: `buf` is valid for its length; bytes are waiting, so this does not block.
            if unsafe { ReadFile(self.0, buf.as_mut_ptr(), buf.len() as u32, &mut done, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Some(done as usize))
        }

        fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
            let mut done = 0u32;
            // SAFETY: the slice is valid for its length.
            if unsafe { WriteFile(self.0, bytes.as_ptr(), bytes.len() as u32, &mut done, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    pub fn serve(name: &str, mode: Mode, state: &Mutex<State>, stop: &AtomicBool) {
        let wide_name = wide(&pipe_name(name));
        while !stop.load(Ordering::SeqCst) {
            // SAFETY: the name ends in a zero.
            let pipe = unsafe { CreateNamedPipeW(wide_name.as_ptr(), PIPE_ACCESS_DUPLEX, 0, 1, 65536, 65536, 0, std::ptr::null_mut()) };
            if pipe as isize == -1 {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            // SAFETY: an open pipe; blocks until a client comes (`wake` makes one when the stand-in ends).
            let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0 || io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED);
            if connected && !stop.load(Ordering::SeqCst) {
                converse(&mut Pipe(pipe), mode, state, stop);
            }
            // SAFETY: the pipe is ours; its client sees the end.
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
        }
    }

    pub fn wake(name: &str) {
        let _ = crate::link::connect(name);
    }
}
