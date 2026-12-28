//! Core library for `rustyled` (`rpi5-quad-spi-leds`).
//!
//! Exposes the hardware-independent framebuffer, matrix mapper, pattern fillers,
//! rendering sequencer, external config loader, and pluggable output renderer trait.

pub mod config;
pub mod filler;
pub mod frame_queue;
pub mod framebuffer;
pub mod protocol;
#[cfg(feature = "remote")]
pub mod remote;
pub mod renderer;
pub mod sequencer;
