//! Output device renderers (`FrameRenderer` trait).
//!
//! Hardware backends are named for controller + strip protocol (e.g., `rpi5_ws28xx`),
//! keeping transport details (like SPI) encapsulated inside each backend.

#[cfg(feature = "rpi5-ws28xx")]
pub mod rpi5_ws28xx;
#[cfg(feature = "sim")]
pub mod sim;

use crate::filler::FillerEvent;
use crate::framebuffer::FrameBuffer;
use std::io;

/// Actions returned by a `FrameRenderer` after presenting a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderEvent {
    AdjustBrightness(i16),
    CyclePattern(i8),
    Filler(FillerEvent),
    Exit,
}

/// Result returned by `FrameRenderer::render`.
#[derive(Clone, Debug, Default)]
pub struct RenderOutcome {
    pub events: Vec<RenderEvent>,
}

/// Common interface implemented by physical LED drivers and local simulators.
pub trait FrameRenderer {
    fn name(&self) -> &str;

    /// Returns `true` for physical hardware backends whose outputs must stay
    /// completely idle/silent in `maintenance` and `idle` modes (e.g., no SPI DMA writes).
    fn is_physical(&self) -> bool {
        false
    }

    /// Presents `fb` to the output device and returns any user/window events.
    fn render(
        &mut self,
        fb: &FrameBuffer,
        brightness: u8,
        pattern_name: &str,
        arrows_for_filler: bool,
    ) -> io::Result<RenderOutcome>;
}
