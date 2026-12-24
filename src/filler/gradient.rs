//! Smooth 2D X/Y gradient (red along X, green along Y, slowly breathing blue).

use super::{FrameContext, FrameFiller};
use crate::framebuffer::{FrameBuffer, Rgb};

pub struct GradientFiller;

impl GradientFiller {
    pub fn new() -> Self {
        Self
    }
}

impl Default for GradientFiller {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameFiller for GradientFiller {
    fn name(&self) -> &str {
        "gradient"
    }

    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        let w = fb.width();
        let h = fb.height();
        let phase = ctx.elapsed.as_secs_f32() * 1.2;
        let blue = (((phase.sin() * 0.5) + 0.5) * 200.0) as u8;

        for y in 0..h {
            let g = if h > 1 {
                ((y * 255) / (h - 1)) as u8
            } else {
                128
            };
            for x in 0..w {
                let r = if w > 1 {
                    ((x * 255) / (w - 1)) as u8
                } else {
                    128
                };
                fb.set(x, y, Rgb::new(r, g, blue).scale(ctx.brightness));
            }
        }
    }
}
