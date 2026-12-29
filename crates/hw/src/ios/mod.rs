//! The console's system software, served natively.
//!
//! Games do not touch storage, the disc drive or most peripherals directly: their SDK sends
//! open / close / read / write / seek / ioctl / ioctlv requests to the system software through the
//! IPC registers. Each request is a small block in guest memory; this module decodes it, runs it
//! against a [`Device`], and writes the reply back.

mod bluetooth;
pub mod di;
pub mod es;
pub mod fs;
mod net;
mod stm;

use crate::log_at;
use es::Title;
use sb4_runtime::Mem;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Error codes the SDK understands.
pub mod err {
    pub const OK: i32 = 0;
    pub const EACCES: i32 = -1;
    pub const EEXIST: i32 = -2;
    pub const EINVAL: i32 = -4;
    pub const ENOENT: i32 = -6;
}

/// A guest buffer named by a request.
#[derive(Clone, Copy, Debug)]
pub struct Buf {
    pub addr: u32,
    pub len: u32,
}

pub enum Reply {
    /// Answer immediately with this return value.
    Now(i32),
    /// The request stays open (event hooks that only fire on reset or power-off).
    Never,
}

pub trait Device: Send {
    fn read(&mut self, _mem: Mem, _buf: Buf) -> Reply {
        Reply::Now(err::EINVAL)
    }
    fn write(&mut self, _mem: Mem, _buf: Buf) -> Reply {
        Reply::Now(err::EINVAL)
    }
    fn seek(&mut self, _offset: u32, _whence: u32) -> Reply {
        Reply::Now(err::EINVAL)
    }
    fn ioctl(&mut self, _mem: Mem, request: u32, _input: Buf, _output: Buf) -> Reply {
        log_at!(1, "[ios] unhandled ioctl {request:#x}");
        Reply::Now(err::EINVAL)
    }
    fn ioctlv(&mut self, _mem: Mem, request: u32, _inputs: &[Buf], _outputs: &[Buf]) -> Reply {
        log_at!(1, "[ios] unhandled ioctlv {request:#x}");
        Reply::Now(err::EINVAL)
    }
    /// Like [`Device::ioctlv`], for devices that may answer `Reply::Never` now and finish the
    /// request later: `id` identifies the request for [`Device::take_finished`].
    fn ioctlv_held(&mut self, mem: Mem, _id: u32, request: u32, inputs: &[Buf], outputs: &[Buf]) -> Reply {
        self.ioctlv(mem, request, inputs, outputs)
    }
    /// Requests held earlier that are now complete, with their return values.
    fn take_finished(&mut self) -> Vec<(u32, i32)> {
        Vec::new()
    }
    /// The descriptor is closed: finishes what was open (a file's writes are put in its place)
    /// and returns the result of closing it.
    fn close(&mut self) -> i32 {
        err::OK
    }
}

mod cmd {
    pub const OPEN: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const READ: u32 = 3;
    pub const WRITE: u32 = 4;
    pub const SEEK: u32 = 5;
    pub const IOCTL: u32 = 6;
    pub const IOCTLV: u32 = 7;
    pub const REPLY: u32 = 8;
}

/// What the services need to know about the host and the running title.
pub struct Environment {
    /// Host folder standing in for internal storage.
    pub nand: PathBuf,
    /// The extracted game partition.
    pub disc: PathBuf,
    /// The disc's file table, and the files served in place of its own.
    pub patches: Arc<sb4_disc::Patches>,
    pub title: Arc<Title>,
    /// The title's two-character maker code, used as the owner group of its files.
    pub group_id: u16,
    /// Where the save as it was is kept before the game replaces it, if anywhere.
    pub save_backups: Option<Arc<crate::saves::SaveBackups>>,
}

#[derive(Default)]
pub struct Ios {
    open: HashMap<i32, (String, Box<dyn Device>)>,
    next_fd: i32,
    env: Option<Environment>,
}

impl Ios {
    pub fn configure(&mut self, env: Environment) {
        self.env = Some(env);
    }

