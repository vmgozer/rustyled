//! Pattern generators (`FrameFiller` implementations) and color helpers.
//!
//! Logical 2D patterns read `fb.width()` / `fb.height()` directly from
//! `FrameBuffer`. Strip-order diagnostic patterns (like `chaser` and
//! `interactive`) also use `MatrixMapper` derived from `MatrixConfig`.

pub mod chaser;
pub mod gradient;
pub mod interactive;
pub mod matrix_test;
pub mod rainbow;
pub mod solid;

use crate::framebuffer::{FrameBuffer, MatrixMapper, Rgb};
use std::fmt;
use std::time::Duration;

/// Per-frame timing and brightness context passed to every `FrameFiller`.
#[derive(Clone, Copy, Debug)]
pub struct FrameContext {
    pub frame_index: u32,
    pub elapsed: Duration,
    pub dt: Duration,
    pub brightness: u8,
}

/// Which color key (`r`, `g`, `b`) was pressed in interactive mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorKey {
    R,
    G,
    B,
}

/// Optional input events forwarded to interactive fillers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillerEvent {
    MoveCursor { dx: isize, dy: isize },
    ToggleColorMode,
    ColorKey { key: ColorKey, shift: bool },
    AdjustHsv { sat_delta: i16, val_delta: i16 },
}

/// Common interface implemented by all pattern generators.
pub trait FrameFiller {
    fn name(&self) -> &str;
    fn fill(&mut self, fb: &mut FrameBuffer, ctx: &FrameContext);

    /// Handles optional interactive events (ignored by non-interactive patterns).
    fn handle_event(&mut self, _event: FillerEvent) {}

    /// True if the filler accepts arrow-key cursor navigation directly.
    fn captures_arrows(&self) -> bool {
        false
    }

    /// True if the filler requested application shutdown (e.g. `quit` command).
    fn should_quit(&self) -> bool {
        false
    }
}

/// Built-in starter patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternKind {
    Rainbow,
    MatrixTest,
    Chaser,
    Gradient,
    Solid(Rgb),
    Interactive,
}

impl PatternKind {
    /// Patterns cycled via `N`/`P` in the simulator.
    pub const CYCLE: [Self; 5] = [
        Self::Rainbow,
        Self::MatrixTest,
        Self::Chaser,
        Self::Gradient,
        Self::Interactive,
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "rainbow" => Ok(Self::Rainbow),
            "matrix-test" | "matrix_test" | "test" => Ok(Self::MatrixTest),
            "chaser" | "chase" => Ok(Self::Chaser),
            "gradient" | "grad" => Ok(Self::Gradient),
            "solid" | "black" | "off" => Ok(Self::Solid(Rgb::BLACK)),
            "interactive" | "diag" | "manual" => Ok(Self::Interactive),
            other => Err(format!(
                "invalid pattern '{other}' (expected: rainbow | matrix-test | chaser | gradient | solid | interactive)"
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Rainbow => "rainbow",
            Self::MatrixTest => "matrix-test",
            Self::Chaser => "chaser",
            Self::Gradient => "gradient",
            Self::Solid(_) => "solid",
            Self::Interactive => "interactive",
        }
    }

    pub fn step_cycle(self, delta: i8) -> Self {
        let len = Self::CYCLE.len() as isize;
        let cur = Self::CYCLE.iter().position(|k| *k == self).unwrap_or(0) as isize;
        let next = (cur + delta as isize).rem_euclid(len) as usize;
        Self::CYCLE[next]
    }
}

impl fmt::Display for PatternKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Constructs a `FrameFiller` for the given `PatternKind`.
pub fn create_filler(kind: PatternKind, mapper: MatrixMapper) -> Box<dyn FrameFiller> {
    match kind {
        PatternKind::Rainbow => Box::new(rainbow::RainbowFiller::new()),
        PatternKind::MatrixTest => Box::new(matrix_test::MatrixTestFiller::new()),
        PatternKind::Chaser => Box::new(chaser::ChaserFiller::new(mapper)),
        PatternKind::Gradient => Box::new(gradient::GradientFiller::new()),
        PatternKind::Solid(color) => Box::new(solid::SolidFiller::new(color)),
        PatternKind::Interactive => Box::new(interactive::InteractiveFiller::new(mapper)),
    }
}

/// Fixed-point HSV (`0..=255` each) to RGB conversion.
///
/// Matches the exact integer math of the original `rpi5-quad-spi-leds` firmware:
/// - `h`: `0` Red, `21` Orange, `43` Yellow, `85` Green, `128` Cyan, `170` Blue, `213` Magenta
/// - `s`: `255` pure vivid color, `0` white/gray
/// - `v`: `0` off, `48` safe bench (~19%), `220` vivid simulator preview, `255` max
pub fn hsv_to_rgb(h: u8, s: u8, v: u8) -> Rgb {
    if s == 0 {
        return Rgb::new(v, v, v);
    }
    let region = h / 43;
    let remainder = (h - (region * 43)) * 6;
    let p = ((v as u16 * (255 - s as u16)) >> 8) as u8;
    let q = ((v as u16 * (255 - ((s as u16 * remainder as u16) >> 8))) >> 8) as u8;
    let t = ((v as u16 * (255 - ((s as u16 * (255 - remainder as u16)) >> 8))) >> 8) as u8;

    match region {
        0 => Rgb::new(v, t, p),
        1 => Rgb::new(q, v, p),
        2 => Rgb::new(p, v, t),
        3 => Rgb::new(p, q, v),
        4 => Rgb::new(t, p, v),
        _ => Rgb::new(v, p, q),
    }
}

/// Converts 24-bit `Rgb` to approximate `0..=255` HSV `(h, s, v)` for side-by-side readouts.
pub fn rgb_to_hsv(rgb: Rgb) -> (u8, u8, u8) {
    let r = rgb.r as i32;
    let g = rgb.g as i32;
    let b = rgb.b as i32;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let v = max as u8;
    if max == 0 || delta == 0 {
        return (0, 0, v);
    }

    let s = ((delta * 255) / max) as u8;
    let h = if max == r {
        ((43 * (g - b)) / delta).rem_euclid(256)
    } else if max == g {
        86 + (43 * (b - r)) / delta
    } else {
        172 + (43 * (r - g)) / delta
    }
    .clamp(0, 255) as u8;

    (h, s, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_primaries_and_gray() {
        assert_eq!(hsv_to_rgb(0, 255, 200), Rgb::new(200, 0, 0));
        assert_eq!(hsv_to_rgb(0, 0, 48), Rgb::new(48, 48, 48));
        assert_eq!(hsv_to_rgb(86, 255, 48).g, 48);
        assert_eq!(hsv_to_rgb(172, 255, 48).b, 48);
    }

    #[test]
    fn rgb_hsv_round_trip_sanity() {
        for &(r, g, b) in &[
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (255, 128, 0),
            (120, 120, 120),
            (0, 0, 0),
        ] {
            let orig = Rgb::new(r, g, b);
            let (h, s, v) = rgb_to_hsv(orig);
            let back = hsv_to_rgb(h, s, v);
            assert!(
                (orig.r as i16 - back.r as i16).abs() <= 6
                    && (orig.g as i16 - back.g as i16).abs() <= 6
                    && (orig.b as i16 - back.b as i16).abs() <= 6,
                "round-trip drifted: {orig:?} -> ({h},{s},{v}) -> {back:?}"
            );
        }
    }
}
