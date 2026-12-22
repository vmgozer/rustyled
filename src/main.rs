use spidev::{SpiModeFlags, Spidev, SpidevOptions};
use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

const NUM_CHANNELS: usize = 1; //4;
const LEDS_PER_CHANNEL: usize = 144; //500;
const SPI_HZ: u32 = 6_400_000; // 156.25 ns/bit -> 1.25 us/byte (800 kHz)
const BIT_0: u8 = 0xC0; // 312.5 ns HIGH, 937.5 ns LOW (use 0xE0 if ARZ shrinks 0-bits)
const BIT_1: u8 = 0xFC; // 937.5 ns HIGH, 312.5 ns LOW
const RESET_BYTES: usize = 250; // 250 * 1.25 us = 312.5 us LOW reset pulse
const TARGET_FPS: u64 = 50;

const SPI_DEVICES: [&str; NUM_CHANNELS] = [
    "/dev/spidev0.0", // GPIO 10 (Pin 19)
                      /*
                      "/dev/spidev1.0", // GPIO 20 (Pin 38)
                      "/dev/spidev3.0", // GPIO 6  (Pin 31)
                      "/dev/spidev5.0", // GPIO 14 (Pin 8)
                      */
];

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

static SPI_LUT: [[u8; 8]; 256] = build_lut(BIT_0, BIT_1);

struct SpiChannel {
    spi: Spidev,
    tx_buf: Vec<u8>,
}

impl SpiChannel {
    fn new(device_path: &str, num_leds: usize) -> std::io::Result<Self> {
        let mut spi = Spidev::open(device_path)?;
        let options = SpidevOptions::new()
            .bits_per_word(8)
            .max_speed_hz(SPI_HZ)
            .mode(SpiModeFlags::SPI_MODE_0) // CPOL=0, CPHA=0 -> MOSI idles LOW
            .build();
        spi.configure(&options)?;

        // 24 SPI bytes per RGB pixel + trailing zero bytes for latch reset
        let tx_buf = vec![0u8; num_leds * 24 + RESET_BYTES];
        Ok(Self { spi, tx_buf })
    }

    #[inline]
    fn set_pixel(&mut self, index: usize, r: u8, g: u8, b: u8) {
        if index >= LEDS_PER_CHANNEL {
            return;
        }
        let offset = index * 24;
        // Standard WS2812B/WS2811 order: G, R, B (swap to r, g, b if your strip is RGB)
        self.tx_buf[offset..offset + 8].copy_from_slice(&SPI_LUT[g as usize]);
        self.tx_buf[offset + 8..offset + 16].copy_from_slice(&SPI_LUT[r as usize]);
        self.tx_buf[offset + 16..offset + 24].copy_from_slice(&SPI_LUT[b as usize]);
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.spi.write_all(&self.tx_buf)
    }
}

fn hsv_to_rgb(h: u8, s: u8, v: u8) -> (u8, u8, u8) {
    if s == 0 {
        return (v, v, v);
    }
    let region = h / 43;
    let remainder = (h - (region * 43)) * 6;
    let p = ((v as u16 * (255 - s as u16)) >> 8) as u8;
    let q = ((v as u16 * (255 - ((s as u16 * remainder as u16) >> 8))) >> 8) as u8;
    let t = ((v as u16 * (255 - ((s as u16 * (255 - remainder as u16)) >> 8))) >> 8) as u8;

    match region {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

fn main() -> std::io::Result<()> {
    let mut channels: Vec<SpiChannel> = SPI_DEVICES
        .iter()
        .map(|dev| SpiChannel::new(dev, LEDS_PER_CHANNEL))
        .collect::<std::io::Result<Vec<_>>>()?;

    let frame_budget = Duration::from_micros(1_000_000 / TARGET_FPS); // 20,000 us (50 Hz)
    let mut frame_counter: u32 = 0;

    println!(
        "Running {} LEDs across {} SPI channels @ {} Hz...",
        NUM_CHANNELS * LEDS_PER_CHANNEL,
        NUM_CHANNELS,
        TARGET_FPS
    );

    loop {
        let frame_start = Instant::now();

        // 1. Render animation across all 2,000 virtual pixels
        for (ch_idx, ch) in channels.iter_mut().enumerate() {
            for led_idx in 0..LEDS_PER_CHANNEL {
                let global_idx = ch_idx * LEDS_PER_CHANNEL + led_idx;
                let hue = ((global_idx as u32 + frame_counter * 2) & 0xFF) as u8;
                let (r, g, b) = hsv_to_rgb(hue, 255, 48); // ~19% brightness for safe testing
                ch.set_pixel(led_idx, r, g, b);
            }
        }

        // 2. Dispatch all 4 SPI DMA transfers concurrently (~15.3 ms wall time)
        thread::scope(|scope| {
            for ch in &mut channels {
                scope.spawn(|| {
                    if let Err(e) = ch.flush() {
                        eprintln!("SPI DMA write error: {e}");
                    }
                });
            }
        });

        frame_counter = frame_counter.wrapping_add(1);

        // 3. Sleep remaining budget (~4.6 ms) to lock steady 50 Hz
        let elapsed = frame_start.elapsed();
        if elapsed < frame_budget {
            thread::sleep(frame_budget - elapsed);
        }
    }
}
