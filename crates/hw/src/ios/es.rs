//! Title services (`/dev/es`): which title is running, where its data lives, and views of its
//! ticket and title metadata. Signatures are not checked; the files come from the user's disc.

use super::{Buf, Device, Reply, err};
use crate::log_at;
use sb4_runtime::Mem;
use std::sync::Arc;

const ES_EINVAL: i32 = -1017;

mod ioctlv {
    pub const GET_DEVICE_ID: u32 = 0x07;
    pub const GET_OWNED_TITLE_COUNT: u32 = 0x0C;
    pub const GET_TITLE_COUNT: u32 = 0x0E;
    pub const GET_VIEW_COUNT: u32 = 0x12;
    pub const GET_VIEWS: u32 = 0x13;
    pub const GET_TMD_VIEW_SIZE: u32 = 0x14;
    pub const GET_TMD_VIEW: u32 = 0x15;
    pub const GET_CONSUMPTION: u32 = 0x16;
    pub const DI_GET_TMD_VIEW_SIZE: u32 = 0x19;
    pub const DI_GET_TMD_VIEW: u32 = 0x1A;
    pub const DI_GET_TICKET_VIEW: u32 = 0x1B;
    pub const DI_VERIFY: u32 = 0x1C;
    pub const GET_DATA_DIR: u32 = 0x1D;
    pub const GET_DEVICE_CERT: u32 = 0x1E;
    pub const GET_TITLE_ID: u32 = 0x20;
    pub const SET_UID: u32 = 0x21;
    pub const GET_STORED_TMD_SIZE: u32 = 0x34;
    pub const GET_STORED_TMD: u32 = 0x35;
    pub const DI_GET_TMD_SIZE: u32 = 0x39;
    pub const DI_GET_TMD: u32 = 0x3A;
    pub const DI_VERIFY_WITH_VIEW: u32 = 0x3B;
}

/// The running title's identity and signed metadata, shared by the services that need it.
pub struct Title {
    pub id: u64,
    pub tmd: Vec<u8>,
    pub ticket: Vec<u8>,
}

impl Title {
    /// Storage folder for a title: `/title/<high>/<low>`.
    pub fn dir(id: u64) -> String {
        format!("/title/{:08x}/{:08x}", id >> 32, id as u32)
    }

    pub fn content_count(&self) -> usize {
        self.tmd.get(0x1DE..0x1E0).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize)
    }

    /// The title metadata without trailing data.
    pub fn raw_tmd(&self) -> &[u8] {
        let len = (0x1E4 + 36 * self.content_count()).min(self.tmd.len());
        &self.tmd[..len]
    }

    /// The metadata "view": the header fields a game may read, then each content record without
    /// its hash.
    pub fn tmd_view(&self) -> Vec<u8> {
        let tmd = &self.tmd;
        if tmd.len() < 0x1E4 {
            return Vec::new();
        }
        let mut view = tmd[0x180..0x1D8].to_vec();
        view.extend_from_slice(&tmd[0x1DC..0x1E0]);
        for i in 0..self.content_count() {
            let start = 0x1E4 + 36 * i;
            if let Some(record) = tmd.get(start..start + 16) {
                view.extend_from_slice(record);
            }
        }
        view
    }

    /// The ticket "view": a version word, then the ticket from its ID field on.
    pub fn ticket_view(&self) -> Vec<u8> {
        let mut view = vec![0u8; 4];
        if let Some(body) = self.ticket.get(0x1D0..0x2A4) {
            view[3] = self.ticket[0x1BC];
            view.extend_from_slice(body);
        }
        view.resize(0xD8, 0);
        view
    }
}

pub struct TitleServices {
    pub title: Arc<Title>,
}

fn put(mem: Mem, out: Option<&Buf>, data: &[u8]) {
    if let Some(out) = out {
        let len = data.len().min(out.len as usize);
        if len > 0 {
            mem.write_bytes(out.addr, &data[..len]);
        }
    }
}

