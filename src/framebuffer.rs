//! Logical RGB framebuffer and physical LED strip-to-matrix mapping.
//!
//! Keeps pattern generation (`filler`) completely decoupled from physical strip
//! wiring, fractional strip folding, channel slicing, and hardware transports.

use std::fmt;

/// 24-bit RGB color pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const RED: Self = Self { r: 255, g: 0, b: 0 };
    pub const GREEN: Self = Self { r: 0, g: 255, b: 0 };
    pub const BLUE: Self = Self { r: 0, g: 0, b: 255 };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
    };

    #[inline]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Scales each color channel by `brightness` (`0..=255`).
    #[inline]
    pub fn scale(self, brightness: u8) -> Self {
        let s = brightness as u16;
        Self {
            r: ((self.r as u16 * s + 127) / 255) as u8,
            g: ((self.g as u16 * s + 127) / 255) as u8,
            b: ((self.b as u16 * s + 127) / 255) as u8,
        }
    }
}

/// Primary axis along which physical LED strips run across the matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanDirection {
    /// Strips run left-to-right (or right-to-left), stacking row by row.
    Horizontal,
    /// Strips run top-to-bottom (or bottom-to-top), stacking column by column.
    Vertical,
}

impl ScanDirection {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "horizontal" | "h" | "row" | "rows" => Ok(Self::Horizontal),
            "vertical" | "v" | "col" | "cols" | "column" | "columns" => Ok(Self::Vertical),
            other => Err(format!(
                "invalid scan direction '{other}' (expected: horizontal | vertical)"
            )),
        }
    }
}

impl fmt::Display for ScanDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Horizontal => f.write_str("horizontal"),
            Self::Vertical => f.write_str("vertical"),
        }
    }
}

/// Whether alternating rows/columns reverse direction (zigzag / serpentine wiring).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WiringOrder {
    /// Every row/column runs in the same direction.
    Progressive,
    /// Alternating rows/columns reverse direction to shorten return wires.
    Serpentine,
}

impl WiringOrder {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "progressive" | "prog" | "linear" => Ok(Self::Progressive),
            "serpentine" | "serp" | "zigzag" | "snake" => Ok(Self::Serpentine),
            other => Err(format!(
                "invalid wiring order '{other}' (expected: progressive | serpentine)"
            )),
        }
    }
}

impl fmt::Display for WiringOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Progressive => f.write_str("progressive"),
            Self::Serpentine => f.write_str("serpentine"),
        }
    }
}

/// Corner of the logical display where physical index `(ch=0, led=0)` begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Origin {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "top-left" | "tl" => Ok(Self::TopLeft),
            "top-right" | "tr" => Ok(Self::TopRight),
            "bottom-left" | "bl" => Ok(Self::BottomLeft),
            "bottom-right" | "br" => Ok(Self::BottomRight),
            other => Err(format!(
                "invalid origin '{other}' (expected: top-left | top-right | bottom-left | bottom-right)"
            )),
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TopLeft => f.write_str("top-left"),
            Self::TopRight => f.write_str("top-right"),
            Self::BottomLeft => f.write_str("bottom-left"),
            Self::BottomRight => f.write_str("bottom-right"),
        }
    }
}

/// Physical LED direction along a single strip channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StripDirection {
    /// Physical LED 0 maps to the first logical index in this strip's span.
    #[default]
    Direct,
    /// Physical LED 0 maps to the last logical index in this strip's span (reversed strip).
    Reverse,
}

impl StripDirection {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "direct" | "forward" | "normal" => Ok(Self::Direct),
            "reverse" | "reversed" | "rev" => Ok(Self::Reverse),
            other => Err(format!(
                "invalid strip direction '{other}' (expected: direct | reverse)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Reverse => "reverse",
        }
    }
}

impl fmt::Display for StripDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Optional per-strip physical specification (controller-owned topology).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StripSpec {
    pub output: String,
    pub leds: usize,
    pub direction: StripDirection,
}