    fn open_device(&mut self, path: &str, mode: u32) -> i32 {
        let Some(env) = &self.env else { return err::ENOENT };
        let device: Box<dyn Device> = match path {
            "/dev/stm/immediate" => Box::new(stm::Immediate),
            "/dev/stm/eventhook" => Box::new(stm::EventHook),
            "/dev/fs" => Box::new(fs::FileSystem { root: env.nand.clone(), group_id: env.group_id }),
            "/dev/es" => Box::new(es::TitleServices { title: env.title.clone() }),
            "/dev/di" => match di::DiscDrive::new(&env.disc, &env.patches, env.title.clone()) {
                Ok(drive) => Box::new(drive),
                Err(e) => {
                    eprintln!("[disc] cannot read the extracted disc at {}: {e}", env.disc.display());
                    return err::ENOENT;
                }
            },
            "/dev/net/kd/request" => Box::new(net::Idle { name: "scheduler" }),
            "/dev/net/kd/time" => Box::new(net::Idle { name: "time" }),
            "/dev/net/ncd/manage" => Box::new(net::Idle { name: "config" }),
            "/dev/usb/oh1/57e/305" => Box::new(bluetooth::Bluetooth::default()),
            _ if !path.starts_with("/dev/") => match fs::StorageFile::open(&env.nand, path, mode, fs::save_backups().as_ref().or(env.save_backups.as_ref())) {
                Ok(file) => Box::new(file),
                Err(code) => {
                    log_at!(2, "[fs] open {path} failed ({code})");
                    return code;
                }
            },
            _ => {
                log_at!(1, "[ios] open of unsupported device {path}");
                return err::ENOENT;
            }
        };
        let fd = self.next_fd;
        self.next_fd += 1;
        self.open.insert(fd, (path.to_string(), device));
        fd
    }

    /// Writes a request's reply into its block.
    fn finish(mem: Mem, request: u32, value: i32) {
        let command = mem.r32(request);
        mem.w32(request + 4, value as u32);
        // The reply carries the original command where the descriptor was.
        mem.w32(request + 8, command);
        mem.w32(request, cmd::REPLY);
    }

    /// Runs the request at `request` (a physical address). Returns the requests whose replies
    /// are now ready: usually this one, plus any earlier held requests it completed.
    pub fn execute(&mut self, mem: Mem, request: u32) -> Vec<u32> {
        let command = mem.r32(request);
        let fd = mem.r32(request + 8) as i32;
        let arg = |i: u32| mem.r32(request + 0xC + 4 * i);

        let reply = if command == cmd::OPEN {
            let path = mem.read_cstr(arg(0), 256);
            let fd = self.open_device(&path, arg(1));
            log_at!(2, "[ios] open {path} -> {fd}");
            Reply::Now(fd)
        } else if command == cmd::CLOSE {
            log_at!(2, "[ios] close {fd}");
            Reply::Now(match self.open.remove(&fd) {
                Some((_, mut device)) => device.close(),
                None => err::EINVAL,
            })
        } else if let Some((name, device)) = self.open.get_mut(&fd) {
            match command {
                cmd::READ => device.read(mem, Buf { addr: arg(0), len: arg(1) }),
                cmd::WRITE => device.write(mem, Buf { addr: arg(0), len: arg(1) }),
                cmd::SEEK => device.seek(arg(0), arg(1)),
                cmd::IOCTL => {
                    log_at!(2, "[ios] {name} ioctl {:#x}", arg(0));
                    device.ioctl(mem, arg(0), Buf { addr: arg(1), len: arg(2) }, Buf { addr: arg(3), len: arg(4) })
                }
                cmd::IOCTLV => {
                    log_at!(2, "[ios] {name} ioctlv {:#x}", arg(0));
                    let (inputs, outputs, vector) = (arg(1), arg(2), arg(3));
                    let buf = |i: u32| Buf { addr: mem.r32(vector + 8 * i), len: mem.r32(vector + 8 * i + 4) };
                    let ins: Vec<Buf> = (0..inputs).map(buf).collect();
                    let outs: Vec<Buf> = (inputs..inputs + outputs).map(buf).collect();
                    device.ioctlv_held(mem, request, arg(0), &ins, &outs)
                }
                _ => {
                    log_at!(1, "[ios] unknown command {command} on {name}");
                    Reply::Now(err::EINVAL)
                }
            }
        } else {
            log_at!(1, "[ios] command {command} on closed descriptor {fd}");
            Reply::Now(err::EINVAL)
        };

        let mut ready = Vec::new();
        if let Some((_, device)) = self.open.get_mut(&fd) {
            for (held, value) in device.take_finished() {
                Ios::finish(mem, held, value);
                ready.push(held);
            }
        }
        if let Reply::Now(value) = reply {
            Ios::finish(mem, request, value);
            ready.push(request);
        }
        ready
    }
}
