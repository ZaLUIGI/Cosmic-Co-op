//! Network services. There is no network here: the scheduler and time services answer
//! "nothing to do", which is what a console with networking switched off reports.

use super::{Buf, Device, Reply, err};
use crate::log_at;
use sb4_runtime::Mem;

/// A service whose every request succeeds with a zeroed result block.
pub struct Idle {
    pub name: &'static str,
}

impl Device for Idle {
    fn ioctl(&mut self, mem: Mem, request: u32, _input: Buf, output: Buf) -> Reply {
        log_at!(2, "[net] {} ioctl {request:#x}", self.name);
        if output.len > 0 && Mem::is_ram(output.addr, output.len) {
            mem.fill(output.addr, 0, output.len);
        }
        Reply::Now(err::OK)
    }

    fn ioctlv(&mut self, mem: Mem, request: u32, _inputs: &[Buf], outputs: &[Buf]) -> Reply {
        log_at!(2, "[net] {} ioctlv {request:#x}", self.name);
        for out in outputs {
            if out.len > 0 && Mem::is_ram(out.addr, out.len) {
                mem.fill(out.addr, 0, out.len);
            }
        }
        Reply::Now(err::OK)
    }
}