/// Logical matrix dimensions, physical strip layout, wiring rules, and frame rate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatrixConfig {
    /// Logical display width in pixels (horizontal).
    pub width: usize,
    /// Logical display height in pixels (vertical).
    pub height: usize,
    /// Number of physical output channels (1..=4 on RPi 5 quad-SPI).
    pub num_channels: usize,
    /// Number of physical LEDs connected to each channel (uniform fallback).
    pub leds_per_channel: usize,
    /// Optional explicit per-strip definitions (overrides uniform `num_channels`/`leds_per_channel`).
    pub strips: Vec<StripSpec>,
    /// Primary strip scan direction.
    pub scan: ScanDirection,
    /// Progressive vs serpentine (zigzag) folding order.
    pub wiring: WiringOrder,
    /// Logical corner corresponding to `(channel 0, led 0)`.
    pub origin: Origin,
    /// Target refresh rate in frames per second.
    pub target_fps: u64,
}

impl Default for MatrixConfig {
    fn default() -> Self {
        Self {
            width: 144,
            height: 4,
            num_channels: 4,
            leds_per_channel: 144,
            strips: Vec::new(),
            scan: ScanDirection::Horizontal,
            wiring: WiringOrder::Progressive,
            origin: Origin::TopLeft,
            target_fps: 50,
        }
    }
}

impl MatrixConfig {
    /// Total logical pixels in the framebuffer (`width * height`).
    #[inline]
    pub fn logical_pixels(&self) -> usize {
        self.width * self.height
    }

    /// Effective number of physical output channels.
    #[inline]
    pub fn effective_num_channels(&self) -> usize {
        if self.strips.is_empty() {
            self.num_channels
        } else {
            self.strips.len()
        }
    }

    /// Number of physical LEDs attached to channel `ch_idx`.
    #[inline]
    pub fn channel_leds(&self, ch_idx: usize) -> usize {
        if self.strips.is_empty() {
            self.leds_per_channel
        } else {
            self.strips.get(ch_idx).map(|s| s.leds).unwrap_or(0)
        }
    }

    /// Total physical LEDs across all channels.
    #[inline]
    pub fn physical_leds(&self) -> usize {
        if self.strips.is_empty() {
            self.num_channels * self.leds_per_channel
        } else {
            self.strips.iter().map(|s| s.leds).sum()
        }
    }

    /// Validates non-zero dimensions and FPS; checks physical capacity when `require_physical` is true.
    pub fn validate(&self, require_physical: bool) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err("matrix width and height must both be > 0".into());
        }
        if self.target_fps == 0 {
            return Err("target FPS must be > 0".into());
        }
        if self.strips.is_empty() {
            if self.num_channels == 0 || self.leds_per_channel == 0 {
                return Err("num_channels and leds_per_channel must both be > 0".into());
            }
        } else {
            for (i, s) in self.strips.iter().enumerate() {
                if s.output.is_empty() {
                    return Err(format!("strips[{i}].output must not be empty"));
                }
                if s.leds == 0 {
                    return Err(format!("strips[{i}].leds must be > 0"));
                }
            }
        }
        if require_physical && self.logical_pixels() > self.physical_leds() {
            return Err(format!(
                "logical matrix ({}x{} = {} px) exceeds physical LEDs ({})",
                self.width,
                self.height,
                self.logical_pixels(),
                self.physical_leds()
            ));
        }
        Ok(())
    }
}

/// Row-major 2D RGB pixel buffer (`y * width + x`).
#[derive(Clone, Debug)]
pub struct FrameBuffer {
    width: usize,
    height: usize,
    pixels: Vec<Rgb>,
}

impl FrameBuffer {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![Rgb::BLACK; width * height],
        }
    }

    #[inline]
    pub fn width(&self) -> usize {
        self.width
    }

    #[inline]
    pub fn height(&self) -> usize {
        self.height
    }

    #[inline]
    pub fn clear(&mut self, color: Rgb) {
        self.pixels.fill(color);
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, color: Rgb) {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x] = color;
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> Rgb {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x]
        } else {
            Rgb::BLACK
        }
    }

    #[inline]
    pub fn pixels(&self) -> &[Rgb] {
        &self.pixels
    }

    /// Copies a flat row-major RGB slice into this framebuffer, scaling by `brightness`.
    /// Any remaining trailing pixels are cleared to black.
    #[inline]
    pub fn copy_scaled_from(&mut self, src: &[Rgb], brightness: u8) {
        let len = self.pixels.len().min(src.len());
        for (dst, &px) in self.pixels[..len].iter_mut().zip(&src[..len]) {
            *dst = px.scale(brightness);
        }
        if len < self.pixels.len() {
            self.pixels[len..].fill(Rgb::BLACK);
        }
    }

    #[inline]
    pub fn iter_rows(&self) -> impl Iterator<Item = &[Rgb]> {
        self.pixels.chunks_exact(self.width)
    }
}

