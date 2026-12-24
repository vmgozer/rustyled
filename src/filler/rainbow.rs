//! Smooth rainbow animation across the logical matrix.

use super::{hsv_to_rgb, FrameContext, FrameFiller};
use crate::framebuffer::FrameBuffer;

pub struct RainbowFiller;

impl RainbowFiller {
    pub fn new() -> Self {
        Self
    }
}

impl Default for RainbowFiller {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameFiller for RainbowFiller {
    fn name(&self) -> &str {
        "rainbow"
    }

    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        let w = fb.width();
        let h = fb.height();
        let shift = ctx.frame_index.wrapping_mul(2);

        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as u32;
                let hue = (idx.wrapping_add(shift) & 0xFF) as u8;
                fb.set(x, y, hsv_to_rgb(hue, 255, ctx.brightness));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rainbow_respects_brightness_cap() {
        let mut fb = FrameBuffer::new(16, 4);
        let mut filler = RainbowFiller::new();
        let ctx = FrameContext {
            frame_index: 5,
            elapsed: Duration::from_millis(100),
            dt: Duration::from_millis(20),
            brightness: 48,
        };
        filler.fill(&mut fb, &ctx);
        for px in fb.pixels() {
            assert!(px.r <= 48 && px.g <= 48 && px.b <= 48);
        }
    }
}
