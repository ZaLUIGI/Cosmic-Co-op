//! State transition manager: power and reset events, the disc-slot light, video dimming.

use super::{Buf, Device, Reply, err};
use crate::log_at;
use sb4_runtime::Mem;

/// `/dev/stm/immediate`: commands that take effect at once.
pub struct Immediate;

impl Device for Immediate {
    fn ioctl(&mut self, _mem: Mem, request: u32, _input: Buf, _output: Buf) -> Reply {
        // Release the event hook, set the slot light, dim video, shut down: nothing to do here.
        log_at!(2, "[stm] immediate command {request:#x}");
        Reply::Now(err::OK)
    }
}

/// `/dev/stm/eventhook`: one long-lived request that completes when the user presses reset or
/// power. Neither exists here, so it never completes.
pub struct EventHook;

impl Device for EventHook {
    fn ioctl(&mut self, _mem: Mem, _request: u32, _input: Buf, _output: Buf) -> Reply {
        Reply::Never
    }
}
