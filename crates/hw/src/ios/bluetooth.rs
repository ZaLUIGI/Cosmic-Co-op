//! The built-in Bluetooth adapter (`/dev/usb/oh1/57e/305`), as far as the game's own Bluetooth
//! stack needs to start up and idle: host-controller commands are acknowledged, and no remote
//! ever connects. Controller input is supplied above this layer, not through emulated radio.

use super::{Buf, Device, Reply};
use crate::log_at;
use sb4_runtime::Mem;
use std::collections::VecDeque;

mod usb {
    pub const CONTROL: u32 = 0;
    pub const BULK: u32 = 1;
    pub const INTERRUPT: u32 = 2;
    /// Endpoint the stack sends link data to.
    pub const ACL_OUT: u8 = 0x02;
}

/// Host-controller command opcodes whose replies carry more than a status byte.
mod hci {
    pub const READ_STORED_LINK_KEY: u16 = 0x0C0D;
    pub const WRITE_STORED_LINK_KEY: u16 = 0x0C11;
    pub const DELETE_STORED_LINK_KEY: u16 = 0x0C12;
    pub const WRITE_LINK_SUPERVISION_TIMEOUT: u16 = 0x0C37;
    pub const READ_LOCAL_VERSION: u16 = 0x1001;
    pub const READ_LOCAL_FEATURES: u16 = 0x1003;
    pub const READ_BUFFER_SIZE: u16 = 0x1005;
    pub const READ_ADDRESS: u16 = 0x1009;
    pub const INQUIRY: u16 = 0x0401;
    pub const CREATE_CONNECTION: u16 = 0x0405;
    pub const DISCONNECT: u16 = 0x0406;
    pub const REMOTE_NAME_REQUEST: u16 = 0x0419;

    pub const EVENT_INQUIRY_COMPLETE: u8 = 0x01;
    pub const EVENT_COMMAND_COMPLETE: u8 = 0x0E;
    pub const EVENT_COMMAND_STATUS: u8 = 0x0F;
}

#[derive(Default)]
pub struct Bluetooth {
    /// Events waiting for the stack to read them.
    events: VecDeque<Vec<u8>>,
    /// Event reads the stack has outstanding: request block and its buffer.
    readers: VecDeque<(u32, Buf)>,
    finished: Vec<(u32, i32)>,
}

impl Bluetooth {
    fn command_complete(&mut self, opcode: u16, params: &[u8]) {
        let mut event = vec![hci::EVENT_COMMAND_COMPLETE, 3 + params.len() as u8, 1];
        event.extend(opcode.to_le_bytes());
        event.extend_from_slice(params);
        self.events.push_back(event);
    }

    fn command_status(&mut self, opcode: u16, status: u8) {
        let mut event = vec![hci::EVENT_COMMAND_STATUS, 4, status, 1];
        event.extend(opcode.to_le_bytes());
        self.events.push_back(event);
    }

