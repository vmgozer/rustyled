//! Uniform solid-color fill (used directly or as a sequencer transition fill).

use super::{FrameContext, FrameFiller};
use crate::framebuffer::{FrameBuffer, Rgb};

pub struct SolidFiller {
    color: Rgb,
}

impl SolidFiller {
    pub fn new(color: Rgb) -> Self {
        Self { color }
    }
}

impl FrameFiller for SolidFiller {
    fn name(&self) -> &str {
        "solid"
    }

    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        fb.clear(self.color.scale(ctx.brightness));
    }
}
