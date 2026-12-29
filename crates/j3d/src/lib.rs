//! The game's J3D models (`.bdl`, `.bmd`) with their joint and texture animations (`.bck`,
//! `.btk`), and a feeder that draws them through the GX command stream as the game's own
//! J3D code does.
#![forbid(unsafe_code)]

pub mod anim;
pub mod feed;
pub mod math;
mod model;

pub use model::*;