impl Device for TitleServices {
    fn ioctlv(&mut self, mem: Mem, request: u32, inputs: &[Buf], outputs: &[Buf]) -> Reply {
        let title = &self.title;
        let out = |i: usize| outputs.get(i);
        let requested_id = || inputs.first().filter(|b| b.len >= 8).map(|b| mem.r64(b.addr));
        let is_ours = || requested_id() == Some(title.id);
        log_at!(2, "[es] request {request:#x}");
        match request {
            ioctlv::GET_TITLE_ID => put(mem, out(0), &title.id.to_be_bytes()),
            ioctlv::GET_DATA_DIR => {
                let mut dir = format!("{}/data", Title::dir(requested_id().unwrap_or(title.id))).into_bytes();
                dir.push(0);
                put(mem, out(0), &dir);
            }
            ioctlv::GET_DEVICE_ID => put(mem, out(0), &0x0403_AC68u32.to_be_bytes()),
            ioctlv::GET_VIEW_COUNT => put(mem, out(0), &(is_ours() as u32).to_be_bytes()),
            ioctlv::GET_VIEWS | ioctlv::DI_GET_TICKET_VIEW => put(mem, out(0), &title.ticket_view()),
            ioctlv::GET_TMD_VIEW_SIZE | ioctlv::DI_GET_TMD_VIEW_SIZE => {
                put(mem, out(0), &(title.tmd_view().len() as u32).to_be_bytes())
            }
            ioctlv::GET_TMD_VIEW | ioctlv::DI_GET_TMD_VIEW => put(mem, out(0), &title.tmd_view()),
            ioctlv::GET_STORED_TMD_SIZE | ioctlv::DI_GET_TMD_SIZE => {
                put(mem, out(0), &(title.raw_tmd().len() as u32).to_be_bytes())
            }
            ioctlv::GET_STORED_TMD | ioctlv::DI_GET_TMD => put(mem, out(0), title.raw_tmd()),
            ioctlv::GET_CONSUMPTION => put(mem, out(1), &0u32.to_be_bytes()),
            ioctlv::GET_TITLE_COUNT | ioctlv::GET_OWNED_TITLE_COUNT => put(mem, out(0), &0u32.to_be_bytes()),
            ioctlv::GET_DEVICE_CERT => put(mem, out(0), &[0u8; 0x180]),
            ioctlv::SET_UID | ioctlv::DI_VERIFY | ioctlv::DI_VERIFY_WITH_VIEW => {}
            _ => {
                log_at!(1, "[es] unhandled request {request:#x} ({} in, {} out)", inputs.len(), outputs.len());
                return Reply::Now(ES_EINVAL);
            }
        }
        Reply::Now(err::OK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title() -> Title {
        let mut tmd = vec![0u8; 0x1E4 + 36 * 2];
        tmd[0x180] = 1;
        tmd[0x18C..0x194].copy_from_slice(&0x0001_0000_5342_3445u64.to_be_bytes());
        tmd[0x1DC..0x1DE].copy_from_slice(&7u16.to_be_bytes());
        tmd[0x1DE..0x1E0].copy_from_slice(&2u16.to_be_bytes());
        tmd[0x1E4..0x1E8].copy_from_slice(&0xAAu32.to_be_bytes());
        let mut ticket = vec![0u8; 0x2A4];
        ticket[0x1BC] = 1;
        ticket[0x1D0] = 0x77;
        Title { id: 0x0001_0000_5342_3445, tmd, ticket }
    }

    #[test]
    fn views_have_the_documented_sizes() {
        let t = title();
        let view = t.tmd_view();
        assert_eq!(view.len(), 0x5C + 16 * 2);
        assert_eq!(view[0], 1);
        assert_eq!(&view[0x58..0x5A], &7u16.to_be_bytes(), "title version follows the header");
        assert_eq!(&view[0x5C..0x60], &0xAAu32.to_be_bytes(), "first content record");
        let ticket = t.ticket_view();
        assert_eq!(ticket.len(), 0xD8);
        assert_eq!((ticket[3], ticket[4]), (1, 0x77));
        assert_eq!(Title::dir(t.id), "/title/00010000/53423445");
        assert_eq!(t.raw_tmd().len(), 0x1E4 + 72);
    }
}