    fn command(&mut self, packet: &[u8]) {
        if packet.len() < 3 {
            return;
        }
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        log_at!(2, "[bt] command {opcode:#06x}");
        match opcode {
            hci::READ_BUFFER_SIZE => {
                // Status, max link-data packet (339), max voice packet (64), 10 link packets, 0 voice.
                self.command_complete(opcode, &[0, 0x53, 0x01, 0x40, 0x0A, 0x00, 0x00, 0x00]);
            }
            hci::READ_LOCAL_VERSION => {
                self.command_complete(opcode, &[0, 0x03, 0xA7, 0x40, 0x03, 0x0F, 0x00, 0x0E, 0x43]);
            }
            hci::READ_ADDRESS => self.command_complete(opcode, &[0, 0x11, 0x02, 0x19, 0x79, 0x00, 0xFF]),
            hci::READ_LOCAL_FEATURES => {
                self.command_complete(opcode, &[0, 0xFF, 0xFF, 0x8D, 0xFE, 0x9B, 0xF9, 0x00, 0x80]);
            }
            // Status, capacity 255, none stored.
            hci::READ_STORED_LINK_KEY => self.command_complete(opcode, &[0, 0xFF, 0x00, 0x00, 0x00]),
            hci::WRITE_STORED_LINK_KEY => self.command_complete(opcode, &[0, packet.get(3).copied().unwrap_or(0)]),
            hci::DELETE_STORED_LINK_KEY => self.command_complete(opcode, &[0, 0, 0]),
            hci::WRITE_LINK_SUPERVISION_TIMEOUT => {
                let handle = [packet.get(3).copied().unwrap_or(0), packet.get(4).copied().unwrap_or(0)];
                self.command_complete(opcode, &[0, handle[0], handle[1]]);
            }
            hci::INQUIRY => {
                // Searching finds nothing.
                self.command_status(opcode, 0);
                self.events.push_back(vec![hci::EVENT_INQUIRY_COMPLETE, 1, 0]);
            }
            // No remote exists to connect to: "unknown connection identifier".
            hci::CREATE_CONNECTION | hci::DISCONNECT | hci::REMOTE_NAME_REQUEST => self.command_status(opcode, 0x02),
            // Everything else (reset, names, scan modes, filters, timeouts, vendor setup) just succeeds.
            _ => self.command_complete(opcode, &[0]),
        }
    }

    /// Hands queued events to outstanding event reads.
    fn deliver(&mut self, mem: Mem) {
        while !self.events.is_empty() && !self.readers.is_empty() {
            let event = self.events.pop_front().unwrap();
            let (request, buf) = self.readers.pop_front().unwrap();
            let len = event.len().min(buf.len as usize);
            mem.write_bytes(buf.addr, &event[..len]);
            self.finished.push((request, len as i32));
        }
    }
}

impl Device for Bluetooth {
    fn ioctlv_held(&mut self, mem: Mem, id: u32, request: u32, inputs: &[Buf], outputs: &[Buf]) -> Reply {
        let Some(&data) = outputs.first() else { return Reply::Now(0) };
        let reply = match request {
            usb::CONTROL => {
                let packet = mem.read_bytes(data.addr, data.len);
                self.command(&packet);
                Reply::Now(data.len as i32)
            }
            usb::INTERRUPT => {
                self.readers.push_back((id, data));
                Reply::Never
            }
            usb::BULK => {
                let endpoint = inputs.first().map_or(0, |b| mem.r8(b.addr));
                if endpoint == usb::ACL_OUT {
                    Reply::Now(data.len as i32)
                } else {
                    // Link data never arrives: no remote is connected.
                    Reply::Never
                }
            }
            _ => {
                log_at!(1, "[bt] unhandled request {request:#x}");
                Reply::Now(0)
            }
        };
        self.deliver(mem);
        reply
    }

    fn take_finished(&mut self) -> Vec<(u32, i32)> {
        std::mem::take(&mut self.finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_is_answered_through_a_held_event_read() {
        let mem = Mem::new();
        let mut bt = Bluetooth::default();
        let event_buf = Buf { addr: 0x8000_1000, len: 255 };
        // The stack parks an event read first.
        assert!(matches!(bt.ioctlv_held(mem, 0x100, usb::INTERRUPT, &[], &[event_buf]), Reply::Never));
        assert!(bt.take_finished().is_empty());
        // Then sends "read buffer size".
        mem.write_bytes(0x8000_2000, &[0x05, 0x10, 0x00]);
        let command = Buf { addr: 0x8000_2000, len: 3 };
        assert!(matches!(bt.ioctlv_held(mem, 0x200, usb::CONTROL, &[], &[command]), Reply::Now(3)));
        // The parked read completes with the command-complete event.
        assert_eq!(bt.take_finished(), vec![(0x100, 13)]);
        assert_eq!(mem.read_bytes(0x8000_1000, 6), vec![0x0E, 0x0B, 0x01, 0x05, 0x10, 0x00]);
    }
}
