//! Raspberry Pi 5 hardware renderer for WS2811 / WS2812B LED strips over `spidev`.
//!
//! Default hardware & timing invariants:
//! - `SPI_HZ = 6_400_000` (156.25 ns/bit -> 1.25 us/byte = 800 kHz LED rate)
//! - `BIT_0 = 0xC0` (`0xE0` tuning if an ADuM1201ARZ batch shrinks '0' pulses)
//! - `BIT_1 = 0xFC`
//! - `RESET_BYTES = 250` (312.5 us LOW > 280 us latch spec)
//! - Single contiguous `write_all` per channel (requires `spidev.bufsiz=65536` on RPi 5)
//! - Avoids `SPI2` (fixed 1.8 kOhm I2C pull-ups); uses `SPI0`, `SPI1`, `SPI3`, `SPI5`.
//!
//! All values can be overridden at runtime via `[hardware]` in `rustyled.toml`
//! or CLI flags without recompiling.

use super::{FrameRenderer, RenderOutcome};
use crate::config::ColorOrder;
use crate::framebuffer::{FrameBuffer, MatrixConfig, MatrixMapper, Rgb};
use spidev::{SpiModeFlags, Spidev, SpidevOptions};
use std::io::{self, Write};
use std::thread;

pub const SPI_HZ: u32 = 6_400_000; // 156.25 ns/bit -> 1.25 us/byte (800 kHz)
pub const BIT_0: u8 = 0xC0; // 312.5 ns HIGH, 937.5 ns LOW (use 0xE0 if ARZ shrinks 0-bits)
pub const BIT_1: u8 = 0xFC; // 937.5 ns HIGH, 312.5 ns LOW
pub const RESET_BYTES: usize = 250; // 250 * 1.25 us = 312.5 us LOW reset pulse

/// Safe bench-testing brightness default (~19%) for physical LED hardware.
pub const DEFAULT_BRIGHTNESS: u8 = 48;

/// Default RPi 5 SPI device nodes (deliberately skips `SPI2`).
pub const SPI_DEVICES: [&str; 4] = [
    "/dev/spidev0.0", // GPIO 10 (Pin 19)
    "/dev/spidev1.0", // GPIO 20 (Pin 38)
    "/dev/spidev3.0", // GPIO 6  (Pin 31)
    "/dev/spidev5.0", // GPIO 14 (Pin 8)
];

/// Runtime configuration for the RPi 5 WS2811/WS2812B SPI backend.
#[derive(Clone, Debug)]
pub struct Rpi5Ws28xxConfig {
    pub spi_devices: Vec<String>,
    pub spi_hz: u32,
    pub bit_0: u8,
    pub bit_1: u8,
    pub reset_bytes: usize,
    pub color_order: ColorOrder,
}

impl Default for Rpi5Ws28xxConfig {
    fn default() -> Self {
        Self {
            spi_devices: SPI_DEVICES.iter().map(|s| (*s).to_owned()).collect(),
            spi_hz: SPI_HZ,
            bit_0: BIT_0,
            bit_1: BIT_1,
            reset_bytes: RESET_BYTES,
            color_order: ColorOrder::Grb,
        }
    }
}

/// Precomputes an 8-byte SPI expansion lookup table for all 256 possible color byte values.
const fn build_lut(bit_0: u8, bit_1: u8) -> [[u8; 8]; 256] {
    let mut table = [[0u8; 8]; 256];
    let mut val = 0usize;
    while val < 256 {
        let mut bit = 0usize;
        while bit < 8 {
            let mask = 1 << (7 - bit);
            table[val][bit] = if (val & mask) != 0 { bit_1 } else { bit_0 };
            bit += 1;
        }
        val += 1;
    }
    table
}

struct SpiChannel {
    spi: Spidev,
    num_leds: usize,
    tx_buf: Vec<u8>,
}