/// Bidirectional mapper between physical strip coordinates `(ch_idx, led_idx)`
/// and logical matrix coordinates `(x, y)`.
///
/// Supports arbitrary fractional strip folding (e.g., folding a 144-LED strip
/// into `48 × 3` or four 500-LED strips into `50 × 40`), as well as optional
/// per-strip lengths and `direct`/`reverse` wiring directions.
#[derive(Clone, Debug)]
pub struct MatrixMapper {
    width: usize,
    height: usize,
    num_channels: usize,
    leds_per_channel: usize,
    /// Optional per-strip metadata: `(global_start, leds, direction)`.
    strip_layout: Vec<(usize, usize, StripDirection)>,
    scan: ScanDirection,
    wiring: WiringOrder,
    origin: Origin,
}

impl MatrixMapper {
    pub fn from_config(config: &MatrixConfig) -> Self {
        let mut strip_layout = Vec::new();
        if !config.strips.is_empty() {
            let mut offset = 0usize;
            strip_layout.reserve(config.strips.len());
            for s in &config.strips {
                strip_layout.push((offset, s.leds, s.direction));
                offset += s.leds;
            }
        }
        Self {
            width: config.width,
            height: config.height,
            num_channels: config.effective_num_channels(),
            leds_per_channel: config.leds_per_channel,
            strip_layout,
            scan: config.scan,
            wiring: config.wiring,
            origin: config.origin,
        }
    }

    #[inline]
    pub fn width(&self) -> usize {
        self.width
    }

    #[inline]
    pub fn height(&self) -> usize {
        self.height
    }

    /// Total logical pixels mapped (`width * height`).
    #[inline]
    pub fn logical_len(&self) -> usize {
        self.width * self.height
    }

    /// Maps a flattened global strip index `0..(width * height)` to logical `(x, y)`.
    #[inline]
    pub fn global_to_xy(&self, global_idx: usize) -> Option<(usize, usize)> {
        if global_idx >= self.logical_len() {
            return None;
        }

        let (raw_x, raw_y) = match self.scan {
            ScanDirection::Horizontal => {
                let row = global_idx / self.width;
                let mut col = global_idx % self.width;
                if self.wiring == WiringOrder::Serpentine && (row & 1) == 1 {
                    col = self.width - 1 - col;
                }
                (col, row)
            }
            ScanDirection::Vertical => {
                let col = global_idx / self.height;
                let mut row = global_idx % self.height;
                if self.wiring == WiringOrder::Serpentine && (col & 1) == 1 {
                    row = self.height - 1 - row;
                }
                (col, row)
            }
        };

        let x = match self.origin {
            Origin::TopLeft | Origin::BottomLeft => raw_x,
            Origin::TopRight | Origin::BottomRight => self.width - 1 - raw_x,
        };
        let y = match self.origin {
            Origin::TopLeft | Origin::TopRight => raw_y,
            Origin::BottomLeft | Origin::BottomRight => self.height - 1 - raw_y,
        };

        Some((x, y))
    }

    /// Maps physical `(ch_idx, led_idx)` to logical `(x, y)`.
    /// Returns `None` if the LED lies beyond the logical matrix dimensions.
    #[inline]
    pub fn strip_to_xy(&self, ch_idx: usize, led_idx: usize) -> Option<(usize, usize)> {
        let global_idx = if self.strip_layout.is_empty() {
            if ch_idx >= self.num_channels || led_idx >= self.leds_per_channel {
                return None;
            }
            ch_idx * self.leds_per_channel + led_idx
        } else {
            let &(start, leds, dir) = self.strip_layout.get(ch_idx)?;
            if led_idx >= leds {
                return None;
            }
            let logical_led = match dir {
                StripDirection::Direct => led_idx,
                StripDirection::Reverse => leds - 1 - led_idx,
            };
            start + logical_led
        };
        self.global_to_xy(global_idx)
    }

