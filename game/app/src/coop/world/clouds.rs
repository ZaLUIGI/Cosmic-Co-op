//! The platforms a player makes as a Cloud: they are there for everyone, and each game ends them itself. The game bursts one
//! that anybody but a Cloud stands on, and lifts its maker as it comes; a teammate's does neither.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::events::WorldEvent;
use super::{applying, send};
use crate::coop::puppet::{call, is_ram};

unsafe extern "Rust" {
    /// Turns a little cloud into a platform at the position: `(block, position)`. Gives whether it was one that could.
    safe fn orig_fn_8030aa10(c: &mut Cpu);
    /// `SpinCloudBlock`'s nerve in which it comes to be: `(this)`.
    safe fn orig_fn_8030a130(c: &mut Cpu);
    /// `SpinCloudBlock::receiveOtherMsg(this, message, sender, receiver)`.
    safe fn orig_fn_80309fd0(c: &mut Cpu);
    /// Whether the player is a Cloud.
    safe fn orig_fn_80050090(c: &mut Cpu);
    /// Shows a block as a little cloud: `(block, position)`.
    safe fn fn_8030a970(c: &mut Cpu);
    /// A block of the group that is not in use, or 0.
    safe fn fn_8030b140(c: &mut Cpu);
    /// `MR::createSpinCloudBlockGroup()`: the stage's, made when it has none.
    safe fn fn_8030b1f0(c: &mut Cpu);
}

/// The game's room under the stack pointer while a hook calls it, with the position in it.
const ROOM: u32 = 0x40;
const POSITION_AT: u32 = 8;
/// Where a block asks whether the player is on the ground, and whether they are a Cloud.
const ASKS_GROUND: u32 = at(0x8030_A270);
const ASKS_CLOUD: u32 = at(0x8030_A0AC);

/// The blocks that are teammates' platforms, and whether the game is at one of them now.
static THEIRS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static AT_THEIRS: AtomicBool = AtomicBool::new(false);

#[unsafe(no_mangle)]
pub fn hle_coop_cloud_made(c: &mut Cpu) {
    let (mem, block, position) = (c.mem, c.r[3], c.r[4]);
    let at = std::array::from_fn(|i| if Mem::is_ram(position, 12) { mem.r32(position + 4 * i as u32) } else { 0 });
    orig_fn_8030aa10(c);
    if c.r[3] != 0 && !applying() {
        THEIRS.lock().unwrap().retain(|&theirs| theirs != block);
        send(WorldEvent::CloudMade { at });
    }
}

#[unsafe(no_mangle)]
pub fn hle_coop_cloud_comes(c: &mut Cpu) {
    run_block(c, orig_fn_8030a130);
}

#[unsafe(no_mangle)]
pub fn hle_coop_cloud_told(c: &mut Cpu) {
    run_block(c, orig_fn_80309fd0);
}

fn run_block(c: &mut Cpu, original: fn(&mut Cpu)) {
    let is_theirs = THEIRS.lock().unwrap().contains(&c.r[3]);
    AT_THEIRS.store(is_theirs, Ordering::Relaxed);
    original(c);
    AT_THEIRS.store(false, Ordering::Relaxed);
}

/// Whether a teammate's platform asks if the player is on the ground: those in the air it would lift.
pub(super) fn asks_ground(from: u32) -> bool {
    from == ASKS_GROUND && AT_THEIRS.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub fn hle_coop_cloud_asks_cloud(c: &mut Cpu) {
    if c.lr == ASKS_CLOUD && AT_THEIRS.load(Ordering::Relaxed) {
        c.r[3] = 1;
    } else {
        orig_fn_80050090(c);
    }
}

pub(super) fn apply(c: &mut Cpu, at: [u32; 3]) {
    if !crate::power_ups::has_cloud_group(c) {
        return;
    }
    let group = call(c, fn_8030b1f0, &[]);
    let block = if is_ram(group, 4) { call(c, fn_8030b140, &[group]) } else { 0 };
    if !is_ram(block, 4) {
        return;
    }
    c.r[1] -= ROOM;
    let position = c.r[1] + POSITION_AT;
    for (i, v) in at.into_iter().enumerate() {
        c.mem.w32(position + 4 * i as u32, v);
    }
    call(c, fn_8030a970, &[block, position]);
    call(c, orig_fn_8030aa10, &[block, position]);
    c.r[1] += ROOM;
    let mut theirs = THEIRS.lock().unwrap();
    if !theirs.contains(&block) {
        theirs.push(block);
    }
}
