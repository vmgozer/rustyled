//! Strip-order chasing pixel diagnostic pattern.
//!
//! Steps through physical `(ch_idx, led_idx)` order using `MatrixMapper` so
//! fractional folding, serpentine reversals, and origin corners are immediately visible.

use super::{hsv_to_rgb, FrameContext, FrameFiller};
use crate::framebuffer::{FrameBuffer, MatrixMapper, Rgb};

const TRAIL_LEN: usize = 12;

pub struct ChaserFiller {
    mapper: MatrixMapper,
}

impl ChaserFiller {
    pub fn new(mapper: MatrixMapper) -> Self {
        Self { mapper }
    }
}

impl FrameFiller for ChaserFiller {
    fn name(&self) -> &str {
        "chaser"
    }

    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext) {
        fb.clear(Rgb::BLACK);
        let total = self.mapper.logical_len();
        if total == 0 {
            return;
        }

        let head = (ctx.frame_index as usize) % total;
        let trail = TRAIL_LEN.min(total);

        for t in (0..trail).rev() {
            let idx = (head + total - t) % total;
            if let Some((x, y)) = self.mapper.global_to_xy(idx) {
                let fade = ((trail - t) as u16 * 255 / trail as u16) as u8;
                let value = ((fade as u16 * ctx.brightness as u16) / 255) as u8;
                let color = if t == 0 {
                    Rgb::WHITE.scale(ctx.brightness)
                } else {
                    hsv_to_rgb(((idx * 3) & 0xFF) as u8, 255, value)
                };
                fb.set(x, y, color);
            }
        }
    }
}