    /// Maps logical `(x, y)` back to physical `(ch_idx, led_idx)`.
    /// Returns `None` if `(x, y)` is out of bounds or exceeds configured physical strips.
    #[inline]
    pub fn xy_to_strip(&self, x: usize, y: usize) -> Option<(usize, usize)> {
        if x >= self.width || y >= self.height {
            return None;
        }

        let raw_x = match self.origin {
            Origin::TopLeft | Origin::BottomLeft => x,
            Origin::TopRight | Origin::BottomRight => self.width - 1 - x,
        };
        let raw_y = match self.origin {
            Origin::TopLeft | Origin::TopRight => y,
            Origin::BottomLeft | Origin::BottomRight => self.height - 1 - y,
        };

        let global_idx = match self.scan {
            ScanDirection::Horizontal => {
                let col = if self.wiring == WiringOrder::Serpentine && (raw_y & 1) == 1 {
                    self.width - 1 - raw_x
                } else {
                    raw_x
                };
                raw_y * self.width + col
            }
            ScanDirection::Vertical => {
                let row = if self.wiring == WiringOrder::Serpentine && (raw_x & 1) == 1 {
                    self.height - 1 - raw_y
                } else {
                    raw_y
                };
                raw_x * self.height + row
            }
        };

        if self.strip_layout.is_empty() {
            let ch_idx = global_idx / self.leds_per_channel;
            let led_idx = global_idx % self.leds_per_channel;
            if ch_idx >= self.num_channels {
                return None;
            }
            Some((ch_idx, led_idx))
        } else {
            for (ch_idx, &(start, leds, dir)) in self.strip_layout.iter().enumerate() {
                if global_idx >= start && global_idx < start + leds {
                    let offset = global_idx - start;
                    let led_idx = match dir {
                        StripDirection::Direct => offset,
                        StripDirection::Reverse => leds - 1 - offset,
                    };
                    return Some((ch_idx, led_idx));
                }
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_144x4_progressive_maps_rows_to_channels() {
        let cfg = MatrixConfig::default();
        let mapper = MatrixMapper::from_config(&cfg);
        assert_eq!(mapper.strip_to_xy(0, 0), Some((0, 0)));
        assert_eq!(mapper.strip_to_xy(0, 143), Some((143, 0)));
        assert_eq!(mapper.strip_to_xy(1, 0), Some((0, 1)));
        assert_eq!(mapper.strip_to_xy(3, 143), Some((143, 3)));
        assert_eq!(mapper.xy_to_strip(42, 2), Some((2, 42)));
    }

    #[test]
    fn fractional_folding_48x3_serpentine_on_single_144_strip() {
        let cfg = MatrixConfig {
            width: 48,
            height: 3,
            num_channels: 1,
            leds_per_channel: 144,
            scan: ScanDirection::Horizontal,
            wiring: WiringOrder::Serpentine,
            origin: Origin::TopLeft,
            target_fps: 50,
            ..MatrixConfig::default()
        };
        let mapper = MatrixMapper::from_config(&cfg);

        // Row 0: left -> right
        assert_eq!(mapper.strip_to_xy(0, 0), Some((0, 0)));
        assert_eq!(mapper.strip_to_xy(0, 47), Some((47, 0)));
        // Row 1: reversed (right -> left)
        assert_eq!(mapper.strip_to_xy(0, 48), Some((47, 1)));
        assert_eq!(mapper.strip_to_xy(0, 95), Some((0, 1)));
        // Row 2: left -> right again
        assert_eq!(mapper.strip_to_xy(0, 96), Some((0, 2)));
        assert_eq!(mapper.strip_to_xy(0, 143), Some((47, 2)));

        // Round-trip every pixel
        for i in 0..144 {
            let (x, y) = mapper.strip_to_xy(0, i).unwrap();
            assert_eq!(mapper.xy_to_strip(x, y), Some((0, i)));
        }
    }

    #[test]
    fn fractional_folding_50x40_across_4x500_strips() {
        let cfg = MatrixConfig {
            width: 50,
            height: 40,
            num_channels: 4,
            leds_per_channel: 500,
            scan: ScanDirection::Horizontal,
            wiring: WiringOrder::Serpentine,
            origin: Origin::TopLeft,
            target_fps: 50,
            ..MatrixConfig::default()
        };
        assert!(cfg.validate(true).is_ok());
        let mapper = MatrixMapper::from_config(&cfg);
        assert_eq!(mapper.strip_to_xy(0, 0), Some((0, 0)));
        assert_eq!(mapper.strip_to_xy(1, 0), Some((0, 10)));
        assert_eq!(mapper.strip_to_xy(3, 499), Some((0, 39)));
        assert_eq!(mapper.xy_to_strip(0, 39), Some((3, 499)));
    }

    #[test]
    fn vertical_serpentine_and_all_origins_round_trip() {
        for origin in [
            Origin::TopLeft,
            Origin::TopRight,
            Origin::BottomLeft,
            Origin::BottomRight,
        ] {
            for scan in [ScanDirection::Horizontal, ScanDirection::Vertical] {
                for wiring in [WiringOrder::Progressive, WiringOrder::Serpentine] {
                    let cfg = MatrixConfig {
                        width: 6,
                        height: 4,
                        num_channels: 2,
                        leds_per_channel: 12,
                        scan,
                        wiring,
                        origin,
                        target_fps: 50,
                        ..MatrixConfig::default()
                    };
                    let mapper = MatrixMapper::from_config(&cfg);
                    for ch in 0..2 {
                        for led in 0..12 {
                            let (x, y) = mapper.strip_to_xy(ch, led).unwrap();
                            assert_eq!(
                                mapper.xy_to_strip(x, y),
                                Some((ch, led)),
                                "round-trip failed for origin={origin} scan={scan} wiring={wiring} ch={ch} led={led}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn trailing_physical_leds_return_none() {
        let cfg = MatrixConfig {
            width: 10,
            height: 2,
            num_channels: 1,
            leds_per_channel: 30,
            ..MatrixConfig::default()
        };
        assert!(cfg.validate(true).is_ok());
        let mapper = MatrixMapper::from_config(&cfg);
        assert_eq!(mapper.strip_to_xy(0, 19), Some((9, 1)));
        assert_eq!(mapper.strip_to_xy(0, 20), None);
        assert_eq!(mapper.strip_to_xy(0, 29), None);
    }

    #[test]
    fn framebuffer_bounds_and_rgb_scaling() {
        let mut fb = FrameBuffer::new(4, 2);
        fb.set(3, 1, Rgb::RED);
        fb.set(99, 99, Rgb::BLUE); // ignored safely
        assert_eq!(fb.get(3, 1), Rgb::RED);
        assert_eq!(fb.get(99, 99), Rgb::BLACK);
        assert_eq!(Rgb::WHITE.scale(48), Rgb::new(48, 48, 48));
        assert_eq!(Rgb::new(200, 100, 0).scale(128), Rgb::new(100, 50, 0));
        fb.clear(Rgb::BLACK);
        assert_eq!(fb.get(3, 1), Rgb::BLACK);
    }

    #[test]
    fn per_strip_heterogeneous_lengths_and_reverse_direction() {
        let cfg = MatrixConfig {
            width: 6,
            height: 2,
            strips: vec![
                StripSpec {
                    output: "/dev/spidev0.0".into(),
                    leds: 4,
                    direction: StripDirection::Direct,
                },
                StripSpec {
                    output: "/dev/spidev1.0".into(),
                    leds: 8,
                    direction: StripDirection::Reverse,
                },
            ],
            ..MatrixConfig::default()
        };
        assert!(cfg.validate(true).is_ok());
        assert_eq!(cfg.effective_num_channels(), 2);
        assert_eq!(cfg.physical_leds(), 12);
        assert_eq!(cfg.channel_leds(0), 4);
        assert_eq!(cfg.channel_leds(1), 8);

        let mapper = MatrixMapper::from_config(&cfg);
        assert_eq!(mapper.strip_to_xy(0, 0), Some((0, 0)));
        assert_eq!(mapper.strip_to_xy(0, 3), Some((3, 0)));
        // Strip 1 is reversed: physical led 0 -> global 11 -> (5, 1), led 7 -> global 4 -> (4, 0)
        assert_eq!(mapper.strip_to_xy(1, 0), Some((5, 1)));
        assert_eq!(mapper.strip_to_xy(1, 7), Some((4, 0)));
        assert_eq!(mapper.strip_to_xy(1, 8), None);

        for ch in 0..2 {
            for led in 0..cfg.channel_leds(ch) {
                let (x, y) = mapper.strip_to_xy(ch, led).unwrap();
                assert_eq!(mapper.xy_to_strip(x, y), Some((ch, led)));
            }
        }
    }
}
