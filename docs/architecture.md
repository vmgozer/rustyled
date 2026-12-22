# System Architecture & Timing

This design drives **2,000 addressable LEDs** (WS2811 / WS2812B) at a locked **50 Hz (50 FPS)** refresh rate by splitting the load across **4 independent hardware SPI channels** (`SPI0`, `SPI1`, `SPI3`, `SPI5`) on a **Raspberry Pi 5** (500 LEDs per channel).

Each channel runs over a **2-meter thin 3-conductor shielded cable** to a dedicated **ADuM1201** galvanic isolator and 3.3 V-to-5 V level shifter located directly at the start of its LED strip.

## Block Diagram

![4-Channel System Architecture Diagram](images/system-architecture.svg)

## Frame Budget & DMA Timing

| Parameter | Value | Notes |
| --- | --- | --- |
| SPI clock frequency | `6.4 MHz` | `156.25 ns` per SPI bit → `1.25 µs` per 8-bit byte (`800 kHz` LED bit rate) |
| Bytes per LED | `24 bytes` | 24 color bits × 1 SPI byte per bit (GRB order in [`src/main.rs`](../src/main.rs)) |
| Reset latch | `250 × 0x00` | `312.5 µs` LOW (> 280 µs WS2812B-V5 / WS2811 spec) |
| Buffer per channel (500 LEDs) | `12,250 bytes` (~12.0 KB) | Requires `spidev.bufsiz=65536` (default 4 KB splits transfers) |
| Wire time per channel | `15.31 ms` | `12,250 × 1.25 µs` including reset latch |
| Concurrent 4-channel dispatch | `~15.31 ms` | RP1 DMA channels run in parallel (~65.3 FPS ceiling) |
| Headroom at 50 Hz (`20.0 ms`) | `~4.69 ms` | Used for rendering and frame-pacing sleep |

## 8-Bit SPI Waveform Encoding (`ADuM1201ARZ` Tuning)

At **6.4 MHz**, each SPI bit lasts **156.25 ns** and each 8-bit SPI byte equals **1.25 µs** (`800 kHz`). Because the `ADuM1201ARZ` is a 1 Mbps grade (worst-case `40 ns` pulse-width distortion), `0xC0` produces a `312.5 ns` HIGH pulse—wide enough to pass through the isolator reliably while staying well below the ~500 ns `0`/`1` decision threshold.

![8-Bit SPI Waveform Encoding at 6.4 MHz](images/spi-waveform.svg)

> **Bench-Test Tuning Tip:** If your specific `ADuM1201ARZ` batch shrinks `0`-bit pulses slightly and causes the first pixel to flicker, change `BIT_0` in [`src/main.rs`](../src/main.rs) from `0xC0` (`312.5 ns` HIGH) to **`0xE0`** (`0b11100000` → `468.75 ns` HIGH / `781.25 ns` LOW).

## Related Docs

- [Hardware Reference & Schematics](hardware-reference.md)
- [Physical Design & Cabling](physical-design.md)
- [Raspberry Pi 5 Setup](raspberry-pi-setup.md)
