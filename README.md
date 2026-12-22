# rustyled

A 4-channel hardware SPI LED driver in Rust for **Raspberry Pi 5**, built to drive up to **2,000 addressable LEDs** (WS2811 / WS2812B, 500 per channel) at a locked **50 Hz** refresh frame rate across galvanically isolated **ADuM1201** links.

## Features

- **4× parallel hardware SPI DMA:** Uses `SPI0`, `SPI1`, `SPI3`, and `SPI5` concurrently via `std::thread::scope` (~15.3 ms wire time per frame, ~4.7 ms headroom at 50 Hz).
- **Compile-time waveform LUT:** `const fn` 256×8 expansion table at `6.4 MHz` (`1.25 µs`/byte = `800 kHz` LED timing), tuned for `ADuM1201ARZ` pulse-width distortion.
- **Zero C cross-compile toolchain:** Cross-compiles to a **~560 KB statically linked ARM64 binary** (`aarch64-unknown-linux-musl`, `cortex-a76`) using Rust's bundled `rust-lld`.
- **Hardware & isolation reference docs:** Full schematics, RPi 5 header mapping, BOM, power budget, cable termination, and OS setup included in [`docs/`](docs/README.md).

## Documentation

| Guide | Summary |
| --- | --- |
| [Docs Index](docs/README.md) | Overview of all documentation |
| [System Architecture & Timing](docs/architecture.md) | Block diagram, RP1 DMA frame budget, and 8-bit SPI waveform tuning |
| [Hardware Reference & Schematics](docs/hardware-reference.md) | Schematic, RPi 5 pinout map, ADuM1201 checklist, BOM, and 12 V WS2811 power budget |
| [Physical Design & Cabling](docs/physical-design.md) | Isolation creepage/clearance, grounding, Belden 9770/9939 cable termination, strain relief, and power injection |
| [Raspberry Pi 5 Setup](docs/raspberry-pi-setup.md) | Enabling 4× SPI overlays and setting `spidev.bufsiz=65536` |
| [Single-Channel Reference (Rev 4)](docs/rpi-led-schematics-latex.md) | Canonical Rev 4 hardware reference with embedded `schematics.jpg`, LaTeX math, and Python test code |

## Quick Start

### 1. Prepare the Raspberry Pi 5

Enable `SPI0`, `SPI1`, `SPI3`, and `SPI5` and raise `spidev.bufsiz=65536` — see [docs/raspberry-pi-setup.md](docs/raspberry-pi-setup.md).

### 2. Cross-Compile (from Linux x86_64)

```bash
make setup    # one-time: adds aarch64-unknown-linux-musl target
make rpi5     # builds static ARM64 release binary (cortex-a76)
```

Output binary: `target/aarch64-unknown-linux-musl/release/rpi5-quad-spi-leds`

> **Note:** Development hosts do not have `/dev/spidev*`, so run `make check` / `make rpi5` locally and execute the binary on the RPi 5. The default demo caps brightness at `48/255` (~19%) for safe bench testing.

For a native build directly on the Raspberry Pi 5:

```bash
cargo build --release
./target/release/rpi5-quad-spi-leds
```

### 3. Deploy & Run

Override defaults via CLI arguments or an untracked `Makefile.local`:

```make
# Makefile.local
RPI_HOST = pi@raspberrypi.local
RPI_DIR  = ~/rustyled
```

```bash
make deploy   # builds rpi5 and rsyncs to $(RPI_HOST):$(RPI_DIR)/
make run      # deploys and runs interactively over ssh -t
```

### Zed Editor Tasks

[`.zed/tasks.json`](.zed/tasks.json) includes preconfigured tasks for checking, building (`musl` release/debug, `glibc`), deploying, and running on the Pi. Launch them in Zed with `Alt+Shift+T` (`task: spawn`).

## Repository Layout

```text
.
├── AGENTS.md                   # Conventions & hardware invariants for AI agents
├── Cargo.toml                  # Package manifest (rpi5-quad-spi-leds)
├── Makefile                    # Cross-compile, deploy, and run targets
├── .cargo/config.toml          # Linker & cortex-a76 flags for ARM64 targets
├── .zed/tasks.json             # Zed task runner shortcuts (incl. gh markdown-preview)
├── src/
│   └── main.rs                 # 4-channel SPI driver & 50 Hz render loop
└── docs/
    ├── README.md               # Documentation index
    ├── architecture.md         # System architecture, timing & SPI waveform encoding
    ├── hardware-reference.md   # Schematics, pinout map, BOM & power budget
    ├── physical-design.md      # Isolation, cabling, strain relief & signal integrity
    ├── raspberry-pi-setup.md   # RPi 5 boot overlays & spidev buffer config
    ├── rpi-led-schematics-latex.md # Canonical Rev 4 single-channel reference (LaTeX)
    ├── rpi-led-schematics.md   # Non-LaTeX Rev 4 copy (kept for alt renderers)
    ├── schematics.jpg          # Rev 4 wiring schematic (incl. R0 33 Ω)
    └── images/                 # Hand-crafted standalone SVGs (architecture, schematic, waveform)
```

## Makefile Targets

| Target | Description |
| --- | --- |
| `make help` | List available targets |
| `make setup` | Install `aarch64-unknown-linux-musl` Rust target |
| `make setup-gnu` | Install `aarch64-unknown-linux-gnu` target (optional) |
| `make check` | Run `cargo check` for both host and RPi 5 (`musl`) |
| `make build` | Build native host binary (debug) |
| `make rpi5` | Cross-compile static release binary for RPi 5 (`cortex-a76`) |
| `make rpi5-debug` | Cross-compile static debug binary for RPi 5 |
| `make rpi5-gnu` | Cross-compile dynamic glibc release binary (needs `gcc-aarch64-linux-gnu`) |
| `make deploy` | Build `rpi5` and `rsync` to `$(RPI_HOST):$(RPI_DIR)/` |
| `make run` | Deploy and execute interactively via `ssh -t` |
| `make clean` | Remove build artifacts |

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
