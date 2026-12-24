//! Matrix orientation & bounds test pattern (corner markers, border, subtle grid).

use super::{FrameContext, FrameFiller};
use crate::framebuffer::{FrameBuffer, Rgb};

pub struct MatrixTestFiller;

impl MatrixTestFiller {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MatrixTestFiller {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameFiller for MatrixTestFiller {
    fn name(&self) -> &str {
        "matrix-test"
    }

    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        let w = fb.width();
        let h = fb.height();
        let border = Rgb::new(72, 72, 72).scale(ctx.brightness);
        let grid = Rgb::new(36, 48, 80).scale(ctx.brightness);

        fb.clear(Rgb::BLACK);

        for y in 0..h {
            for x in 0..w {
                let on_edge = x == 0 || y == 0 || x == w - 1 || y == h - 1;
                if on_edge {
                    fb.set(x, y, border);
                } else if x % 8 == 0 || y % 8 == 0 {
                    fb.set(x, y, grid);
                }
            }
        }

        // Distinct corner markers: TL=Red, TR=Green, BL=Blue, BR=White
        fb.set(0, 0, Rgb::RED.scale(ctx.brightness));
        fb.set(w - 1, 0, Rgb::GREEN.scale(ctx.brightness));
        fb.set(0, h - 1, Rgb::BLUE.scale(ctx.brightness));
        fb.set(w - 1, h - 1, Rgb::WHITE.scale(ctx.brightness));

        // Blinking center dot for heartbeat / frame-rate sanity check
        if (ctx.frame_index / 12) % 2 == 0 {
            fb.set(w / 2, h / 2, Rgb::new(255, 200, 0).scale(ctx.brightness));
        }
    }
}
