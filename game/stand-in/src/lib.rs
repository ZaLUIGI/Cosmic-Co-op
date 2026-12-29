//! Stands in for the generated code where there is no copy of the game (see this folder's Cargo.toml).

use sb4_runtime::GuestFn;

pub const ENTRY_POINT: u32 = 0;

pub const GAME_ID: &str = "SB4E01";

pub const fn at(address: u32) -> u32 {
    address
}

pub const fn here(address: u32) -> Option<u32> {
    Some(address)
}

pub const fn american(address: u32) -> Option<u32> {
    Some(address)
}

pub static FUNCTIONS: [(u32, GuestFn); 0] = [];

pub static CODE: [(u32, u32, u32); 0] = [];

pub static NORETURN: [u32; 0] = [];

pub static IDLE: [u32; 0] = [];
