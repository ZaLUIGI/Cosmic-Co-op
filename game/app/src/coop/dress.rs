//! A puppet's face and hands in the materials of its body, as `MarioActor::initFace` and
//! `initHand` dress Mario's: the ones in their own files are only placeholders.

use sb4_runtime::Mem;

use super::poses::{DATA_JOINT_COUNT, DATA_JOINTS, JOINT_MATERIAL};
use super::puppet::{MODEL_DATA, is_ram, ram_word, read_string};

/// `J3DModelData`: its material count (u16) and list, its textures and their names, and the names
/// of its joints.
const DATA_MATERIAL_COUNT: u32 = 0x5C;
const DATA_MATERIALS: u32 = 0x60;
const DATA_TEXTURES: u32 = 0x6C;
const DATA_TEXTURE_NAMES: u32 = 0x70;
const DATA_JOINT_NAMES: u32 = 0x54;
/// `JUTNameTab`: the table from the file.
const NAME_TABLE: u32 = 0x04;
/// `J3DMaterial`: its index (u16) and its display list.
const MATERIAL_INDEX: u32 = 0x14;
const MATERIAL_DISPLAY_LIST: u32 = 0x48;
/// `J3DModel`: its material and shape packets.
const MODEL_MATERIAL_PACKETS: u32 = 0xC0;
const MODEL_SHAPE_PACKETS: u32 = 0xC4;
/// `J3DMatPacket`.
const PACKET_SIZE: u32 = 0x40;
const PACKET_DISPLAY_LIST: u32 = 0x20;
const PACKET_FIRST_SHAPE: u32 = 0x28;
const PACKET_SHAPES: u32 = 0x2C;
const PACKET_MATERIAL: u32 = 0x30;
const PACKET_TEXTURES: u32 = 0x38;
/// `J3DShapePacket`.
const SHAPE_PACKET_SIZE: u32 = 0x3C;
const SHAPE_PACKET_NEXT: u32 = 0x04;
/// Longest shape packet list followed.
const MAX_SHAPE_PACKETS: usize = 64;

/// Draws every shape of `model` in the material of the body's joint `from`. `None` when either
/// model isn't laid out as expected.
pub fn dress(mem: Mem, body: u32, model: u32, from: &str) -> Option<()> {
    let body_data = ram_word(mem, body + MODEL_DATA)?;
    let data = ram_word(mem, model + MODEL_DATA)?;
    let joint = ram_word(mem, ram_word(mem, body_data + DATA_JOINTS)? + 4 * joint_named(mem, body_data, from)?)?;
    let index = u32::from(mem.r16(ram_word(mem, joint + JOINT_MATERIAL)? + MATERIAL_INDEX));
    let material = ram_word(mem, ram_word(mem, body_data + DATA_MATERIALS)? + 4 * index)?;
    let display_list = ram_word(mem, material + MATERIAL_DISPLAY_LIST)?;
    let textures = ram_word(mem, body_data + DATA_TEXTURES)?;
    let texture_names = ram_word(mem, body_data + DATA_TEXTURE_NAMES)?;
    let packets = ram_word(mem, model + MODEL_MATERIAL_PACKETS)?;
    let shapes = ram_word(mem, model + MODEL_SHAPE_PACKETS)?;
    let count = u32::from(mem.r16(data + DATA_MATERIAL_COUNT)).min(joint_count(mem, data).saturating_sub(1));
    if !is_ram(packets, count * PACKET_SIZE) || !is_ram(shapes, count * SHAPE_PACKET_SIZE) {
        return None;
    }
    mem.w32(data + DATA_TEXTURES, textures);
    mem.w32(data + DATA_TEXTURE_NAMES, texture_names);
    for i in 0..count {
        let packet = packets + i * PACKET_SIZE;
        let shape = shapes + i * SHAPE_PACKET_SIZE;
        mem.w32(packet + PACKET_MATERIAL, material);
        mem.w32(packet + PACKET_FIRST_SHAPE, shape);
        add_shape(mem, packet, shape);
        mem.w32(packet + PACKET_TEXTURES, textures);
        mem.w32(packet + PACKET_DISPLAY_LIST, display_list);
    }
    Some(())
}

/// `J3DMatPacket::addShapePacket`, unless the packet has it already.
fn add_shape(mem: Mem, packet: u32, shape: u32) {
    let first = ram_word(mem, packet + PACKET_SHAPES);
    let listed = std::iter::successors(first, |&s| ram_word(mem, s + SHAPE_PACKET_NEXT));
    if listed.take(MAX_SHAPE_PACKETS).any(|s| s == shape) {
        return;
    }
    if let Some(first) = first {
        mem.w32(shape + SHAPE_PACKET_NEXT, first);
    }
    mem.w32(packet + PACKET_SHAPES, shape);
}

fn joint_count(mem: Mem, data: u32) -> u32 {
    u32::from(mem.r16(data + DATA_JOINT_COUNT))
}

/// The joint of that name. The table has 4 bytes a name after its first 4: a hash, then where the
/// text is from the table's start.
pub fn joint_named(mem: Mem, data: u32, name: &str) -> Option<u32> {
    let table = ram_word(mem, ram_word(mem, data + DATA_JOINT_NAMES)? + NAME_TABLE)?;
    (0..joint_count(mem, data)).find(|i| {
        let text = table + u32::from(mem.r16(table + 4 + 4 * i + 2));
        read_string(mem, text, 31) == name
    })
}
