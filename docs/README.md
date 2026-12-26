# Documentation Index

Reference documentation for **rustyled** — a 4-channel hardware SPI LED driver for Raspberry Pi 5 targeting 2,000 addressable LEDs (WS2811 / WS2812B) at a locked 50 Hz over galvanically isolated links.

## Guides

| Document | Contents |
| --- | --- |
| [System Architecture & Timing](architecture.md) | 4-channel block diagram, RP1 DMA frame budget, 6.4 MHz 8-bit SPI waveform encoding, and `ADuM1201ARZ` pulse-width tuning |
| [Hardware Reference & Schematics](hardware-reference.md) | Single-channel schematic, RPi 5 4-channel pinout map, ADuM1201 pin-by-pin checklist, BOM, and 12V WS2811 power budget |
| [Physical Design & Cabling](physical-design.md) | Galvanic isolation creepage/clearance, single-end shield grounding, Belden 9770/9939 termination, strain relief, signal integrity, and power injection |
| [Raspberry Pi 5 Setup](raspberry-pi-setup.md) | Enabling `SPI0`/`SPI1`/`SPI3`/`SPI5` in `/boot/firmware/config.txt`, expanding `spidev.bufsiz`, and verifying devices |
| [Single-Channel Reference (Rev 4)](rpi-led-schematics-latex.md) | Canonical Rev 4 single-channel hardware reference with embedded [schematics.jpg](schematics.jpg), LaTeX math, BOM, and Python test code (12 V WS2811, 500 LEDs / 167 pixels) |
| [Phase 2 Remote Controller (TODO v2)](TODO-v2-remote.md) | Planned REST/mTLS control, SSE telemetry, Prometheus/OTLP observability, DDP + AEAD framing, playback mode, and future ESP32 support |
| [Glossary](glossary.md) | Acronyms, protocols, crypto terms, and hardware terminology with links to specs |
| [Hardware & Platform References](references.md) | RPi 5 / RP1, `spidev`, WS2811/WS2812B, ADuM1201, and Gledopto Elite 4D-EXMU (ESP32) datasheets & SDK guides |

## Quick Notes

- **Firmware source:** [`src/main.rs`](../src/main.rs) and [`Cargo.toml`](../Cargo.toml)
- **Cross-compilation & deploy:** See the top-level [README.md](../README.md) and [`Makefile`](../Makefile)