impl SpiChannel {
    fn new(device_path: &str, num_leds: usize, spi_hz: u32, reset_bytes: usize) -> io::Result<Self> {
        let mut spi = Spidev::open(device_path)?;
        let options = SpidevOptions::new()
            .bits_per_word(8)
            .max_speed_hz(spi_hz)
            .mode(SpiModeFlags::SPI_MODE_0) // CPOL=0, CPHA=0 -> MOSI idles LOW
            .build();
        spi.configure(&options)?;

        // 24 SPI bytes per RGB pixel + trailing zero bytes for latch reset
        let tx_buf = vec![0u8; num_leds * 24 + reset_bytes];
        Ok(Self {
            spi,
            num_leds,
            tx_buf,
        })
    }

    #[inline]
    fn set_pixel(
        &mut self,
        index: usize,
        rgb: Rgb,
        color_order: ColorOrder,
        lut: &[[u8; 8]; 256],
    ) {
        if index >= self.num_leds {
            return;
        }
        let [c0, c1, c2] = color_order.reorder(rgb);
        let offset = index * 24;
        self.tx_buf[offset..offset + 8].copy_from_slice(&lut[c0 as usize]);
        self.tx_buf[offset + 8..offset + 16].copy_from_slice(&lut[c1 as usize]);
        self.tx_buf[offset + 16..offset + 24].copy_from_slice(&lut[c2 as usize]);
    }

    fn flush(&mut self) -> io::Result<()> {
        self.spi.write_all(&self.tx_buf)
    }
}

/// Drives 1..=4 WS2811/WS2812B LED strips in parallel on Raspberry Pi 5.
pub struct Rpi5Ws28xxRenderer {
    mapper: MatrixMapper,
    channels: Vec<SpiChannel>,
    lut: [[u8; 8]; 256],
    color_order: ColorOrder,
}

impl Rpi5Ws28xxRenderer {
    pub fn new(matrix: &MatrixConfig, hw: &Rpi5Ws28xxConfig) -> io::Result<Self> {
        matrix
            .validate(true)
            .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;

        let channel_count = matrix.effective_num_channels();
        let devices: Vec<&str> = if !matrix.strips.is_empty() {
            matrix.strips.iter().map(|s| s.output.as_str()).collect()
        } else {
            if channel_count > hw.spi_devices.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "num_channels ({channel_count}) exceeds configured spi_devices ({})",
                        hw.spi_devices.len()
                    ),
                ));
            }
            hw.spi_devices[..channel_count]
                .iter()
                .map(String::as_str)
                .collect()
        };

        let channels = devices
            .iter()
            .enumerate()
            .map(|(ch_idx, dev)| {
                SpiChannel::new(dev, matrix.channel_leds(ch_idx), hw.spi_hz, hw.reset_bytes)
            })
            .collect::<io::Result<Vec<_>>>()?;

        Ok(Self {
            mapper: MatrixMapper::from_config(matrix),
            channels,
            lut: build_lut(hw.bit_0, hw.bit_1),
            color_order: hw.color_order,
        })
    }
}

impl FrameRenderer for Rpi5Ws28xxRenderer {
    fn name(&self) -> &str {
        "rpi5-ws28xx"
    }

    fn is_physical(&self) -> bool {
        true
    }

    fn render(
        &mut self,
        fb: &FrameBuffer,
        _brightness: u8,
        _pattern_name: &str,
        _arrows_for_filler: bool,
    ) -> io::Result<RenderOutcome> {
        let lut = &self.lut;
        let color_order = self.color_order;

        // 1. Copy logical framebuffer pixels into each channel's DMA buffer via MatrixMapper
        for (ch_idx, ch) in self.channels.iter_mut().enumerate() {
            for led_idx in 0..ch.num_leds {
                let rgb = self
                    .mapper
                    .strip_to_xy(ch_idx, led_idx)
                    .map(|(x, y)| fb.get(x, y))
                    .unwrap_or(Rgb::BLACK);
                ch.set_pixel(led_idx, rgb, color_order, lut);
            }
        }

        // 2. Dispatch all active SPI DMA transfers concurrently
        thread::scope(|scope| {
            for ch in &mut self.channels {
                scope.spawn(|| {
                    if let Err(e) = ch.flush() {
                        eprintln!("SPI DMA write error: {e}");
                    }
                });
            }
        });

        Ok(RenderOutcome::default())
    }
}
