//! The Wii graphics pipeline as the game drives it: the command stream, the register state it
//! sets, and conversion of draws, textures and display copies into [`Frame`]s for a renderer.
//!
//! Nothing here talks to a host graphics API; `sb4-render` draws the frames with Vulkan.
#![deny(unsafe_op_in_unsafe_fn)]

#[macro_use(eprintln)]
extern crate sb4_runtime;

pub mod card;
pub mod frame;
pub mod geometry;
pub mod hash;
pub mod peek;
pub mod record;
pub mod stream;
pub mod texture;
pub mod vertex;

pub use frame::{Command, Frame, FramePool};
pub use stream::{CommandStream, FrameSink, Marker, Stats};
