//! Sound for the recompiled game.
//!
//! - [`dac`]: the audio program the game uploads to the DSP (the "DAC" program of Nintendo's
//!   Zelda family), run at a high level: its mail protocol, voice parameter blocks, sample
//!   decoding and resampling, volume ramps, the main, auxiliary and reverb mixes, and the output
//!   buffers the game hands to the audio interface.
//! - [`output`]: plays the audio interface's samples on the host (WASAPI shared mode on Windows,
//!   CoreAudio on macOS, SDL 3 on Linux, on its own thread), resampled to the device's rate with
//!   a little give so the game's clock and the device's clock can drift apart without gaps.
//!   The Wii Remote's own speaker is a second, small input of the same output.
//! - [`oneshot`]: sounds played once over the game's own (the settings menu's interface
//!   sounds), mixed into that output.
//! - [`volumes`]: the music and the effects volume, which the game's own sound system applies
//!   to its two kinds of sound.
//! - [`wav`]: writes the same samples to a file, for checking runs that play no sound.
//!
//! The program's behaviour follows Dolphin's high-level implementation of the same program
//! (`Source/Core/Core/HW/DSPHLE/UCodes/Zelda.cpp`, GPL-2.0-or-later), ported to Rust.
#![deny(unsafe_op_in_unsafe_fn)]

#[macro_use(eprintln)]
extern crate sb4_runtime;

mod compress;
#[cfg(target_os = "macos")]
mod coreaudio;
pub mod dac;
mod effects;
pub mod oneshot;
pub mod output;
mod resample;
mod speaker;
#[cfg(not(any(windows, target_os = "macos")))]
mod sdl;
#[cfg(windows)]
mod wasapi;
pub mod volumes;
pub mod wav;

pub use effects::set_effects;
pub use resample::Resampler;
